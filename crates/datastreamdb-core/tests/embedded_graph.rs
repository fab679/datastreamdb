//! Embedded graph-mode tests: DQL relationships, patterns, alters, persistence.

#![cfg(feature = "query")]
#![allow(deprecated, reason = "exercises the legacy GraphQL compatibility API")]

#[cfg(feature = "graphql")]
use std::time::Duration;

#[cfg(feature = "graphql")]
use datastreamdb_core::SubscriptionEvent;
use datastreamdb_core::{Instance, InstanceConfig};

const SCHEMA: &str = r"
name: string @index(exact) .
friend: [uid] @reverse .
type Person {
    name
    friend
}
";

fn memory() -> std::sync::Arc<Instance> {
    Instance::open(InstanceConfig::memory()).expect("open")
}

fn seed(db: &Instance) {
    db.dql_mutate(
        r#"{
            set {
                _:a <name> "Ada" .
                _:b <name> "Bob" .
                _:a <friend> _:b .
                _:a <datastreamdb.type> "Person" .
                _:b <datastreamdb.type> "Person" .
            }
        }"#,
    )
    .expect("mutate");
}

#[test]
fn dql_relationship_traversal() {
    let db = memory();
    db.dql_alter(SCHEMA).expect("alter");
    seed(&db);

    let result = db
        .dql_query(r#"{ people(func: eq(name, "Ada")) { name friend { name } } }"#)
        .expect("query");
    let text = result.to_string();
    assert!(text.contains("Ada"), "{text}");
    assert!(text.contains("Bob"), "{text}");
}

#[test]
fn dql_nested_pattern_filter() {
    let db = memory();
    db.dql_alter(SCHEMA).expect("alter");
    seed(&db);

    let result = db
        .dql_query(
            r#"{
                q(func: has(name)) @filter(eq(name, "Ada")) {
                    name
                    friend @filter(eq(name, "Bob")) { name }
                }
            }"#,
        )
        .expect("query");
    let text = result.to_string();
    assert!(text.contains("Ada"), "{text}");
    assert!(text.contains("Bob"), "{text}");
}

#[test]
fn dql_bound_variables_work_in_api_and_envelope() {
    let db = memory();
    db.dql_alter(SCHEMA).expect("alter");
    seed(&db);
    let query = "query find($name: string!) { q(func: eq(name, $name)) { name } }";

    let result = db
        .dql_query_with_variables(query, &serde_json::json!({"name": "Ada"}))
        .expect("query with variable");
    assert!(result.to_string().contains("Ada"));

    let response = db
        .execute(
            r#"{"op":"dql_query","query":"query find($name: string!) { q(func: eq(name, $name)) { name } }","variables":{"name":"Bob"}}"#,
        )
        .expect("query envelope with variable");
    assert!(response.contains("Bob"), "{response}");
}

#[test]
fn dql_bound_variables_reject_non_scalar_values() {
    let db = memory();
    let err = db
        .dql_query_with_variables(
            "{ q(func: has(name)) { name } }",
            &serde_json::json!({"bad": ["not", "scalar"]}),
        )
        .expect_err("arrays are not scalar DQL variables");
    assert!(err.to_string().contains("must be a scalar JSON value"));
}

#[test]
fn dql_upsert_binds_inputs_and_applies_only_matching_conditions() {
    let db = memory();
    db.dql_alter("email: string @index(exact) .\nname: string .")
        .expect("schema");
    let upsert = r#"
upsert {
  query find($email: string!) {
    matches(func: eq(email, $email)) {
      matched as uid
    }
  }
  mutation @if(eq(len(matched), 0)) {
    set {
      _:person <email> "ada@example.test" .
    }
  }
  mutation @if(eq(len(matched), 1)) {
    set {
      uid(matched) <name> "Ada" .
    }
  }
}
"#;
    let variables = serde_json::json!({"email": "ada@example.test"});
    let first = db.dql_upsert(upsert, &variables).expect("first upsert");
    assert!(!first.is_empty(), "{first:?}");
    let second = db.dql_upsert(upsert, &variables).expect("second upsert");
    assert!(second.is_empty());

    let result = db
        .dql_query(r#"{ q(func: eq(email, "ada@example.test")) { email name } }"#)
        .expect("query");
    assert_eq!(result["q"].as_array().expect("query rows").len(), 1);
    assert!(result.to_string().contains("Ada"));
}

#[test]
fn dql_upsert_mutates_from_value_variable() {
    let db = memory();
    db.dql_alter(
        "email: string @index(exact) .\nage: int @index(int) .\noriginal_age: int @index(int) .",
    )
    .expect("schema");
    db.dql_mutate(
        r#"{
            set {
                _:person <email> "ada@example.test" .
                _:person <age> "37"^^<xs:int> .
            }
        }"#,
    )
    .expect("seed person");

    let upsert = r"
upsert {
  query find($email: string!) {
    matches(func: eq(email, $email)) {
      matched as uid
      old_age as age
    }
  }
  mutation @if(eq(len(matched), 1)) {
    set {
      uid(matched) <original_age> val(old_age) .
    }
  }
}
";
    db.dql_upsert(upsert, &serde_json::json!({"email": "ada@example.test"}))
        .expect("upsert");

    let result = db
        .dql_query(r#"{ q(func: eq(email, "ada@example.test")) { original_age } }"#)
        .expect("query");
    assert_eq!(result["q"][0]["original_age"], 37);
}

#[test]
fn dql_vector_mutations_and_similar_to_search() {
    let db = memory();
    db.dql_alter(
        r#"name: string @index(exact) .
embedding: float32vector @index(hnsw(metric:"cosine", dimension:"2")) .
dot_embedding: float32vector @index(hnsw(metric:"dotproduct", dimension:"2")) .
euclidean_embedding: float32vector @index(hnsw(metric:"euclidean", dimension:"2")) ."#,
    )
    .expect("vector schema");
    db.dql_mutate(
        r#"{
            set {
                _:near <name> "near" .
                _:near <embedding> "[1,0]" .
                _:near <dot_embedding> "[1,0]" .
                _:near <euclidean_embedding> "[1,0]" .
                _:middle <name> "middle" .
                _:middle <embedding> "[0,1]" .
                _:middle <dot_embedding> "[0,1]" .
                _:middle <euclidean_embedding> "[0,1]" .
                _:far <name> "far" .
                _:far <embedding> "[-1,0]" .
                _:far <dot_embedding> "[-1,0]" .
                _:far <euclidean_embedding> "[-1,0]" .
            }
        }"#,
    )
    .expect("vector mutations");

    let result = db
        .dql_query(r#"{ q(func: similar_to(embedding, 2, "[0.9,0]", ef: 64)) { name } }"#)
        .expect("vector search");
    let rows = result["q"].as_array().expect("query results");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], "near");
    assert_eq!(rows[1]["name"], "middle");
    assert!((rows[0]["distance"].as_f64().expect("distance") - 0.0).abs() < 1e-6);
    assert!(
        db.dql_query(r#"{ q(func: similar_to(embedding, 2, "[0.9,0]", ef: 0)) { name } }"#)
            .is_err()
    );
    let dotproduct = db
        .dql_query(r#"{ q(func: similar_to(dot_embedding, 3, "[0.9,0]")) { name } }"#)
        .expect("dot-product vector search");
    let dot_rows = dotproduct["q"].as_array().expect("query results");
    assert_eq!(dot_rows[0]["name"], "near");
    assert_eq!(dot_rows[1]["name"], "middle");
    assert_eq!(dot_rows[2]["name"], "far");
    let euclidean = db
        .dql_query(r#"{ q(func: similar_to(euclidean_embedding, 3, "[0.9,0]")) { name } }"#)
        .expect("euclidean vector search");
    let euclidean_rows = euclidean["q"].as_array().expect("query results");
    assert_eq!(euclidean_rows[0]["name"], "near");
    assert_eq!(euclidean_rows[1]["name"], "middle");
    assert_eq!(euclidean_rows[2]["name"], "far");
    let threshold = db
        .dql_query(
            r#"{ q(func: similar_to(embedding, 2, "[0.9,0]", distance_threshold: 0.99)) { name } }"#,
        )
        .expect("distance threshold");
    assert_eq!(threshold["q"].as_array().expect("threshold rows").len(), 1);
    assert_eq!(threshold["q"][0]["name"], "near");
    let inclusive_threshold = db
        .dql_query(
            r#"{ q(func: similar_to(embedding, 3, "[1,0]", distance_threshold: 1.0)) { name } }"#,
        )
        .expect("inclusive distance threshold");
    assert_eq!(
        inclusive_threshold["q"]
            .as_array()
            .expect("threshold rows")
            .len(),
        2
    );

    let filtered = db
        .dql_query(
            r#"{ q(func: similar_to(embedding, 1, "[0.9,0]")) @filter(eq(name, "far")) { name } }"#,
        )
        .expect("filtered vector search");
    assert_eq!(filtered["q"][0]["name"], "far");
}

#[test]
fn dql_vector_search_survives_reopen_and_rejects_bad_dimensions() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let config = InstanceConfig {
        data_dir: Some(dir.path().to_path_buf()),
        tenant: "vectors".to_owned(),
    };
    let db = Instance::open(config.clone()).expect("open vector database");
    db.dql_alter(
        r#"name: string @index(exact) .
embedding: float32vector @index(hnsw(metric:"cosine", dimension:"2")) ."#,
    )
    .expect("vector schema");
    db.dql_mutate(
        r#"{
            set {
                <0x100> <name> "a" .
                <0x100> <embedding> "[1,0]" .
                <0x101> <name> "b" .
                <0x101> <embedding> "[0.9,0]" .
            }
        }"#,
    )
    .expect("vector mutation");
    let indexed = db
        .dql_query(r#"{ q(func: similar_to(embedding, 1, "[1,0]", ef: 32)) { name } }"#)
        .expect("build and query HNSW index");
    assert_eq!(indexed["q"][0]["name"], "a");
    db.dql_mutate(r#"{ set { <0x100> <embedding> "[-1,0]" . } }"#)
        .expect("update vector");
    let updated = db
        .dql_query(r#"{ q(func: similar_to(embedding, 1, "[1,0]", ef: 32)) { name } }"#)
        .expect("search updated HNSW index");
    assert_eq!(updated["q"][0]["name"], "b");
    let err = db
        .dql_mutate(
            r#"{
                set {
                    _:bad <name> "bad" .
                    _:bad <embedding> "[1,0,0]" .
                }
            }"#,
        )
        .expect_err("wrong vector dimension");
    assert!(err.to_string().contains("requires 2 dimensions"));
    let err = db
        .dql_mutate(
            r#"{
                set {
                    _:nan <name> "nan" .
                    _:nan <embedding> "[NaN,0]" .
                }
            }"#,
        )
        .expect_err("non-finite vector");
    assert!(err.to_string().contains("non-finite"));
    let err = db
        .dql_mutate(
            r#"{
                set {
                    _:zero <name> "zero" .
                    _:zero <embedding> "[0,0]" .
                }
            }"#,
        )
        .expect_err("zero cosine vector");
    assert!(err.to_string().contains("zero vector"));
    drop(db);

    let db = Instance::open(config).expect("reopen vector database");
    let result = db
        .dql_query(r#"{ q(func: similar_to(embedding, 1, "[1,0]", ef: 32)) { name } }"#)
        .expect("search reopened vectors");
    assert_eq!(result["q"][0]["name"], "b");
    assert!((result["q"][0]["distance"].as_f64().expect("distance") - 0.0).abs() < 1e-6);
}

#[test]
fn hnsw_rejects_indexes_larger_than_max_elements() {
    let db = memory();
    db.dql_alter(
        r#"embedding: float32vector @index(hnsw(metric:"euclidean", dimension:"2", maxElements:"1")) ."#,
    )
    .expect("vector schema");
    db.dql_mutate(
        r#"{
            set {
                <0x100> <embedding> "[1,0]" .
                <0x101> <embedding> "[0,1]" .
            }
        }"#,
    )
    .expect("vector mutation");

    let err = db
        .dql_query(r#"{ q(func: similar_to(embedding, 1, "[1,0]", ef: 32)) { uid } }"#)
        .expect_err("index exceeds maxElements");
    assert!(err.to_string().contains("maxElements is 1"));
}

#[test]
fn dql_delete_subject_wildcard_removes_data_and_reverse_edges() {
    let db = memory();
    db.dql_alter("name: string @index(exact) .\nfriend: [uid] @reverse .")
        .expect("schema");
    db.dql_mutate(
        r#"{
            set {
                <0x100> <name> "Ada" .
                <0x100> <friend> <0x101> .
                <0x101> <name> "Bob" .
            }
        }"#,
    )
    .expect("seed graph");

    db.dql_mutate(
        r"{
            delete {
                <0x100> * * .
            }
        }",
    )
    .expect("delete every predicate for subject");
    let deleted = db
        .dql_query("{ q(func: uid(0x100)) { uid name friend { uid } } }")
        .expect("query deleted subject");
    assert!(deleted["q"][0].get("name").is_none());
    assert!(deleted["q"][0].get("friend").is_none());

    let remaining = db
        .dql_query("{ q(func: uid(0x101)) { name ~friend { uid } } }")
        .expect("query remaining subject");
    assert_eq!(remaining["q"][0]["name"], "Bob");
    assert!(remaining["q"][0].get("~friend").is_none());
}

#[test]
fn execute_result_json_has_stable_error_codes() {
    let db = memory();
    let success: serde_json::Value = serde_json::from_str(
        &db.execute_result_json(r#"{"op":"ping"}"#)
            .expect("encode success envelope"),
    )
    .expect("parse success envelope");
    assert_eq!(success["ok"], true);
    assert_eq!(success["result"]["instance"], db.id().to_string());

    let failure: serde_json::Value =
        serde_json::from_str(&db.execute_result_json("{").expect("encode error envelope"))
            .expect("parse error envelope");
    assert_eq!(failure["ok"], false);
    assert_eq!(failure["error"]["code"], "bad_request");
    assert!(failure["error"]["message"].is_string());
}

#[test]
fn dql_schema_inspection_and_plan_are_read_only() {
    let db = memory();
    db.dql_alter(SCHEMA).expect("alter");
    let schema = db.dql_schema().expect("inspect");
    assert!(
        schema["predicates"]
            .as_array()
            .expect("predicates")
            .iter()
            .any(|pred| pred["predicate"] == "name" && pred["type"] == "string")
    );
    assert!(
        schema["types"]
            .as_array()
            .expect("types")
            .iter()
            .any(|typ| typ["name"] == "Person")
    );

    let plan = db
        .dql_schema_plan("name: string @index(exact) .\nage: int @index(int) .")
        .expect("plan");
    assert_eq!(plan["valid"], true);
    assert_eq!(plan["requires_confirmation"], false);
    assert_eq!(plan["predicates"][0]["action"], "unchanged");
    assert_eq!(plan["predicates"][1]["action"], "add");

    let change = db
        .dql_schema_plan("name: string @index(term) .")
        .expect("change plan");
    assert_eq!(change["requires_confirmation"], true);
    assert_eq!(
        db.dql_schema().expect("inspect after plan"),
        schema,
        "planning must not mutate active schema"
    );

    let envelope = db
        .execute(r#"{"op":"dql_schema"}"#)
        .expect("schema envelope");
    assert!(envelope.contains("\"Person\""), "{envelope}");
    let plan_envelope = db
        .execute(r#"{"op":"dql_schema_plan","schema":"name: string @index(exact) ."}"#)
        .expect("schema plan envelope");
    assert!(plan_envelope.contains("\"valid\":true"), "{plan_envelope}");
    assert!(db.dql_schema_plan("name string .").is_err());
}

#[test]
fn dql_schemaless_predicate_drop_is_confirmed_and_persistent() {
    let schemaless_dir = tempfile::tempdir().expect("temporary schemaless directory");
    let schemaless_config = InstanceConfig {
        data_dir: Some(schemaless_dir.path().to_path_buf()),
        tenant: "schemaless-drop".to_owned(),
    };
    let schemaless = Instance::open(schemaless_config.clone()).expect("open schemaless database");
    schemaless
        .dql_mutate(
            r#"{
                set {
                    _:node <unplanned> "value" .
                }
            }"#,
        )
        .expect("schemaless write");
    let result = schemaless
        .dql_query("{ q(func: has(unplanned)) { unplanned } }")
        .expect("schemaless query");
    assert_eq!(result["q"][0]["unplanned"], "value");
    assert!(schemaless.dql_drop_predicate("unplanned", false).is_err());
    schemaless
        .dql_drop_predicate("unplanned", true)
        .expect("confirmed drop of a schemaless predicate");
    assert!(
        schemaless
            .dql_query("{ q(func: has(unplanned)) { unplanned } }")
            .expect("query after schemaless predicate drop")["q"]
            .as_array()
            .expect("rows")
            .is_empty()
    );
    drop(schemaless);
    let reopened_schemaless =
        Instance::open(schemaless_config).expect("reopen after schemaless drop");
    assert!(
        reopened_schemaless
            .dql_query("{ q(func: has(unplanned)) { unplanned } }")
            .expect("schemaless predicate stays deleted after reopen")["q"]
            .as_array()
            .expect("rows")
            .is_empty()
    );
}

#[test]
fn dql_desired_state_drops_are_confirmed_and_persistent() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let config = InstanceConfig {
        data_dir: Some(dir.path().to_path_buf()),
        tenant: "desired-schema".to_owned(),
    };
    let db = Instance::open(config.clone()).expect("open database");
    db.dql_schema_apply_desired(
        "name: string @index(exact) .\nage: int .\ntype Person {\n name\n age\n}",
        false,
    )
    .expect("apply initial desired schema without destructive approval");
    db.dql_mutate(
        r#"{
            set {
                _:person <name> "Ada" .
                _:person <age> "37"^^<xs:int> .
                _:person <datastreamdb.type> "Person" .
            }
        }"#,
    )
    .expect("write graph data");

    let desired = "name: string @index(exact) .\ntype Person {\n name\n}";
    let diff = db.dql_schema_diff(desired).expect("diff desired schema");
    assert_eq!(diff["mode"], "desired_state");
    assert_eq!(diff["requires_confirmation"], true);
    assert_eq!(diff["dropped_predicates"][0], "age");
    assert_eq!(diff["destructive_changes"][0]["deletes_data"], true);
    assert!(
        db.dql_schema_apply_desired(desired, false)
            .expect_err("require destructive confirmation")
            .to_string()
            .contains("confirm_changes=true")
    );
    assert_eq!(
        db.dql_query("{ q(func: has(age)) { age } }")
            .expect("data remains before confirmed apply")["q"][0]["age"],
        37
    );

    db.dql_schema_apply_desired(desired, true)
        .expect("apply confirmed desired schema");
    assert!(
        db.dql_query("{ q(func: has(age)) { age } }")
            .expect("age deleted")["q"]
            .as_array()
            .expect("rows")
            .is_empty()
    );
    drop(db);

    let reopened = Instance::open(config.clone()).expect("reopen after destructive migration");
    let schema = reopened.dql_schema().expect("inspect reopened schema");
    assert!(
        !schema["predicates"]
            .as_array()
            .expect("predicates")
            .iter()
            .any(|pred| pred["predicate"] == "age")
    );
    let membership = reopened
        .dql_query(r#"{ q(func: eq(datastreamdb.type, "Person")) { name } }"#)
        .expect("type membership remains user data");
    assert_eq!(membership["q"][0]["name"], "Ada");
    assert!(reopened.dql_drop_type("Person", false).is_err());
    reopened
        .dql_drop_type("Person", true)
        .expect("confirmed type drop");
    assert!(
        reopened.dql_schema().expect("schema after type drop")["types"]
            .as_array()
            .expect("types")
            .iter()
            .all(|type_def| type_def["name"] != "Person")
    );
    drop(reopened);

    let reopened = Instance::open(config).expect("reopen after type drop");
    assert_eq!(
        reopened
            .dql_query(r#"{ q(func: eq(datastreamdb.type, "Person")) { name } }"#)
            .expect("type membership edges are retained")["q"][0]["name"],
        "Ada"
    );
}

#[test]
fn dql_drop_predicate_requires_confirmation_and_replays_after_reopen() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let config = InstanceConfig {
        data_dir: Some(dir.path().to_path_buf()),
        tenant: "drop-predicate".to_owned(),
    };
    let db = Instance::open(config.clone()).expect("open");
    db.dql_alter("age: int @index(int) .").expect("schema");
    db.dql_mutate(
        r#"{
            set {
                _:person <age> "37"^^<xs:int> .
            }
        }"#,
    )
    .expect("seed");
    assert!(db.dql_drop_predicate("age", false).is_err());
    db.dql_drop_predicate("age", true)
        .expect("confirmed predicate drop");
    assert!(
        db.dql_schema().expect("schema")["predicates"]
            .as_array()
            .expect("predicates")
            .iter()
            .all(|pred| pred["predicate"] != "age")
    );
    drop(db);

    let reopened = Instance::open(config).expect("reopen");
    assert!(
        reopened
            .dql_query("{ q(func: has(age)) { age } }")
            .expect("query after reopen")["q"]
            .as_array()
            .expect("rows")
            .is_empty()
    );
    assert!(
        reopened
            .dql_drop_predicate("datastreamdb.type", true)
            .is_err()
    );
}

#[test]
fn dql_alter_rebuilds_existing_data() {
    let db = memory();
    db.dql_alter("name: string .").expect("alter");
    db.dql_mutate(r#"{ set { _:a <name> "Ada" . } }"#)
        .expect("mutate");

    db.dql_alter("name: string @index(exact) .")
        .expect("alter index");

    let result = db
        .dql_query(r#"{ q(func: eq(name, "Ada")) { name } }"#)
        .expect("query");
    assert!(result.to_string().contains("Ada"));
}

#[test]
fn dql_schema_and_data_survive_reopen() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config =
        InstanceConfig::from_json(&format!(r#"{{"data_dir": "{}"}}"#, dir.path().display()))
            .expect("config");

    {
        let db = Instance::open(config.clone()).expect("open");
        db.dql_alter(SCHEMA).expect("alter");
        seed(&db);
        db.flush().expect("flush");
    }

    let db = Instance::open(config).expect("reopen");
    let result = db
        .dql_query(r"{ people(func: has(name)) { name friend { name } } }")
        .expect("query after reopen");
    let text = result.to_string();
    assert!(text.contains("Ada"), "{text}");
    assert!(text.contains("Bob"), "{text}");
}

#[test]
fn dql_envelope_ops() {
    let db = memory();
    let alter = db
        .execute(r#"{"op":"dql_alter","schema":"name: string @index(exact) ."}"#)
        .expect("alter op");
    assert!(alter.contains("\"ok\":true"), "{alter}");

    let mutate = db
        .execute(r#"{"op":"dql_mutate","query":"{ set { _:a <name> \"Ada\" . } }"}"#)
        .expect("mutate op");
    assert!(mutate.contains("_:a"), "{mutate}");

    let query = db
        .execute(r#"{"op":"dql_query","query":"{ q(func: eq(name, \"Ada\")) { name } }"}"#)
        .expect("query op");
    assert!(query.contains("Ada"), "{query}");
}

#[cfg(feature = "graphql")]
const GQL_SCHEMA: &str = r"
type Post @withSubscription {
    id: ID!
    title: String @search(by: [term])
    numLikes: Int @search
    author: Author @hasInverse(field: posts)
}
type Author {
    id: ID!
    name: String @id @search(by: [hash])
    posts: [Post]
}
";

#[cfg(feature = "graphql")]
fn graphql_db() -> std::sync::Arc<Instance> {
    let db = memory();
    db.set_graphql_schema(GQL_SCHEMA).expect("graphql schema");
    db
}

#[test]
fn dql_migrations_are_ordered_idempotent_and_persistent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config =
        InstanceConfig::from_json(&format!(r#"{{"data_dir": "{}"}}"#, dir.path().display()))
            .expect("config");

    {
        let db = Instance::open(config.clone()).expect("open");
        let first = db
            .dql_migrate("001-base", "name: string @index(exact) .", false)
            .expect("apply migration");
        assert_eq!(first["applied"], true);
        assert_eq!(
            db.dql_migrate("001-base", "name: string @index(exact) .", false)
                .expect("repeat migration")["applied"],
            false
        );
        assert!(
            db.dql_migrate("001-base", "name: string .", false)
                .expect_err("reject changed migration")
                .to_string()
                .contains("different checksum")
        );
        assert!(
            db.dql_migrate("000-earlier", "age: int .", false)
                .expect_err("reject out of order migration")
                .to_string()
                .contains("sort after")
        );
        db.dql_migrate("002-age", "age: int .", false)
            .expect("apply next migration");
        assert!(
            db.dql_migrate("003-name-index", "name: string @index(term) .", false)
                .expect_err("require approval for changed definition")
                .to_string()
                .contains("confirm_changes=true")
        );
        assert_eq!(
            db.dql_migrate("003-name-index", "name: string @index(term) .", true)
                .expect("approved schema change")["applied"],
            true
        );
    }

    let db = Instance::open(config).expect("reopen");
    let migrations = db.dql_migrations().expect("migration status");
    let migrations = migrations["migrations"].as_array().expect("list");
    assert_eq!(migrations.len(), 3);
    assert_eq!(migrations[0]["id"], "001-base");
    assert_eq!(migrations[1]["id"], "002-age");
    assert_eq!(migrations[2]["id"], "003-name-index");
}

#[cfg(feature = "graphql")]
#[test]
fn graphql_mutation_and_relationship_query() {
    let db = graphql_db();
    let headers = std::collections::HashMap::new();
    let added = db
        .graphql(
            r#"mutation {
                addPost(input: [{title: "Hello", numLikes: 42, author: {name: "Ann"}}]) {
                    post { id title numLikes author { name } }
                    numUids
                }
            }"#,
            None,
            serde_json::json!({}),
            &headers,
        )
        .expect("add");
    assert_eq!(
        added["data"]["addPost"]["numUids"],
        serde_json::json!(1),
        "{added}"
    );

    let queried = db
        .graphql(
            r#"{ queryPost(filter: {title: {anyofterms: "Hello"}}) {
                title numLikes author { name }
            } }"#,
            None,
            serde_json::json!({}),
            &headers,
        )
        .expect("query");
    let text = queried.to_string();
    assert!(text.contains("Hello"), "{text}");
    assert!(text.contains("Ann"), "{text}");

    let dql = db
        .dql_query("{ q(func: has(Post.title)) { Post.title Post.author { Author.name } } }")
        .expect("query GraphQL-created data through DQL");
    let dql_text = dql.to_string();
    assert!(dql_text.contains("Hello"), "{dql_text}");
    assert!(dql_text.contains("Ann"), "{dql_text}");
}

#[cfg(feature = "graphql")]
#[test]
fn graphql_subscription_polls_and_closes_on_schema_change() {
    let db = graphql_db();
    let headers = std::collections::HashMap::new();
    db.graphql(
        r#"mutation {
            addPost(input: [{title: "Hello", numLikes: 42, author: {name: "Ann"}}]) {
                numUids
            }
        }"#,
        None,
        serde_json::json!({}),
        &headers,
    )
    .expect("seed post");

    let sub = db
        .graphql_subscribe(
            r#"subscription {
                queryPost(filter: {title: {anyofterms: "Hello"}}) {
                    title numLikes
                }
            }"#,
            serde_json::json!({}),
            &headers,
            Duration::from_millis(10),
        )
        .expect("subscribe");
    let initial = sub.next().expect("initial");
    assert!(
        matches!(initial, SubscriptionEvent::Changed(_)),
        "{initial:?}"
    );
    assert!(matches!(
        sub.next().expect("unchanged"),
        SubscriptionEvent::Unchanged
    ));

    db.graphql(
        r#"mutation {
            updatePost(input: {
                filter: {title: {anyofterms: "Hello"}},
                set: {numLikes: 43}
            }) { numUids }
        }"#,
        None,
        serde_json::json!({}),
        &headers,
    )
    .expect("update post");

    let changed = sub.next_timeout(Duration::from_secs(2)).expect("changed");
    assert!(
        matches!(changed, SubscriptionEvent::Changed(_)),
        "{changed:?}"
    );

    db.set_graphql_schema(GQL_SCHEMA).expect("replace schema");
    assert!(matches!(
        sub.next().expect("closed"),
        SubscriptionEvent::Closed
    ));
}

#[cfg(feature = "graphql")]
#[test]
fn graphql_schema_and_data_survive_reopen() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config =
        InstanceConfig::from_json(&format!(r#"{{"data_dir": "{}"}}"#, dir.path().display()))
            .expect("config");
    let headers = std::collections::HashMap::new();

    {
        let db = Instance::open(config.clone()).expect("open");
        db.set_graphql_schema(GQL_SCHEMA).expect("schema");
        db.graphql(
            r#"mutation {
                addPost(input: [{title: "Hello", author: {name: "Ann"}}]) {
                    numUids
                }
            }"#,
            None,
            serde_json::json!({}),
            &headers,
        )
        .expect("add");
        db.flush().expect("flush");
    }

    let db = Instance::open(config).expect("reopen");
    assert_eq!(db.graphql_schema().as_deref(), Some(GQL_SCHEMA));
    let queried = db
        .graphql(
            r#"{ queryPost(filter: {title: {anyofterms: "Hello"}}) {
                title author { name }
            } }"#,
            None,
            serde_json::json!({}),
            &headers,
        )
        .expect("query after reopen");
    let text = queried.to_string();
    assert!(text.contains("Hello"), "{text}");
    assert!(text.contains("Ann"), "{text}");
}

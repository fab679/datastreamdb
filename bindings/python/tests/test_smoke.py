"""Smoke tests for the Python bindings (needs `maturin develop`)."""

import json

import pytest

datastreamdb = pytest.importorskip("datastreamdb")


def test_version():
    assert datastreamdb.version().count(".") == 2


def test_isolated_instances():
    a = datastreamdb.Instance("{}")
    b = datastreamdb.Instance("{}")
    assert a.id() != b.id()
    a.put("name", "Ada")
    assert a.get("name") == "Ada"
    assert b.get("name") is None


def test_execute_envelope():
    db = datastreamdb.Instance("{}")
    res = json.loads(db.execute('{"op":"ping"}'))
    assert res["ok"] is True
    assert res["instance"] == db.id()

def test_execute_result_envelope():
    db = datastreamdb.Instance("{}")
    success = json.loads(db.execute_result('{"op":"ping"}'))
    assert success["ok"] is True
    assert success["result"]["instance"] == db.id()

    failure = json.loads(db.execute_result("{"))
    assert failure["ok"] is False
    assert failure["error"]["code"] == "bad_request"
    assert isinstance(failure["error"]["message"], str)


def test_dql_relationship_query():
    db = datastreamdb.Instance("{}")
    db.dql_alter("name: string @index(exact) .\nemail: string @index(exact) .\nfriend: [uid] @reverse .\ntype Person {\n name\n friend\n}")
    db.dql_mutate('{ set { _:a <name> "Ada" .\n_:b <name> "Bob" .\n_:a <friend> _:b .\n} }')
    result = db.dql_query('{ people(func: eq(name, "Ada")) { name friend { name } } }')
    assert "Ada" in result
    assert "Bob" in result
    bound = db.dql_query_with_variables(
        'query find($name: string!) { q(func: eq(name, $name)) { name } }',
        json.dumps({"name": "Bob"}),
    )
    assert "Bob" in bound
    schema = json.loads(db.dql_schema())
    assert any(pred["predicate"] == "name" for pred in schema["predicates"])
    plan = json.loads(db.dql_schema_plan("name: string @index(exact) ."))
    assert plan["valid"] is True
    assert plan["predicates"][0]["action"] == "unchanged"
    assert json.loads(db.dql_migrate("001-base", "nickname: string ."))["applied"] is True
    assert json.loads(db.dql_migrate("001-base", "nickname: string ."))["applied"] is False
    assert len(json.loads(db.dql_migrations())["migrations"]) == 1
    upsert = """
upsert {
  query find($email: string!) { matches(func: eq(email, $email)) { matched as uid } }
  mutation @if(eq(len(matched), 0)) {
    set { _:person <email> "ada@example.test" . }
  }
  mutation @if(eq(len(matched), 1)) {
    set { uid(matched) <name> "Ada" . }
  }
}
"""
    json.loads(db.dql_upsert(upsert, json.dumps({"email": "ada@example.test"})))
    json.loads(db.dql_upsert(upsert, json.dumps({"email": "ada@example.test"})))
    assert "Ada" in db.dql_query(
        '{ q(func: eq(email, "ada@example.test")) { email name } }'
    )


def test_desired_schema_and_confirmed_drops():
    db = datastreamdb.Instance("{}")
    db.dql_schema_apply_desired(
        "name: string .\nage: int .\ntype Person {\n name\n age\n}"
    )
    db.dql_mutate('{ set { _:a <name> "Ada" .\n_:a <age> "37"^^<xs:int> .\n} }')

    desired = "name: string .\ntype Person {\n name\n}"
    diff = json.loads(db.dql_schema_diff(desired))
    assert diff["requires_confirmation"] is True
    assert diff["dropped_predicates"] == ["age"]
    with pytest.raises(RuntimeError):
        db.dql_schema_apply_desired(desired)
    db.dql_schema_apply_desired(desired, confirm_changes=True)
    assert json.loads(db.dql_query("{ q(func: has(age)) { age } }"))["q"] == []

    db.dql_alter("obsolete: string .")
    with pytest.raises(RuntimeError):
        db.dql_drop_predicate("obsolete")
    db.dql_drop_predicate("obsolete", confirm=True)


def test_graphql_and_subscription():
    db = datastreamdb.Instance("{}")
    db.set_graphql_schema(
        """
        type Post @withSubscription {
          id: ID!
          title: String @search(by: [term])
        }
        """
    )
    added = json.loads(db.graphql('mutation { addPost(input: [{title: "Hello"}]) { numUids } }'))
    assert added["data"]["addPost"]["numUids"] == 1

    sub = db.graphql_subscribe("subscription { queryPost { title } }")
    initial = json.loads(db.graphql_next(sub, 0))
    assert initial["changed"] is True

    db.graphql('mutation { addPost(input: [{title: "Second"}]) { numUids } }')
    changed = json.loads(db.graphql_next(sub, 1000))
    assert changed["changed"] is True
    assert db.graphql_unsubscribe(sub) is True

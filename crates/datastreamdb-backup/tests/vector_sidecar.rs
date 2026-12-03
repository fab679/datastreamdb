//! Backup/restore coverage for opaque vector index sidecars.

use std::sync::Arc;

use datastreamdb_backup::backup::{BackupRequest, write_backup};
use datastreamdb_backup::restore::{RestoreRequest, restore_stream};
use datastreamdb_posting::PostingEngine;
use datastreamdb_proto::{DirectedEdge, EdgeOp, ValType};
use datastreamdb_schema::SchemaState;
use datastreamdb_store::MemoryBackend;
use datastreamdb_types::Value;

fn write_binary(engine: &Arc<PostingEngine>, attr: &str, bytes: &[u8]) {
    let key = datastreamdb_x::data_key(attr, 1);
    let txn = engine.begin();
    let list = txn.get(&key).expect("sidecar list");
    let mut edge = DirectedEdge {
        entity: 1,
        attr: attr.to_owned(),
        op: EdgeOp::Ovr as i32,
        value_type: ValType::Binary as i32,
        value: bytes.to_vec(),
        ..DirectedEdge::default()
    };
    let conflict = list
        .add_mutation(txn.start_ts(), &mut edge, engine.schema())
        .expect("sidecar mutation");
    txn.add_conflict_key(conflict);
    engine.commit(&txn).expect("commit sidecar");
}

#[test]
fn vector_sidecar_postings_survive_backup_and_restore() {
    let source_store = Arc::new(MemoryBackend::new());
    let source_schema = Arc::new(SchemaState::new());
    let source = PostingEngine::open(source_store, source_schema.clone(), 32);
    let index_attr = format!("0-embedding{}", datastreamdb_tok::index::VEC_ENTRY);
    let marker_attr = format!("0-embedding{}", datastreamdb_tok::index::VEC_DEAD);
    let graph = br#"{"version":1,"nodes":[1,2,3]}"#;
    write_binary(&source, &index_attr, graph);
    write_binary(&source, &marker_attr, &42u64.to_be_bytes());

    let mut backup = Vec::new();
    write_backup(
        &source,
        &source_schema,
        &BackupRequest {
            read_ts: source.read_ts(),
            ..BackupRequest::default()
        },
        &mut backup,
    )
    .expect("write backup");

    let restored_store = Arc::new(MemoryBackend::new());
    let restored_schema = Arc::new(SchemaState::new());
    let restored = PostingEngine::open(restored_store, restored_schema.clone(), 32);
    restore_stream(
        &restored,
        &restored_schema,
        &RestoreRequest {
            compression: "snappy".to_owned(),
            ..RestoreRequest::default()
        },
        backup.as_slice(),
    )
    .expect("restore backup");

    for (attr, expected) in [
        (index_attr, graph.to_vec()),
        (marker_attr, 42u64.to_be_bytes().to_vec()),
    ] {
        let key = datastreamdb_x::data_key(&attr, 1);
        let list = restored
            .get_list(&key, restored.read_ts())
            .expect("restored sidecar list");
        let value = list
            .value(restored.read_ts())
            .expect("restored sidecar value");
        assert_eq!(value.tid, datastreamdb_types::TypeId::Binary);
        assert_eq!(value.value, Value::Binary(expected));
    }
}

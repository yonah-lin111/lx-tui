//! 单元测试；仅测试构建编译。
use std::path::Path;

use crate::db::chat::{MessageAttachmentInput, MessageAttachmentKind, ModelSnapshot};
use crate::db::{Database, SCHEMA_VERSION};

#[test]
fn v52_upgrades_to_v53_and_allows_remote_attachment_kind() {
    let mut db = Database::open_in_memory().expect("open in memory");
    // 回退构造 v52 形态（CHECK 约束不含 'remote'）。
    db.conn
            .execute_batch(
                "DROP INDEX IF EXISTS idx_agent_message_attachment_message;
                 DROP TABLE agent_message_attachment;
                 CREATE TABLE agent_message_attachment (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     external_id TEXT NOT NULL UNIQUE,
                     message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
                     position INTEGER NOT NULL CHECK (position >= 0),
                     kind TEXT NOT NULL CHECK (kind IN ('file', 'folder', 'image', 'skill', 'mcp', 'subagent', 'external')),
                     label TEXT NOT NULL,
                     marker_start INTEGER,
                     marker_end INTEGER,
                     source_path TEXT,
                     mime TEXT,
                     width INTEGER,
                     height INTEGER,
                     UNIQUE(message_id, position)
                 );
                 CREATE INDEX idx_agent_message_attachment_message
                     ON agent_message_attachment(message_id, position);
                 PRAGMA user_version = 52;",
            )
            .expect("create v52 table");

    db.migrate().expect("upgrade v52 -> v53");
    let version: i64 = db
        .conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("user_version");
    assert_eq!(version, SCHEMA_VERSION);
    const { assert!(SCHEMA_VERSION >= 53) };

    let integrity: String = db
        .conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");

    let ws = Path::new("/tmp/v53-remote-att");
    db.trust_workspace(ws, "v53-remote").expect("trust");
    let committed = db
        .begin_turn_with_attachments(
            ws,
            None,
            "@[refer-remote](yonha-ubuntu) check",
            &[MessageAttachmentInput {
                kind: MessageAttachmentKind::Remote,
                label: "yonha-ubuntu".into(),
                marker_start: Some(0),
                marker_end: Some(30),
                source_path: Some(r#"{"host_id":"yonha-ubuntu"}"#.into()),
                mime: None,
                width: None,
                height: None,
            }],
            &ModelSnapshot {
                provider: "deepseek".into(),
                model: "deepseek-v4-pro".into(),
                variant: Some("high".into()),
            },
        )
        .expect("remote attachment must persist cleanly");
    assert_eq!(committed.attachments.len(), 1);
    assert_eq!(committed.attachments[0].kind, MessageAttachmentKind::Remote);
}

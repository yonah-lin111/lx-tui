use std::path::PathBuf;

use crate::db::chat::{Database, MessageAttachmentInput, MessageAttachmentKind, ModelSnapshot};
use crate::db::{DbError, SCHEMA_VERSION};

fn temp_db(name: &str) -> (Database, PathBuf) {
    let dir = std::env::temp_dir().join(format!("lx-test-att-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create dir");
    let path = dir.join("test.db");
    let db = Database::open(&path).expect("open");
    let workspace = dir.join("workspace");
    std::fs::create_dir_all(&workspace).expect("create ws");
    db.trust_workspace(&workspace, "ws").expect("trust");
    (db, workspace)
}

fn test_model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-4o".into(),
        variant: None,
    }
}

#[test]
fn begin_turn_with_attachments_and_load_metadata() {
    let (db, workspace) = temp_db("begin_turn_att");
    let img_path = workspace.join("test.png");
    let img: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> =
        image::ImageBuffer::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(
        &mut std::io::Cursor::new(&mut png_bytes),
        image::ImageFormat::Png,
    )
    .expect("encode png");
    std::fs::write(&img_path, &png_bytes).expect("write test png");
    let img_path_str = img_path.to_string_lossy().into_owned();

    let attachments = vec![
        MessageAttachmentInput {
            kind: MessageAttachmentKind::File,
            label: "src/main.rs".into(),
            marker_start: Some(0),
            marker_end: Some(15),
            source_path: Some("src/main.rs".into()),
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentInput {
            kind: MessageAttachmentKind::Image,
            label: "test.png".into(),
            marker_start: Some(16),
            marker_end: Some(40),
            source_path: Some(img_path_str.clone()),
            mime: Some("image/png".into()),
            width: Some(4),
            height: Some(4),
        },
    ];

    let committed = db
        .begin_turn_with_attachments(
            &workspace,
            None,
            "Check this image",
            &attachments,
            &test_model(),
        )
        .expect("begin turn with attachments");

    let messages = db
        .load_chat_session(&workspace, &committed.session_id)
        .expect("load session")
        .expect("session exists");

    assert_eq!(messages.len(), 2);
    let user_msg = &messages[0];
    assert_eq!(user_msg.role, "user");
    assert_eq!(user_msg.attachments.len(), 2);

    let att0 = &user_msg.attachments[0];
    assert_eq!(att0.position, 0);
    assert_eq!(att0.kind, MessageAttachmentKind::File);
    assert_eq!(att0.label, "src/main.rs");
    assert_eq!(att0.marker_start, Some(0));
    assert_eq!(att0.marker_end, Some(15));

    let att1 = &user_msg.attachments[1];
    assert_eq!(att1.position, 1);
    assert_eq!(att1.kind, MessageAttachmentKind::Image);
    assert_eq!(att1.label, "test.png");
    let archived_path = att1.source_path.as_deref().expect("archived path");
    assert!(
        archived_path.contains(&format!("/session/{}/image/", committed.session_id)),
        "图片应归档在 ~/.lx-t[-dev]/session/<session_id>/image/ 下: {archived_path}"
    );
    assert_eq!(att1.mime.as_deref(), Some("image/png"));
    assert_eq!(att1.width, Some(4));
    assert_eq!(att1.height, Some(4));

    // 删除原始桌面/工作区图片后，仍可从 ~/.lx-t[-dev]/session/<session_id>/image/ 归档副本读取
    std::fs::remove_file(&img_path).expect("remove original image");
    let refs = db.referenced_attachment_paths().expect("referenced paths");
    assert!(refs.contains(archived_path));

    let payloads = db
        .load_image_payloads(&workspace, &committed.session_id, &[&att1.id])
        .expect("load payloads after original deleted");
    assert!(payloads.get(&att1.id).is_some_and(|b| !b.is_empty()));

    let _ = std::fs::remove_file(archived_path);

    // 跨 session 读取或查不存在的附件应报错
    let cross = db.load_image_payloads(&workspace, "other_sess", &[&att1.id]);
    assert!(cross.is_err());
}

#[test]
fn image_only_turn_accepted() {
    let (db, workspace) = temp_db("image_only");
    let attachments = vec![MessageAttachmentInput {
        kind: MessageAttachmentKind::Image,
        label: "screenshot.png".into(),
        marker_start: Some(0),
        marker_end: Some(32),
        source_path: Some("/tmp/screenshot.png".into()),
        mime: Some("image/png".into()),
        width: Some(200),
        height: Some(100),
    }];

    let committed = db
        .begin_turn_with_attachments(&workspace, None, "   ", &attachments, &test_model())
        .expect("begin image only");

    let messages = db
        .load_chat_session(&workspace, &committed.session_id)
        .expect("load session")
        .expect("session exists");

    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].attachments.len(), 1);
}

#[test]
fn empty_text_and_attachments_rejected() {
    let (db, workspace) = temp_db("empty_rejected");
    let err = db
        .begin_turn_with_attachments(&workspace, None, "   ", &[], &test_model())
        .unwrap_err();
    assert!(matches!(err, DbError::InvalidDraft));
}

#[test]
fn cascade_delete_cleans_attachments() {
    let (db, workspace) = temp_db("cascade_att");
    let attachments = vec![MessageAttachmentInput {
        kind: MessageAttachmentKind::Image,
        label: "img.png".into(),
        marker_start: Some(0),
        marker_end: Some(25),
        source_path: Some("/tmp/img.png".into()),
        mime: Some("image/png".into()),
        width: Some(50),
        height: Some(50),
    }];

    let committed = db
        .begin_turn_with_attachments(&workspace, None, "hi", &attachments, &test_model())
        .expect("begin");

    let count: i64 = db
        .conn
        .query_row("SELECT count(*) FROM agent_message_attachment", [], |r| {
            r.get(0)
        })
        .expect("count");
    assert_eq!(count, 1);

    db.delete_chat_session(&workspace, &committed.session_id)
        .expect("delete session");

    let count_after: i64 = db
        .conn
        .query_row("SELECT count(*) FROM agent_message_attachment", [], |r| {
            r.get(0)
        })
        .expect("count after");
    assert_eq!(count_after, 0);
}

#[test]
fn v18_schema_integrity_and_foreign_keys() {
    let (db, _) = temp_db("schema_check");
    let version: i64 = db
        .conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    let fk_violations: Vec<String> = db
        .conn
        .prepare("PRAGMA foreign_key_check")
        .expect("prep fk")
        .query_map([], |r| Ok(format!("{:?}", r.get::<_, String>(0))))
        .expect("query fk")
        .filter_map(std::result::Result::ok)
        .collect();
    assert!(
        fk_violations.is_empty(),
        "foreign key violations: {fk_violations:?}"
    );

    let integrity: String = db
        .conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .expect("integrity");
    assert_eq!(integrity, "ok");
}

#[test]
fn skill_attachments_are_accepted_and_loaded() {
    let (db, workspace) = temp_db("skill_kind");
    let attachments = vec![MessageAttachmentInput {
        kind: MessageAttachmentKind::Skill,
        label: "release-checklist".into(),
        marker_start: Some(0),
        marker_end: Some(20),
        source_path: Some("/skills/release-checklist/SKILL.md".into()),
        mime: None,
        width: None,
        height: None,
    }];
    let committed = db
        .begin_turn_with_attachments(
            &workspace,
            None,
            "cut a release",
            &attachments,
            &test_model(),
        )
        .expect("skill attachment accepted");
    assert_eq!(SCHEMA_VERSION, crate::db::SCHEMA_VERSION_FOR_TESTS);
    let meta = db
        .load_message_attachments(&committed.user_message_id)
        .expect("attachments");
    assert_eq!(meta[0].kind, MessageAttachmentKind::Skill);
    assert_eq!(meta[0].label, "release-checklist");
}

#[test]
fn mcp_subagent_and_external_attachments_are_accepted_and_loaded() {
    let (db, workspace) = temp_db("mention_kinds");
    let attachments = vec![
        MessageAttachmentInput {
            kind: MessageAttachmentKind::External,
            label: "opencode:gpt-5".into(),
            marker_start: Some(0),
            marker_end: Some(33),
            source_path: None,
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentInput {
            kind: MessageAttachmentKind::Mcp,
            label: "codegraph".into(),
            marker_start: Some(34),
            marker_end: Some(57),
            source_path: None,
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentInput {
            kind: MessageAttachmentKind::Subagent,
            label: "explorer".into(),
            marker_start: Some(58),
            marker_end: Some(85),
            source_path: None,
            mime: None,
            width: None,
            height: None,
        },
    ];
    let committed = db
        .begin_turn_with_attachments(
            &workspace,
            None,
            "run with mentions",
            &attachments,
            &test_model(),
        )
        .expect("mention attachments accepted");
    let meta = db
        .load_message_attachments(&committed.user_message_id)
        .expect("attachments");
    assert_eq!(meta.len(), 3);
    assert_eq!(meta[0].kind, MessageAttachmentKind::External);
    assert_eq!(meta[0].label, "opencode:gpt-5");
    assert_eq!(meta[1].kind, MessageAttachmentKind::Mcp);
    assert_eq!(meta[1].label, "codegraph");
    assert_eq!(meta[2].kind, MessageAttachmentKind::Subagent);
    assert_eq!(meta[2].label, "explorer");
}

#[test]
fn v40_database_upgrades_to_v41_preserving_rows_and_enabling_mention_kinds() {
    let dir = std::env::temp_dir().join(format!("lx-test-att-v40-v41-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create dir");
    let db_path = dir.join("test.db");
    let workspace = dir.join("workspace");
    std::fs::create_dir_all(&workspace).expect("create ws");

    let user_message_id = {
        let db = Database::open(&db_path).expect("open initial db");
        db.trust_workspace(&workspace, "ws").expect("trust");
        let committed = db
            .begin_turn(&workspace, None, "v40 user prompt", &test_model())
            .expect("begin v40 turn");

        // Downgrade `agent_message_attachment` to exact v18 -> v20 (v40) schema and version 40.
        db.conn
            .execute_batch(
                r#"DROP INDEX IF EXISTS idx_agent_message_attachment_message;
                   DROP TABLE agent_message_attachment;
                   CREATE TABLE agent_message_attachment (
                       id INTEGER PRIMARY KEY AUTOINCREMENT,
                       external_id TEXT NOT NULL UNIQUE,
                       message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
                       position INTEGER NOT NULL CHECK (position >= 0),
                       kind TEXT NOT NULL CHECK (kind IN ('file', 'folder', 'image')),
                       label TEXT NOT NULL,
                       marker_start INTEGER,
                       marker_end INTEGER,
                       source_path TEXT,
                       mime TEXT,
                       width INTEGER,
                       height INTEGER,
                       UNIQUE(message_id, position),
                       CHECK ((marker_start IS NULL AND marker_end IS NULL) OR
                              (marker_start >= 0 AND marker_end > marker_start)),
                       CHECK (kind <> 'image' OR
                              (mime IN ('image/png', 'image/jpeg') AND source_path IS NOT NULL
                               AND width > 0 AND height > 0))
                   );
                   CREATE TABLE agent_message_attachment_v20 (
                       id INTEGER PRIMARY KEY AUTOINCREMENT,
                       external_id TEXT NOT NULL UNIQUE,
                       message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
                       position INTEGER NOT NULL CHECK (position >= 0),
                       kind TEXT NOT NULL CHECK (kind IN ('file', 'folder', 'image', 'skill')),
                       label TEXT NOT NULL,
                       marker_start INTEGER,
                       marker_end INTEGER,
                       source_path TEXT,
                       mime TEXT,
                       width INTEGER,
                       height INTEGER,
                       UNIQUE(message_id, position),
                       CHECK ((marker_start IS NULL AND marker_end IS NULL) OR
                              (marker_start >= 0 AND marker_end > marker_start)),
                       CHECK (kind <> 'image' OR
                              (mime IN ('image/png', 'image/jpeg') AND source_path IS NOT NULL
                               AND width > 0 AND height > 0))
                   );
                   DROP TABLE agent_message_attachment;
                   ALTER TABLE agent_message_attachment_v20 RENAME TO agent_message_attachment;
                   CREATE INDEX idx_agent_message_attachment_message
                       ON agent_message_attachment(message_id, position);"#,
            )
            .expect("set v40 attachment schema");

        for (ext_id, pos, kind, label, start, end, src, mime, w, h) in [
            (
                "att-v40-file",
                0_i64,
                "file",
                "src/main.rs",
                Some(0_i64),
                Some(12_i64),
                Some("src/main.rs"),
                None,
                None,
                None,
            ),
            (
                "att-v40-folder",
                1_i64,
                "folder",
                "src/ui/",
                Some(13_i64),
                Some(21_i64),
                Some("src/ui/"),
                None,
                None,
                None,
            ),
            (
                "att-v40-image",
                2_i64,
                "image",
                "shot.png",
                Some(22_i64),
                Some(44_i64),
                Some("/tmp/v40-shot.png"),
                Some("image/png"),
                Some(32_i64),
                Some(16_i64),
            ),
            (
                "att-v40-skill",
                3_i64,
                "skill",
                "grill-me",
                Some(45_i64),
                Some(71_i64),
                Some("/skills/grill-me/SKILL.md"),
                None,
                None,
                None,
            ),
        ] {
            db.conn
                .execute(
                    r#"INSERT INTO agent_message_attachment
                           (external_id, message_id, position, kind, label, marker_start, marker_end,
                            source_path, mime, width, height)
                       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"#,
                    rusqlite::params![
                        ext_id,
                        committed.user_message_id,
                        pos,
                        kind,
                        label,
                        start,
                        end,
                        src,
                        mime,
                        w,
                        h,
                    ],
                )
                .expect("seed v40 attachment row");
        }

        // Confirm v40 CHECK constraint rejects `mcp` before upgrade.
        let pre_mcp = db.conn.execute(
            r#"INSERT INTO agent_message_attachment
                   (external_id, message_id, position, kind, label)
               VALUES ('att-pre-mcp', ?1, 99, 'mcp', 'codegraph')"#,
            rusqlite::params![committed.user_message_id],
        );
        assert!(pre_mcp.is_err(), "v40 schema must reject mcp kind");

        db.conn
            .execute_batch("PRAGMA user_version = 40;")
            .expect("set user_version = 40");
        committed.user_message_id
    };

    // Run real v40 -> latest migration on reopen.
    let db = Database::open(&db_path).expect("migrate v40 -> latest");
    let version: i64 = db
        .conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .expect("read user_version");
    assert!(version >= 41);
    const { assert!(SCHEMA_VERSION >= 41) };
    assert_eq!(version, SCHEMA_VERSION);

    // Pre-existing v40 rows are preserved intact.
    let loaded = db
        .load_message_attachments(&user_message_id)
        .expect("load migrated attachments");
    assert_eq!(loaded.len(), 4);
    assert_eq!(loaded[0].id, "att-v40-file");
    assert_eq!(loaded[0].kind, MessageAttachmentKind::File);
    assert_eq!(loaded[0].label, "src/main.rs");
    assert_eq!(loaded[0].marker_start, Some(0));
    assert_eq!(loaded[0].marker_end, Some(12));
    assert_eq!(loaded[0].source_path.as_deref(), Some("src/main.rs"));

    assert_eq!(loaded[1].id, "att-v40-folder");
    assert_eq!(loaded[1].kind, MessageAttachmentKind::Folder);
    assert_eq!(loaded[1].label, "src/ui/");
    assert_eq!(loaded[1].source_path.as_deref(), Some("src/ui/"));

    assert_eq!(loaded[2].id, "att-v40-image");
    assert_eq!(loaded[2].kind, MessageAttachmentKind::Image);
    assert_eq!(loaded[2].label, "shot.png");
    assert_eq!(loaded[2].source_path.as_deref(), Some("/tmp/v40-shot.png"));
    assert_eq!(loaded[2].mime.as_deref(), Some("image/png"));
    assert_eq!(loaded[2].width, Some(32));
    assert_eq!(loaded[2].height, Some(16));

    assert_eq!(loaded[3].id, "att-v40-skill");
    assert_eq!(loaded[3].kind, MessageAttachmentKind::Skill);
    assert_eq!(loaded[3].label, "grill-me");
    assert_eq!(
        loaded[3].source_path.as_deref(),
        Some("/skills/grill-me/SKILL.md")
    );

    // Inserting `mcp`, `subagent`, and `external` rows succeeds after v41 migration.
    for (ext_id, pos, kind, label) in [
        ("att-v41-mcp", 4_i64, "mcp", "codegraph"),
        ("att-v41-subagent", 5_i64, "subagent", "explorer"),
        ("att-v41-external", 6_i64, "external", "opencode:gpt-5"),
    ] {
        db.conn
            .execute(
                r#"INSERT INTO agent_message_attachment
                       (external_id, message_id, position, kind, label, marker_start, marker_end)
                   VALUES (?1, ?2, ?3, ?4, ?5, 0, 10)"#,
                rusqlite::params![ext_id, user_message_id, pos, kind, label],
            )
            .expect("v41 kind accepted");
    }
    assert_eq!(
        db.load_message_attachments(&user_message_id)
            .expect("reload after inserts")
            .len(),
        7
    );

    // Invalid kind fails CHECK constraint.
    let invalid = db.conn.execute(
        r#"INSERT INTO agent_message_attachment
               (external_id, message_id, position, kind, label)
           VALUES ('att-v41-bogus', ?1, 7, 'bogus', 'nope')"#,
        rusqlite::params![user_message_id],
    );
    assert!(invalid.is_err(), "v41 CHECK constraint must reject 'bogus'");

    // Index exists.
    let index_count: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_agent_message_attachment_message'",
            [],
            |r| r.get(0),
        )
        .expect("query index");
    assert_eq!(index_count, 1);

    // Integrity check is ok before cascade delete.
    let integrity: String = db
        .conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");

    // ON DELETE CASCADE deletes attachments when parent message is deleted.
    db.conn
        .execute(
            "DELETE FROM agent_message WHERE external_id = ?1",
            rusqlite::params![user_message_id],
        )
        .expect("delete parent message");
    let remaining: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM agent_message_attachment WHERE message_id = ?1",
            rusqlite::params![user_message_id],
            |r| r.get(0),
        )
        .expect("count remaining attachments");
    assert_eq!(remaining, 0, "ON DELETE CASCADE must remove attachments");

    let integrity_after: String = db
        .conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .expect("integrity_check after delete");
    assert_eq!(integrity_after, "ok");

    let _ = std::fs::remove_dir_all(&dir);
}

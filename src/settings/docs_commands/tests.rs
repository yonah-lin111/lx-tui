//! Docs `/` 自定义纯 Markdown 命令文件存储单测。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::*;

fn temp_root(label: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("lx-tui-docs-cmd-{label}-{nanos:x}-{seq:x}"));
    std::fs::create_dir_all(&dir).expect("create temp root");
    dir
}

#[test]
fn docs_command_validation_and_crud_work() {
    assert!(validate_docs_command_name("standup-note").is_ok());
    assert!(validate_docs_command_name("note").is_err());
    assert!(validate_docs_command_name("Meeting").is_err());
    assert!(validate_docs_command_name("123bad").is_err());
    assert!(validate_docs_command_name("../escape").is_err());

    let root = temp_root("crud");
    let record = DocsCommandRecord {
        name: "standup".into(),
        description: "Daily notes".into(),
        body: "## Yesterday\n- Done\n## Today\n- Next".into(),
        path: PathBuf::new(),
    };
    save_docs_command(&root, &record, false).expect("save docs command");
    assert!(save_docs_command(&root, &record, false).is_err());

    let (listed, errors) = list_docs_commands(&root);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "standup");
    assert_eq!(listed[0].description, "Daily notes");
    assert_eq!(listed[0].body, "## Yesterday\n- Done\n## Today\n- Next");

    let renamed = rename_docs_command(&listed[0].path, "daily").expect("rename");
    assert_eq!(renamed.file_stem().and_then(|s| s.to_str()), Some("daily"));
    let (listed2, _) = list_docs_commands(&root);
    assert_eq!(listed2.len(), 1);
    assert_eq!(listed2[0].name, "daily");

    delete_docs_command(&listed2[0].path).expect("delete");
    assert!(list_docs_commands(&root).0.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn docs_command_frontmatter_quotes_multiline_and_empty_body() {
    let root = temp_root("frontmatter");
    // 空正文在存储层直接拒绝。
    let empty_body = DocsCommandRecord {
        name: "empty".into(),
        description: "desc".into(),
        body: "   \n\t ".into(),
        path: PathBuf::new(),
    };
    assert!(matches!(
        save_docs_command(&root, &empty_body, true),
        Err(CommandsError::InvalidMetadata(_))
    ));

    // 多行 description 在保存与解析阶段均拒绝。
    let multiline = DocsCommandRecord {
        name: "multi".into(),
        description: "line1\n---\nbody".into(),
        body: "# Valid".into(),
        path: PathBuf::new(),
    };
    assert!(matches!(
        save_docs_command(&root, &multiline, true),
        Err(CommandsError::InvalidMetadata(_))
    ));
    let escaped_newline = "---\ndescription: \"line1\\nline2\"\n---\n# Valid\n";
    assert!(parse_docs_command("multi", escaped_newline, Path::new("multi.md")).is_err());

    // 含引号、冒号、反斜杠与首尾空白的 description 往返无损。
    for (idx, desc) in [
        "\"Note\" template",
        "foo: bar",
        "  padded desc  ",
        "path\\to\\file",
        "\"quoted\"",
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("roundtrip-{idx}");
        let record = DocsCommandRecord {
            name: name.clone(),
            description: desc.to_string(),
            body: "## Body".into(),
            path: PathBuf::new(),
        };
        save_docs_command(&root, &record, false).expect("save roundtrip");
        let text = std::fs::read_to_string(docs_commands_dir(&root).join(format!("{name}.md")))
            .expect("read saved file");
        let parsed = parse_docs_command(&name, &text, Path::new("tmp.md")).expect("parse");
        assert_eq!(parsed.description, desc, "description roundtrip for {name}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn docs_command_case_only_rename_and_case_collision_safety() {
    let root = temp_root("case-safety");
    let standup = DocsCommandRecord {
        name: "standup".into(),
        description: "Daily".into(),
        body: "## Standup".into(),
        path: PathBuf::new(),
    };
    save_docs_command(&root, &standup, false).expect("save standup");

    // 异大小写同名保存（即使 overwrite=true）也拒绝，防止 APFS 静默覆盖。
    let standup_upper = DocsCommandRecord {
        name: "Standup".into(),
        description: "Other".into(),
        body: "## Other".into(),
        path: PathBuf::new(),
    };
    assert!(matches!(
        save_docs_command(&root, &standup_upper, true),
        Err(CommandsError::AlreadyExists(_))
    ));

    // 仅改大小写重命名同一文件应成功且磁盘文件名同步更新。
    let old_path = docs_commands_dir(&root).join("standup.md");
    let renamed = rename_docs_command(&old_path, "Standup").expect("case-only rename");
    assert_eq!(
        renamed.file_stem().and_then(|s| s.to_str()),
        Some("Standup")
    );
    let (listed, errors) = list_docs_commands(&root);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "Standup");

    // 另一命令重命名成异大小写冲突名应被拒绝。
    let daily = DocsCommandRecord {
        name: "daily".into(),
        description: "Daily".into(),
        body: "## Daily".into(),
        path: PathBuf::new(),
    };
    save_docs_command(&root, &daily, false).expect("save daily");
    let daily_path = docs_commands_dir(&root).join("daily.md");
    assert!(matches!(
        rename_docs_command(&daily_path, "standup"),
        Err(CommandsError::AlreadyExists(_))
    ));

    let _ = std::fs::remove_dir_all(&root);
}

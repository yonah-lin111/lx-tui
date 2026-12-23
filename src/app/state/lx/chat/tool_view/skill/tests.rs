use std::path::PathBuf;

use super::{PREVIEW_LINE_CAP, SkillDetailView};
use crate::app::state::ToolDetailView;
use crate::skills::{SkillEntry, SkillScope, SkillSource};

fn sample_entries() -> Vec<SkillEntry> {
    vec![SkillEntry {
        name: "lx-grill".into(),
        description: "Interview the user relentlessly".into(),
        path: PathBuf::from("/Users/test/.lx-t-dev/skills/.system/lx-grill/SKILL.md"),
        scope: SkillScope::User,
        source: SkillSource::System,
        enabled: true,
        shadowed_by: None,
    }]
}

#[test]
fn from_arguments_matches_registered_skill_and_extracts_range() {
    let entries = sample_entries();
    let args = r#"{"path":"/Users/test/.lx-t-dev/skills/.system/lx-grill/SKILL.md","offset":10,"limit":20}"#;
    let view = SkillDetailView::from_arguments_with_entries(args, &entries).expect("skill view");
    assert_eq!(view.name, "lx-grill");
    assert_eq!(view.description, "Interview the user relentlessly");
    assert_eq!(view.scope, "user");
    assert_eq!(view.source, "system");
    assert_eq!(view.range.as_deref(), Some("10-29"));
    assert_eq!(view.read_lines, None);
    assert!(view.preview_lines.is_empty());

    let normal_args = r#"{"path":"/Users/test/repo/src/main.rs"}"#;
    assert!(SkillDetailView::from_arguments_with_entries(normal_args, &entries).is_none());
}

#[test]
fn from_result_json_prefers_persisted_skill_meta_and_strips_frontmatter_and_line_numbers() {
    let mut lines = vec![
        "1: ---".to_string(),
        "2: name: lx-grill".to_string(),
        "3: description: Interview".to_string(),
        "4: ---".to_string(),
        "5: ".to_string(),
        "6: # lx Grill".to_string(),
    ];
    for idx in 1..=(PREVIEW_LINE_CAP + 5) {
        lines.push(format!("{}: line {idx}", idx + 6));
    }
    let content = lines.join("\n");
    let result_json = serde_json::json!({
        "tool": "read",
        "kind": "file",
        "path": "/Users/test/.lx-t-dev/skills/.system/lx-grill/SKILL.md",
        "content": content,
        "start_line": 1,
        "end_line": lines.len(),
        "total_lines": lines.len(),
        "truncated": false,
        "skill": {
            "name": "lx-grill",
            "description": "Interview the user",
            "scope": "user",
            "source": "system"
        }
    })
    .to_string();

    let view = SkillDetailView::from_result_json(&result_json, "{}").expect("skill view");
    assert_eq!(view.name, "lx-grill");
    assert_eq!(view.description, "Interview the user");
    assert_eq!(view.read_lines, Some(lines.len()));
    assert_eq!(view.total_lines, Some(lines.len()));
    assert_eq!(view.preview_lines.len(), PREVIEW_LINE_CAP);
    assert_eq!(view.preview_lines[0], "# lx Grill");
    assert_eq!(view.preview_lines[1], "line 1");
    assert_eq!(view.preview_more, 6);
}

#[test]
fn from_result_json_falls_back_to_registry_for_legacy_records_without_skill_field() {
    let entries = sample_entries();
    let legacy_json = serde_json::json!({
        "tool": "read",
        "kind": "file",
        "path": "/Users/test/.lx-t-dev/skills/.system/lx-grill/SKILL.md",
        "content": "1: # Body\n2: hello\n",
        "start_line": 1,
        "end_line": 2,
        "total_lines": 2,
        "truncated": false
    })
    .to_string();

    let view = SkillDetailView::from_result_json_with_entries(&legacy_json, "{}", &entries)
        .expect("legacy fallback");
    assert_eq!(view.name, "lx-grill");
    assert_eq!(view.source, "system");
    assert_eq!(view.preview_lines, vec!["# Body", "hello"]);
    assert_eq!(view.preview_more, 0);

    // 目录与普通文件即使回退也不会误判为 Skill。
    let dir_json = serde_json::json!({
        "tool": "read",
        "kind": "directory",
        "path": "/Users/test/.lx-t-dev/skills/.system/lx-grill/SKILL.md",
        "content": "",
        "start_line": 0,
        "end_line": 0,
        "total_lines": 0,
        "truncated": false
    })
    .to_string();
    assert!(SkillDetailView::from_result_json_with_entries(&dir_json, "{}", &entries).is_none());
}

#[test]
fn preserves_on_empty_settle_keeps_skill_detail() {
    let detail = ToolDetailView::Skill(SkillDetailView {
        name: "lx-grill".into(),
        description: String::new(),
        scope: "user".into(),
        source: "system".into(),
        path: "/tmp/SKILL.md".into(),
        range: None,
        read_lines: None,
        total_lines: None,
        truncated: false,
        preview_lines: Vec::new(),
        preview_more: 0,
    });
    assert!(detail.preserves_on_empty_settle());
}

use std::path::PathBuf;

use super::SkillDetailView;
use crate::app::state::ToolDetailView;
use crate::skills::{SkillEntry, SkillScope, SkillSource};

fn sample_entries() -> Vec<SkillEntry> {
    vec![SkillEntry {
        name: "lx-guide".into(),
        description: "Built-in lx manual".into(),
        path: PathBuf::from("/Users/test/.lx-t-dev/skills/.system/lx-guide/SKILL.md"),
        scope: SkillScope::User,
        source: SkillSource::System,
        enabled: true,
        shadowed_by: None,
    }]
}

#[test]
fn from_arguments_matches_registered_skill_only() {
    let entries = sample_entries();
    let args = r#"{"path":"/Users/test/.lx-t-dev/skills/.system/lx-guide/SKILL.md"}"#;
    let view = SkillDetailView::from_arguments_with_entries(args, &entries).expect("skill view");
    assert_eq!(view.name, "lx-guide");
    assert_eq!(view.scope, "user");
    assert_eq!(view.source, "system");
    assert_eq!(
        view.path,
        "/Users/test/.lx-t-dev/skills/.system/lx-guide/SKILL.md"
    );

    let normal_args = r#"{"path":"/Users/test/repo/src/main.rs"}"#;
    assert!(SkillDetailView::from_arguments_with_entries(normal_args, &entries).is_none());
}

#[test]
fn from_result_json_prefers_persisted_skill_meta() {
    let result_json = serde_json::json!({
        "tool": "read",
        "kind": "file",
        "path": "/Users/test/.lx-t-dev/skills/.system/lx-guide/SKILL.md",
        "content": "1: # lx Guide\n",
        "start_line": 1,
        "end_line": 1,
        "total_lines": 1,
        "truncated": false,
        "skill": {
            "name": "lx-guide",
            "description": "Built-in lx manual",
            "scope": "user",
            "source": "system"
        }
    })
    .to_string();

    let view = SkillDetailView::from_result_json(&result_json, "{}").expect("skill view");
    assert_eq!(view.name, "lx-guide");
    assert_eq!(view.scope, "user");
    assert_eq!(view.source, "system");
}

#[test]
fn from_result_json_falls_back_to_registry_for_legacy_records_without_skill_field() {
    let entries = sample_entries();
    let legacy_json = serde_json::json!({
        "tool": "read",
        "kind": "file",
        "path": "/Users/test/.lx-t-dev/skills/.system/lx-guide/SKILL.md",
        "content": "1: # Body\n2: hello\n",
        "start_line": 1,
        "end_line": 2,
        "total_lines": 2,
        "truncated": false
    })
    .to_string();

    let view = SkillDetailView::from_result_json_with_entries(&legacy_json, "{}", &entries)
        .expect("legacy fallback");
    assert_eq!(view.name, "lx-guide");
    assert_eq!(view.source, "system");

    let dir_json = serde_json::json!({
        "tool": "read",
        "kind": "directory",
        "path": "/Users/test/.lx-t-dev/skills/.system/lx-guide/SKILL.md",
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
        name: "lx-guide".into(),
        scope: "user".into(),
        source: "system".into(),
        path: "/tmp/SKILL.md".into(),
    });
    assert!(detail.preserves_on_empty_settle());
}

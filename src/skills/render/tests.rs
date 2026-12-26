use super::*;
use crate::skills::{SkillScope, SkillSource};
use std::path::PathBuf;

fn entry(name: &str, description: &str) -> SkillEntry {
    SkillEntry {
        name: name.into(),
        description: description.into(),
        path: PathBuf::from(format!("/skills/{name}/SKILL.md")),
        scope: SkillScope::User,
        source: SkillSource::Lx,
        enabled: true,
        shadowed_by: None,
    }
}

#[test]
fn catalog_contains_usage_and_file_paths() {
    let text = render_catalog(&[entry("pdf", "Read PDF files.")], false).expect("catalog");
    for needle in [
        "## Skills",
        "### Available skills",
        "- pdf: Read PDF files. (file: /skills/pdf/SKILL.md)",
        "### How to use skills",
        "`read`",
        "`spawn_agent`",
        "Announce which skill you are using",
    ] {
        assert!(text.contains(needle), "缺少 `{needle}`：{text}");
    }
}

#[test]
fn subagent_catalog_replaces_delegation_policy() {
    let text = render_catalog(&[entry("pdf", "Read PDF files.")], true).expect("catalog");
    assert!(text.contains("If your task names a skill"));
    assert!(!text.contains("`spawn_agent`"));
}

#[test]
fn disabled_and_shadowed_entries_are_omitted() {
    let mut hidden = entry("hidden", "x");
    hidden.enabled = false;
    let mut shadowed = entry("shadow", "x");
    shadowed.shadowed_by = Some(PathBuf::from("/first/SKILL.md"));
    assert!(render_catalog(&[hidden, shadowed], false).is_none());
}

#[test]
fn budget_drops_whole_lines_and_reports_omitted_count() {
    let entries: Vec<SkillEntry> = (0..400)
        .map(|index| entry(&format!("skill{index}"), &"d".repeat(200)))
        .collect();
    let text = render_catalog(&entries, false).expect("catalog");
    assert!(text.chars().count() <= MAX_CATALOG_CHARS + 80);
    assert!(text.contains("additional skills omitted."));
}

#[test]
fn name_first_budget_keeps_all_skill_names_before_dropping_entries() {
    // 构造足够多且描述很长的 skill，使完整描述总长超过 MAX_CATALOG_CHARS，但名称+路径骨架仍在预算内。
    let entries: Vec<SkillEntry> = (0..60)
        .map(|index| {
            entry(
                &format!("skill-{index:02}"),
                &"long description ".repeat(20),
            )
        })
        .collect();
    let (catalog, omitted) = render_catalog_with_omitted(&entries, false);
    let text = catalog.expect("catalog");
    assert_eq!(
        omitted, 0,
        "name-first allocation should preserve all 60 skill names"
    );
    for index in 0..60 {
        assert!(
            text.contains(&format!("- skill-{index:02}")),
            "missing skill-{index:02} in catalog"
        );
    }
    assert!(
        text.contains("read `SKILL.md` to confirm relevance."),
        "shortened/omitted description mode must notify model: {text}"
    );
    assert!(text.chars().count() <= MAX_CATALOG_CHARS);
}

#[test]
fn injection_truncates_on_a_char_boundary() {
    let (block, truncated) = render_injection("big", Path::new("/x/SKILL.md"), "abcdef", 4);
    assert!(truncated);
    assert!(block.contains("abcd"));
    assert!(block.contains("read the file for the rest"));
    assert!(block.starts_with("<skill>\n<name>big</name>"));
}

use std::path::{Path, PathBuf};

use super::{
    SkillEntry, SkillReadMeta, SkillScope, SkillSource,
    match_registered_skill_path_cached_in_entries, match_registered_skill_path_in_entries,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-skills-match-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn entry(name: &str, path: PathBuf, scope: SkillScope, source: SkillSource) -> SkillEntry {
    SkillEntry {
        name: name.to_string(),
        description: format!("{name} desc"),
        path,
        scope,
        source,
        enabled: true,
        shadowed_by: None,
    }
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    std::fs::write(path, content).expect("write file");
}

#[test]
fn matches_exact_case_variant_and_rejects_auxiliary_or_unregistered_files() {
    let base = temp_dir("exact");
    let skill_dir = base.join("skills").join("lx-grill");
    let skill_file = skill_dir.join("SKILL.md");
    let script_file = skill_dir.join("scripts").join("build.sh");
    let ref_file = skill_dir.join("references").join("a.md");
    let unregistered_file = base.join("repo").join("SKILL.md");
    write_file(&skill_file, "---\nname: lx-grill\n---\nbody\n");
    write_file(&script_file, "#!/bin/sh\n");
    write_file(&ref_file, "# ref\n");
    write_file(&unregistered_file, "# random\n");

    let canonical = std::fs::canonicalize(&skill_file).expect("canonical skill");
    let entries = vec![entry(
        "lx-grill",
        canonical.clone(),
        SkillScope::User,
        SkillSource::System,
    )];

    let expected = SkillReadMeta {
        name: "lx-grill".into(),
        scope: "user".into(),
        source: "system".into(),
    };

    assert_eq!(
        match_registered_skill_path_in_entries(&canonical, &entries),
        Some(expected.clone())
    );
    // 大小写变体 `skill.md` 命中同一已注册目录。
    let lowercase_variant = canonical.parent().expect("parent").join("skill.md");
    assert_eq!(
        match_registered_skill_path_in_entries(&lowercase_variant, &entries),
        Some(expected)
    );
    // 同目录下附属脚本与文档返回 None。
    assert_eq!(
        match_registered_skill_path_in_entries(&script_file, &entries),
        None
    );
    assert_eq!(
        match_registered_skill_path_in_entries(&ref_file, &entries),
        None
    );
    // 未注册的普通项目 SKILL.md 返回 None。
    assert_eq!(
        match_registered_skill_path_in_entries(&unregistered_file, &entries),
        None
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(unix)]
#[test]
fn matches_symlinked_skill_directory_and_disabled_entry() {
    let base = temp_dir("symlink");
    let real_dir = base.join("real").join("codebase-memory");
    let real_file = real_dir.join("SKILL.md");
    write_file(&real_file, "---\nname: codebase-memory\n---\nbody\n");

    let link_parent = base.join("skills");
    std::fs::create_dir_all(&link_parent).expect("link parent");
    let link_dir = link_parent.join("codebase-memory");
    std::os::unix::fs::symlink(&real_dir, &link_dir).expect("symlink dir");
    let link_file = link_dir.join("SKILL.md");

    let canonical = std::fs::canonicalize(&real_file).expect("canonical");
    let mut item = entry(
        "codebase-memory",
        canonical,
        SkillScope::User,
        SkillSource::Lx,
    );
    item.enabled = false;
    let entries = vec![item];

    let matched = match_registered_skill_path_in_entries(&link_file, &entries);
    assert_eq!(
        matched,
        Some(SkillReadMeta {
            name: "codebase-memory".into(),
            scope: "user".into(),
            source: "lx".into(),
        })
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn cached_memory_matcher_handles_exact_alias_and_ambiguity() {
    let entries = vec![
        entry(
            "lx-grill",
            PathBuf::from("/real/store/skills/.system/lx-grill/SKILL.md"),
            SkillScope::User,
            SkillSource::System,
        ),
        entry(
            "dup-user",
            PathBuf::from("/home/u/.lx/skills/dup/SKILL.md"),
            SkillScope::User,
            SkillSource::Lx,
        ),
        entry(
            "dup-proj",
            PathBuf::from("/work/.lx/skills/dup/SKILL.md"),
            SkillScope::Project,
            SkillSource::Lx,
        ),
    ];

    // 精确路径命中。
    assert_eq!(
        match_registered_skill_path_cached_in_entries(
            "/real/store/skills/.system/lx-grill/SKILL.md",
            &entries
        )
        .map(|m| m.name),
        Some("lx-grill".to_string())
    );
    // 已知 skills 根下的目录别名唯一命中。
    assert_eq!(
        match_registered_skill_path_cached_in_entries(
            "/alias/.lx-t-dev/skills/lx-grill/skill.md",
            &entries
        )
        .map(|m| m.name),
        Some("lx-grill".to_string())
    );
    // 重名父目录存在歧义时不猜。
    assert_eq!(
        match_registered_skill_path_cached_in_entries("/alias/.lx/skills/dup/SKILL.md", &entries),
        None
    );
    // 非已知 skill 根下的普通 skills/ 目录不误匹配。
    assert_eq!(
        match_registered_skill_path_cached_in_entries(
            "/work/docs/skills/lx-grill/SKILL.md",
            &entries
        ),
        None
    );
    // 非 skills 根下的未注册目录不误匹配。
    assert_eq!(
        match_registered_skill_path_cached_in_entries("/work/docs/lx-grill/SKILL.md", &entries),
        None
    );
}

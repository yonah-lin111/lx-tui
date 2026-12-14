use super::*;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-skills-discover-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn skill(dir: &Path, name: &str) {
    let root = dir.join(name);
    std::fs::create_dir_all(&root).expect("skill dir");
    std::fs::write(
        root.join("SKILL.md"),
        format!("---\ndescription: {name} description\n---\nbody\n"),
    )
    .expect("skill file");
}

#[test]
fn project_roots_take_priority_and_duplicates_are_shadowed() {
    let base = temp_dir("priority");
    let user = base.join("user");
    let agents = base.join("agents");
    let project = base.join("project");
    let project_agents = base.join("project-agents");
    skill(&user, "shared");
    skill(&user, "user-only");
    skill(&project, "shared");
    skill(&project_agents, "project-only");
    let roots = ProjectSkillRoots {
        lx: Some(project),
        agents: Some(project_agents),
    };
    let catalog = discover(
        &user,
        &agents,
        Some(&roots),
        &HashSet::new(),
        &HashSet::new(),
    );
    let shared: Vec<_> = catalog
        .entries
        .iter()
        .filter(|entry| entry.name == "shared")
        .collect();
    assert_eq!(shared.len(), 2);
    assert!(shared[0].shadowed_by.is_none());
    assert!(shared[1].shadowed_by.is_some());
    assert_eq!(catalog.entries[0].scope, SkillScope::Project);
    assert_eq!(catalog.entries[0].source, SkillSource::Lx);
    assert!(
        catalog
            .entries
            .iter()
            .any(|entry| entry.name == "user-only")
    );
    assert!(
        catalog
            .entries
            .iter()
            .any(|entry| entry.name == "project-only")
    );
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn hidden_directories_are_skipped_and_disabled_entries_are_off() {
    let base = temp_dir("hidden");
    let user = base.join("user");
    let agents = base.join("agents");
    skill(&user, "visible");
    skill(&user, ".hidden");
    let disabled_path = std::fs::canonicalize(user.join("visible/SKILL.md")).expect("canonical");
    let catalog = discover(
        &user,
        &agents,
        None,
        &HashSet::from([disabled_path]),
        &HashSet::new(),
    );
    assert!(catalog.entries.iter().all(|entry| entry.name != ".hidden"));
    let visible = catalog
        .entries
        .iter()
        .find(|entry| entry.name == "visible")
        .expect("visible");
    assert!(!visible.enabled);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn depth_limit_is_six() {
    let base = temp_dir("depth");
    let user = base.join("user");
    let agents = base.join("agents");
    let mut dir = user.clone();
    for index in 0..7 {
        dir = dir.join(format!("d{index}"));
    }
    std::fs::create_dir_all(&dir).expect("deep dir");
    std::fs::write(dir.join("SKILL.md"), "---\ndescription: too deep\n---\n").expect("file");
    let catalog = discover(&user, &agents, None, &HashSet::new(), &HashSet::new());
    assert!(
        catalog.entries.is_empty(),
        "第 8 层目录里的 skill 不得被发现"
    );
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn install_system_skills_is_idempotent_and_discovered_as_readonly_system_skill() {
    let base = temp_dir("system");
    let user = base.join("user");
    let agents = base.join("agents");
    std::fs::create_dir_all(&user).expect("user");

    crate::skills::install_system_skills(&user).expect("install system skills");
    let guide = user.join(".system").join("lx-guide");
    assert!(guide.join("SKILL.md").is_file());
    assert!(guide.join("references/tools.md").is_file());
    assert!(guide.join("references/subagents.md").is_file());
    assert!(guide.join("references/commands-and-mentions.md").is_file());
    let grill_me = user.join(".system").join("lx-grill");
    assert!(grill_me.join("SKILL.md").is_file());
    assert!(
        crate::skills::builtin_skill_body("lx-grill")
            .is_some_and(|body| body.contains("# lx Grill"))
    );
    assert!(
        crate::skills::builtin_skill_body("lx-guide")
            .is_some_and(|body| body.contains("# lx Guide"))
    );
    let tools =
        std::fs::read_to_string(guide.join("references/tools.md")).expect("tools reference");
    assert!(tools.contains("edit"), "tools reference documents edit");
    assert!(
        tools.contains("*** Begin Patch"),
        "tools reference documents the patch envelope"
    );
    assert!(
        tools.contains("list_resources"),
        "tools reference documents MCP resource tools"
    );
    let marker = user.join(".system").join(".lx-system-skills.marker");
    let fingerprint = std::fs::read_to_string(&marker).expect("marker");
    assert!(!fingerprint.trim().is_empty());
    let sentinel = user.join(".system").join("idempotent-sentinel");
    std::fs::write(&sentinel, "keep").expect("sentinel");
    crate::skills::install_system_skills(&user).expect("idempotent reinstall");
    assert!(
        sentinel.is_file(),
        "a matching fingerprint must skip rewriting the system directory"
    );
    assert_eq!(
        std::fs::read_to_string(&marker).expect("marker"),
        fingerprint,
        "unchanged embedded content must keep the same fingerprint"
    );

    // 内容变化时只原子替换 lx-guide 文件，`.system` 下的其它条目必须保留。
    std::fs::write(&marker, "stale\n").expect("stale marker");
    std::fs::write(guide.join("references/tools.md"), "stale").expect("stale reference");
    crate::skills::install_system_skills(&user).expect("refresh system skills");
    assert!(
        sentinel.is_file(),
        "a content refresh must not delete other `.system` entries"
    );
    assert_eq!(
        std::fs::read_to_string(guide.join("references/tools.md")).expect("restored reference"),
        tools,
    );

    let catalog = discover(&user, &agents, None, &HashSet::new(), &HashSet::new());
    let entry = catalog
        .entries
        .iter()
        .find(|entry| entry.name == "lx-guide")
        .expect("lx-guide discovered");
    assert_eq!(entry.scope, SkillScope::User);
    assert_eq!(entry.source, SkillSource::System);
    assert!(
        entry.description.chars().count() <= crate::skills::MAX_CATALOG_DESCRIPTION_CHARS,
        "lx-guide description must fit the catalog budget ({} chars)",
        entry.description.chars().count()
    );
    assert!(entry.enabled);
    assert!(!entry.source.editable());
    assert!(
        entry
            .path
            .to_string_lossy()
            .contains("/.system/lx-guide/SKILL.md"),
        "{:?}",
        entry.path
    );
    assert!(entry.shadowed_by.is_none());

    let grill_entry = catalog
        .entries
        .iter()
        .find(|entry| entry.name == "lx-grill")
        .expect("lx-grill discovered");
    assert_eq!(grill_entry.scope, SkillScope::User);
    assert_eq!(grill_entry.source, SkillSource::System);
    assert!(
        grill_entry.description.chars().count() <= crate::skills::MAX_CATALOG_DESCRIPTION_CHARS,
        "lx-grill description must fit the catalog budget ({} chars)",
        grill_entry.description.chars().count()
    );
    assert!(grill_entry.enabled);
    assert!(!grill_entry.source.editable());
    assert!(
        grill_entry
            .path
            .to_string_lossy()
            .contains("/.system/lx-grill/SKILL.md"),
        "{:?}",
        grill_entry.path
    );
    assert!(grill_entry.shadowed_by.is_none());

    skill(&user, "lx-guide");
    let catalog = discover(&user, &agents, None, &HashSet::new(), &HashSet::new());
    let system_guide = catalog
        .entries
        .iter()
        .find(|entry| entry.source == SkillSource::System && entry.name == "lx-guide")
        .expect("system lx-guide still listed");
    assert!(
        system_guide.shadowed_by.is_some(),
        "a user skill with the same name shadows the system skill"
    );
    let system_grill = catalog
        .entries
        .iter()
        .find(|entry| entry.source == SkillSource::System && entry.name == "lx-grill")
        .expect("system lx-grill still listed");
    assert!(
        system_grill.shadowed_by.is_none(),
        "unshadowed system skill stays active"
    );
    let _ = std::fs::remove_dir_all(base);
}

#[cfg(unix)]
#[test]
fn symlink_cycles_are_not_followed_forever() {
    let base = temp_dir("cycle");
    let user = base.join("user");
    let agents = base.join("agents");
    skill(&user, "real");
    std::os::unix::fs::symlink(&user, user.join("real").join("loop")).expect("symlink");
    let catalog = discover(&user, &agents, None, &HashSet::new(), &HashSet::new());
    assert_eq!(
        catalog
            .entries
            .iter()
            .filter(|entry| entry.name == "real")
            .count(),
        1
    );
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn catalog_signature_tracks_added_and_edited_skills() {
    let base = temp_dir("signature");
    let user = base.join("user");
    let agents = base.join("agents");
    std::fs::create_dir_all(&user).expect("user");
    let first = catalog_signature(&user, &agents, None);
    skill(&user, "demo");
    let second = catalog_signature(&user, &agents, None);
    assert_ne!(first, second, "new SKILL.md changes the signature");
    let path = user.join("demo").join("SKILL.md");
    let mut text = std::fs::read_to_string(&path).expect("read");
    text.push_str("\nmore text\n");
    std::fs::write(&path, text).expect("write");
    let third = catalog_signature(&user, &agents, None);
    assert_ne!(second, third, "edited SKILL.md changes the signature");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn lowercase_skill_md_is_discovered() {
    let base = temp_dir("lowercase");
    let user = base.join("user");
    let agents = base.join("agents");
    let dir = user.join("grill-me");
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(
        dir.join("skill.md"),
        "---\nname: grill-me\ndescription: Stress-test a plan.\n---\n\n# Grill\n",
    )
    .expect("skill");
    let catalog = discover(&user, &agents, None, &HashSet::new(), &HashSet::new());
    let entry = catalog
        .entries
        .iter()
        .find(|entry| entry.name == "grill-me")
        .expect("lowercase skill discovered");
    assert!(
        entry.path.ends_with("grill-me/skill.md"),
        "{:?}",
        entry.path
    );
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn agents_skills_are_disabled_until_explicitly_enabled() {
    let base = temp_dir("agents-default");
    let user = base.join("user");
    let agents = base.join("agents");
    skill(&agents, "agent-only");
    let path = std::fs::canonicalize(agents.join("agent-only/SKILL.md")).expect("canonical");
    let catalog = discover(&user, &agents, None, &HashSet::new(), &HashSet::new());
    let entry = catalog
        .entries
        .iter()
        .find(|entry| entry.name == "agent-only")
        .expect("agent skill discovered");
    assert!(!entry.enabled, ".agents skill must default to disabled");
    let catalog = discover(
        &user,
        &agents,
        None,
        &HashSet::new(),
        &HashSet::from([path]),
    );
    let entry = catalog
        .entries
        .iter()
        .find(|entry| entry.name == "agent-only")
        .expect("agent skill discovered");
    assert!(entry.enabled, "explicit enable must load the skill");
    let _ = std::fs::remove_dir_all(base);
}

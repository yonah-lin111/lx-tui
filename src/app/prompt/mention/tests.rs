//! 文件提及与 refDir Tab 领域模型单元测试。

use std::path::PathBuf;

use super::*;
use crate::app::referenced::ReferencedFolder;

fn dummy_folders() -> Vec<ReferencedFolder> {
    vec![
        ReferencedFolder {
            id: 1,
            path: PathBuf::from("/Users/yonah/projects/herdr-master"),
        },
        ReferencedFolder {
            id: 2,
            path: PathBuf::from("/Users/yonah/projects/lx-agent"),
        },
    ]
}

#[test]
fn mention_tab_switching_cycles_across_all_four_tabs() {
    let mut state = MentionState::default();
    state.sync_referenced_folders(&dummy_folders());
    state.refresh("@", 1);
    assert!(state.view_open());
    assert_eq!(state.tab(), MentionTab::Files);

    // Right cycles Files -> RefDir -> Skills -> Mcp -> Files
    assert!(state.switch_tab(1));
    assert_eq!(state.tab(), MentionTab::RefDir);
    assert!(state.switch_tab(1));
    assert_eq!(state.tab(), MentionTab::Skills);
    assert!(state.switch_tab(1));
    assert_eq!(state.tab(), MentionTab::Mcp);
    assert!(state.switch_tab(1));
    assert_eq!(state.tab(), MentionTab::Files);

    // Left wraps to Mcp -> Skills -> RefDir
    assert!(state.switch_tab(-1));
    assert_eq!(state.tab(), MentionTab::Mcp);
    assert!(state.switch_tab(-1));
    assert_eq!(state.tab(), MentionTab::Skills);
    assert!(state.switch_tab(-1));
    assert_eq!(state.tab(), MentionTab::RefDir);

    // Direct set
    assert!(state.set_tab(MentionTab::Files));
    assert_eq!(state.tab(), MentionTab::Files);
    assert!(!state.set_tab(MentionTab::Files), "相同 tab 不重复切换");
}

#[test]
fn skills_and_mcp_tabs_filter_and_insert_references() {
    let mut state = MentionState::default();
    state.set_skills(vec![crate::skills::SkillEntry {
        name: "release-checklist".into(),
        description: "Release steps".into(),
        path: PathBuf::from("/skills/release-checklist/SKILL.md"),
        scope: crate::skills::SkillScope::User,
        source: crate::skills::SkillSource::Lx,
        enabled: true,
        shadowed_by: None,
    }]);
    state.set_mcp_servers(vec![McpMentionEntry::new(
        "codegraph",
        "stdio · codegraph serve --mcp",
    )]);

    let text = "use @rel";
    state.refresh(text, text.len());
    assert!(state.set_tab(MentionTab::Skills));
    assert_eq!(state.filtered_skills().len(), 1);
    let (range, insertion) = state.confirm(text.len()).expect("skill confirm");
    assert_eq!(&text[range], "@rel");
    assert_eq!(
        insertion,
        "@[refer-skill](/skills/release-checklist/SKILL.md) "
    );

    let text = "query @code";
    state.refresh(text, text.len());
    assert!(state.set_tab(MentionTab::Mcp));
    assert_eq!(state.filtered_mcp_servers().len(), 1);
    let (range, insertion) = state.confirm(text.len()).expect("mcp confirm");
    assert_eq!(&text[range], "@code");
    assert_eq!(insertion, "@[refer-mcp](codegraph) ");
}

#[test]
fn ref_dir_filters_referenced_folders_by_query() {
    let mut state = MentionState::default();
    state.sync_referenced_folders(&dummy_folders());

    // Empty query shows all
    state.refresh("@", 1);
    assert_eq!(state.filtered_ref_folders().len(), 2);

    // Filter by folder name
    state.refresh("@herdr", 6);
    let filtered = state.filtered_ref_folders();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, 1);

    // Filter by path segment (case-insensitive)
    state.refresh("@AGENT", 6);
    let filtered = state.filtered_ref_folders();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, 2);

    // No matches
    state.refresh("@unknown", 8);
    assert_eq!(state.filtered_ref_folders().len(), 0);
}

#[test]
fn ref_dir_confirm_inserts_refer_folder_and_resets_session() {
    let mut state = MentionState::default();
    state.sync_referenced_folders(&dummy_folders());

    let text = "see @agent for details";
    let cursor = 10; // after "@agent"
    state.refresh(text, cursor);
    assert!(state.switch_tab(1));
    assert_eq!(state.tab(), MentionTab::RefDir);

    let (range, insertion) = state.confirm(text.len()).expect("confirmed");
    assert_eq!(&text[range], "@agent");
    assert_eq!(
        insertion,
        "@[refer-folder](/Users/yonah/projects/lx-agent) "
    );

    // Session resets to Files
    assert_eq!(state.tab(), MentionTab::Files);
    assert!(!state.view_open());
}

#[test]
fn ref_dir_empty_state_prevents_confirm() {
    let mut state = MentionState::default();
    state.refresh("@nothing", 8);
    assert!(state.switch_tab(1));
    assert_eq!(state.filtered_ref_folders().len(), 0);

    // Confirm on empty list returns None
    assert_eq!(state.confirm(8), None);

    // enter_folder on refDir is always rejected
    assert_eq!(state.enter_folder(8), None);
}

#[test]
fn ref_dir_navigation_moves_and_clamps() {
    let mut state = MentionState::default();
    state.sync_referenced_folders(&dummy_folders());
    state.refresh("@", 1);
    assert!(state.switch_tab(1));

    assert_eq!(state.ref_active(), 0);
    assert!(state.move_active(1));
    assert_eq!(state.ref_active(), 1);

    // Wrap around
    assert!(state.move_active(1));
    assert_eq!(state.ref_active(), 0);

    // Wrap backwards
    assert!(state.move_active(-1));
    assert_eq!(state.ref_active(), 1);

    // Direct set
    assert!(state.set_active(0));
    assert_eq!(state.ref_active(), 0);
    assert!(!state.set_active(0), "相同索引不设值");
    assert!(!state.set_active(5), "越界不设值");
}

#[test]
fn files_empty_matches_keeps_view_open_allowing_tab_switch() {
    let mut state = MentionState::default();
    state.sync_referenced_folders(&dummy_folders());
    state.apply_entries(
        0,
        vec![MentionEntry {
            path: "src/main.rs".into(),
            is_directory: false,
        }],
        "@",
        1,
    );

    // Filter with "agent" -> 0 matches in Files
    state.refresh("@agent", 6);
    assert!(state.panel().is_none(), "Files 内无匹配条目");
    assert!(state.view_open(), "有缓存且会话激活时保持可视，允许切 Tab");

    // Can still switch to refDir and find the matching referenced folder
    assert!(state.switch_tab(1));
    assert_eq!(state.tab(), MentionTab::RefDir);
    assert_eq!(state.filtered_ref_folders().len(), 1);
    assert_eq!(state.filtered_ref_folders()[0].id, 2);
}

#[test]
fn inactive_mention_does_not_switch_tab() {
    let mut state = MentionState::default();
    state.refresh("plain text", 10);
    assert!(!state.view_open());
    assert!(!state.switch_tab(1), "非提及状态拒绝切 Tab");
    assert!(!state.set_tab(MentionTab::RefDir), "非提及状态拒绝设 Tab");
}

#[test]
fn ref_dir_viewport_clamps_on_query_narrowing() {
    let mut state = MentionState::default();
    state.sync_referenced_folders(&dummy_folders());
    state.refresh("@", 1);
    assert!(state.switch_tab(1));

    // Scroll viewport to 1
    assert!(state.scroll_viewport(1, 0));
    assert_eq!(state.ref_viewport(), Some(1));

    // Narrow query so count becomes 1 -> viewport resets safely
    state.refresh("@herdr", 6);
    assert_eq!(state.filtered_ref_folders().len(), 1);
    assert_eq!(state.ref_viewport(), None, "条目缩减时视口安全复位");
}

fn file(path: &str) -> MentionEntry {
    MentionEntry {
        path: path.into(),
        is_directory: false,
    }
}

#[test]
fn default_and_suppress_mark_cache_dirty_and_reset_session() {
    let mut state = MentionState::default();
    assert!(state.cache_dirty, "默认构造应标记缓存过期");

    state.set_root(Some(PathBuf::from("/ws")), "@", 1);
    state.refresh("@", 1);
    let (generation, root) = state.take_scan_request("@", 1).expect("first scan");
    assert_eq!(root, PathBuf::from("/ws"));
    assert!(state.apply_entries(generation, vec![file("a.rs")], "@", 1));
    assert!(!state.cache_dirty);

    state.suppress();
    assert!(state.cache_dirty, "suppress 必须重置会话并标脏缓存");
    assert!(!state.view_open());
    assert!(state.trigger().is_none());

    // 压制态下调用 refresh 也保持会话清空与脏标记。
    state.refresh("@", 1);
    assert!(state.cache_dirty);
    assert!(state.panel().is_none());
    assert!(state.trigger().is_none());
}

#[test]
fn next_rescan_deadline_and_ttl_swr() {
    let mut state = MentionState::default();
    state.set_root(Some(PathBuf::from("/ws")), "@", 1);
    state.refresh("@", 1);
    assert!(
        state.next_rescan_deadline().is_none(),
        "无缓存时无 TTL 唤醒"
    );

    let (generation, _) = state.take_scan_request("@", 1).expect("scan");
    assert!(state.next_rescan_deadline().is_none(), "在途期间不唤醒");

    assert!(state.apply_entries(generation, vec![file("a.rs"), file("b.rs")], "@", 1));
    let deadline = state
        .next_rescan_deadline()
        .expect("缓存就绪且面板打开时应返回 TTL 唤醒时刻");
    let cached_at = state.cached_at.expect("cached_at");
    assert_eq!(deadline, cached_at + markdown::MENTION_CACHE_TTL);

    // 显式标脏后，立即可发起后台重扫，期间旧缓存继续可用。
    state.mark_cache_dirty();
    assert!(state.next_rescan_deadline().is_none());
    let (gen2, _) = state.take_scan_request("@", 1).expect("dirty rescan");
    assert!(!state.is_loading(), "SWR 重扫期间保留旧缓存，不闪 Loading");
    assert!(state.apply_entries(gen2, vec![file("a.rs"), file("b.rs")], "@", 1));

    // 模拟超过 5s TTL 后自动重扫。
    if let Some(past) =
        Instant::now().checked_sub(markdown::MENTION_CACHE_TTL + Duration::from_secs(1))
    {
        state.cached_at = Some(past);
        assert!(
            state.take_scan_request("@", 1).is_some(),
            "TTL 过期触发重扫"
        );
        assert!(state.apply_entries(gen2, vec![file("a.rs")], "@", 1));
    }

    assert!(state.escape());
    assert!(state.next_rescan_deadline().is_none());
}

#[test]
fn swr_apply_entries_preserves_anchor_and_viewport() {
    let mut state = MentionState::default();
    state.set_root(Some(PathBuf::from("/ws")), "@", 1);
    state.refresh("@", 1);
    let (generation, _) = state.take_scan_request("@", 1).expect("scan");
    let initial = vec![file("a.rs"), file("b.rs"), file("c.rs"), file("d.rs")];
    assert!(state.apply_entries(generation, initial, "@", 1));

    assert!(state.move_active(1));
    assert!(state.scroll_viewport(2, 0));
    assert!(state.set_active(2));
    let before = state.panel().expect("panel");
    assert_eq!(before.active(), 2);
    assert_eq!(before.anchor(), 1);
    assert_eq!(before.viewport(), Some(2));
    assert_eq!(before.items()[2].path, "c.rs");

    state.mark_cache_dirty();
    let (gen2, _) = state.take_scan_request("@", 1).expect("rescan");
    let updated = vec![
        file("00_new.rs"),
        file("a.rs"),
        file("b.rs"),
        file("c.rs"),
        file("d.rs"),
    ];
    assert!(state.apply_entries(gen2, updated, "@", 1));
    let after = state.panel().expect("panel after SWR");
    assert_eq!(after.items()[after.active()].path, "c.rs");
    assert_eq!(after.active(), 3);
    assert_eq!(after.anchor(), 2, "锚点按偏移保持");
    assert_eq!(after.viewport(), Some(2), "显式滚轮视口保持");

    // 选中项消失后安全钳制。
    state.mark_cache_dirty();
    let (gen3, _) = state.take_scan_request("@", 1).expect("rescan 3");
    assert!(state.apply_entries(gen3, vec![file("00_new.rs"), file("a.rs")], "@", 1));
    let shrunk = state.panel().expect("panel shrunk");
    assert!(shrunk.active() <= 1);
    assert!(shrunk.anchor() <= 1);
    assert_eq!(shrunk.viewport(), Some(1));
}

#[test]
fn confirm_fallback_encodes_parens_when_format_reference_returns_none() {
    let mut state = MentionState::default();
    state.sync_referenced_folders(&[ReferencedFolder {
        id: 1,
        path: PathBuf::from("/tmp/dir(1)\nnext"),
    }]);
    state.set_skills(vec![crate::skills::SkillEntry {
        name: "sk".into(),
        description: "desc".into(),
        path: PathBuf::from("/skills/a(b)\n/SKILL.md"),
        scope: crate::skills::SkillScope::User,
        source: crate::skills::SkillSource::Lx,
        enabled: true,
        shadowed_by: None,
    }]);
    state.set_mcp_servers(vec![McpMentionEntry::new("srv(1)\nnext", "detail")]);

    state.refresh("@", 1);
    assert!(state.set_tab(MentionTab::RefDir));
    let (_, folder_insert) = state.confirm(1).expect("refDir fallback confirm");
    assert_eq!(folder_insert, "@[refer-folder](/tmp/dir\\(1\\)\nnext) ");

    state.refresh("@", 1);
    assert!(state.set_tab(MentionTab::Skills));
    let (_, skill_insert) = state.confirm(1).expect("skills fallback confirm");
    assert_eq!(skill_insert, "@[refer-skill](/skills/a\\(b\\)\n/SKILL.md) ");

    state.refresh("@", 1);
    assert!(state.set_tab(MentionTab::Mcp));
    let (_, mcp_insert) = state.confirm(1).expect("mcp fallback confirm");
    assert_eq!(mcp_insert, "@[refer-mcp](srv\\(1\\)\nnext) ");
}

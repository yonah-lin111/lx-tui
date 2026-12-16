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
fn mention_tab_switching_cycles_across_prompt_and_docs_tabs() {
    let mut state = MentionState::default();
    state.sync_referenced_folders(&dummy_folders());
    state.refresh("@", 1);
    assert!(state.view_open());
    assert_eq!(state.tab(), MentionTab::Files);

    // Prompt cycles Files -> RefDir -> Skills -> Mcp -> Remote -> Files
    assert!(state.switch_tab(1));
    assert_eq!(state.tab(), MentionTab::RefDir);
    assert!(state.switch_tab(1));
    assert_eq!(state.tab(), MentionTab::Skills);
    assert!(state.switch_tab(1));
    assert_eq!(state.tab(), MentionTab::Mcp);
    assert!(state.switch_tab(1));
    assert_eq!(state.tab(), MentionTab::Remote);
    assert!(state.switch_tab(1));
    assert_eq!(state.tab(), MentionTab::Files);

    // Left wraps to Remote -> Mcp -> Skills -> RefDir
    assert!(state.switch_tab(-1));
    assert_eq!(state.tab(), MentionTab::Remote);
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

    // Docs instance excludes Remote
    let mut docs = MentionState::with_block_binding(false);
    docs.refresh("@", 1);
    assert_eq!(docs.tabs(), &MentionTab::DOCS_ALL);
    assert!(!docs.set_tab(MentionTab::Remote));
    assert!(docs.switch_tab(-1));
    assert_eq!(docs.tab(), MentionTab::Mcp);
}

#[test]
fn remote_tab_filters_and_inserts_refer_remote_marker() {
    let mut state = MentionState::default();
    state.set_remote_hosts(vec![
        RemoteMentionEntry {
            host_id: "remote-1".into(),
            name: "prod-box".into(),
            detail: "linux · root@10.0.0.1 · password · prod-box".into(),
        },
        RemoteMentionEntry {
            host_id: "remote-2".into(),
            name: "dev@10.0.0.2".into(),
            detail: "linux · dev@10.0.0.2 · publickey".into(),
        },
    ]);
    state.refresh("@prod", 5);
    assert!(state.set_tab(MentionTab::Remote));
    assert_eq!(state.filtered_remote_hosts().len(), 1);
    let (range, inserted) = state.confirm(5).expect("confirm remote");
    assert_eq!(range, 0..5);
    assert_eq!(inserted, "@[refer-remote](remote-1) ");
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
fn builtin_system_skill_inserts_logical_name_without_local_path() {
    let mut state = MentionState::default();
    state.set_skills(vec![crate::skills::SkillEntry {
        name: "lx-grill".into(),
        description: "Built-in grill".into(),
        path: PathBuf::from("/Users/dev/.lx-t-dev/skills/.system/lx-grill/SKILL.md"),
        scope: crate::skills::SkillScope::User,
        source: crate::skills::SkillSource::System,
        enabled: true,
        shadowed_by: None,
    }]);
    let text = "use @lx-g";
    state.refresh(text, text.len());
    assert!(state.set_tab(MentionTab::Skills));
    let (range, insertion) = state.confirm(text.len()).expect("skill confirm");
    assert_eq!(&text[range], "@lx-g");
    assert_eq!(insertion, "@[refer-skill](lx-grill) ");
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
    let MentionScanRequest::Local { generation, root } =
        state.take_scan_request("@", 1).expect("first scan")
    else {
        panic!("expected local scan");
    };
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

    let generation = state.take_scan_request("@", 1).expect("scan").generation();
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
    let gen2 = state
        .take_scan_request("@", 1)
        .expect("dirty rescan")
        .generation();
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
    let generation = state.take_scan_request("@", 1).expect("scan").generation();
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
    let gen2 = state
        .take_scan_request("@", 1)
        .expect("rescan")
        .generation();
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
    let gen3 = state
        .take_scan_request("@", 1)
        .expect("rescan 3")
        .generation();
    assert!(state.apply_entries(gen3, vec![file("00_new.rs"), file("a.rs")], "@", 1));
    let shrunk = state.panel().expect("panel shrunk");
    assert!(shrunk.active() <= 1);
    assert!(shrunk.anchor() <= 1);
    assert_eq!(shrunk.viewport(), Some(1));
}

fn dir(path: &str) -> MentionEntry {
    MentionEntry {
        path: path.into(),
        is_directory: true,
    }
}

fn remote_ctx(
    host_id: &str,
    os: Option<crate::config::remote::RemoteOs>,
    status: RemoteMentionStatus,
    cwd: Option<&str>,
) -> RemoteMentionContext {
    RemoteMentionContext {
        host_id: host_id.into(),
        os,
        status,
        cwd: cwd.map(str::to_string),
    }
}

#[test]
fn remote_mention_relative_drilldown_and_abs_cross_drive_caching() {
    use crate::config::remote::RemoteOs;

    let mut state = MentionState::default();
    state.set_remote_context(
        Some(remote_ctx(
            "win-box",
            Some(RemoteOs::Windows),
            RemoteMentionStatus::Connected,
            Some("D:/project"),
        )),
        "@",
        1,
    );
    state.refresh("@", 1);

    let MentionScanRequest::Remote {
        generation,
        host_id,
        os,
        base_dir,
        mount_prefix,
        max_depth,
    } = state
        .take_scan_request("@", 1)
        .expect("remote relative scan")
    else {
        panic!("expected remote scan");
    };
    assert_eq!(host_id, "win-box");
    assert_eq!(os, Some(RemoteOs::Windows));
    assert_eq!(base_dir.as_deref(), Some("D:/project"));
    assert_eq!(mount_prefix, "");
    assert_eq!(max_depth, 3);
    assert!(state.is_loading());

    // 模拟深度边界：仅返回到 depth=3（a/b/c 目录本身在缓存里，但其子项未拉取）。
    assert!(state.apply_remote_entries(
        generation,
        "",
        Some("D:/project".into()),
        false,
        Ok(vec![dir("a"), dir("a/b"), dir("a/b/c"), file("README.md"),]),
        "@",
        1,
    ));
    assert!(!state.is_loading());

    // 在 `a/b/c` 边界目录上按 Ctrl+Enter 允许进入并触发按需补扫！
    state.refresh("@a/b/c", 6);
    assert_eq!(state.enter_folder(6), Some((0..6, "@a/b/c/".to_string())));
    state.refresh("@a/b/c/", 7);
    let MentionScanRequest::Remote {
        generation: gen_sub,
        base_dir: sub_base,
        mount_prefix: sub_mount,
        max_depth: sub_depth,
        ..
    } = state
        .take_scan_request("@a/b/c/", 7)
        .expect("drilldown rescan")
    else {
        panic!("expected drilldown remote scan");
    };
    assert_eq!(sub_base.as_deref(), Some("D:/project/a/b/c"));
    assert_eq!(sub_mount, "a/b/c/");
    assert_eq!(sub_depth, 2);
    assert!(state.is_loading(), "钻入尚未拉取子项的目录显示 Loading");

    assert!(state.apply_remote_entries(
        gen_sub,
        "a/b/c/",
        Some("D:/project/a/b/c".into()),
        false,
        Ok(vec![file("a/b/c/deep.rs")]),
        "@a/b/c/",
        7,
    ));
    let panel = state.panel().expect("panel open after drilldown");
    assert_eq!(panel.items().len(), 1);
    assert_eq!(panel.items()[0].path, "a/b/c/deep.rs");

    // 显式跨盘 `@C:/` 使用独立的 abs_cache，不污染默认 `D:/project` 相对缓存。
    state.refresh("@C:/", 4);
    let MentionScanRequest::Remote {
        generation: gen_abs,
        base_dir: abs_base,
        mount_prefix: abs_mount,
        max_depth: abs_depth,
        ..
    } = state.take_scan_request("@C:/", 4).expect("abs scan")
    else {
        panic!("expected abs scan");
    };
    assert_eq!(abs_base.as_deref(), Some("C:/"));
    assert_eq!(abs_mount, "C:/");
    assert_eq!(abs_depth, 1, "盘符根目录深度为 1");

    assert!(state.apply_remote_entries(
        gen_abs,
        "C:/",
        Some("C:/".into()),
        false,
        Ok(vec![dir("C:/Users"), file("C:/notes.txt")]),
        "@C:/",
        4,
    ));
    assert_eq!(state.confirm(4), Some((0..4, "@C:/Users/ ".to_string())));
}

#[test]
fn remote_mention_disconnected_never_scans_and_cwd_change_invalidates_relative_cache() {
    use crate::config::remote::RemoteOs;

    let mut state = MentionState::default();
    state.set_remote_context(
        Some(remote_ctx(
            "win-box",
            Some(RemoteOs::Windows),
            RemoteMentionStatus::Disconnected,
            None,
        )),
        "@",
        1,
    );
    state.refresh("@", 1);
    assert!(state.view_open());
    assert!(!state.is_loading());
    assert!(
        state.take_scan_request("@", 1).is_none(),
        "断连态绝不发起远端扫描"
    );

    // 重连成功并切换到 D:/project。
    state.set_remote_context(
        Some(remote_ctx(
            "win-box",
            Some(RemoteOs::Windows),
            RemoteMentionStatus::Connected,
            Some("C:/Users/Lenovo"),
        )),
        "@",
        1,
    );
    let req1 = state
        .take_scan_request("@", 1)
        .expect("scan after reconnect");
    let gen1 = req1.generation();
    assert!(state.apply_remote_entries(
        gen1,
        "",
        Some("C:/Users/Lenovo".into()),
        false,
        Ok(vec![file("old.txt")]),
        "@",
        1,
    ));
    assert_eq!(state.panel().expect("panel").items()[0].path, "old.txt");

    // 终端 cd 到 D:/project：作废相对缓存与旧代号，需要重扫。
    state.set_remote_context(
        Some(remote_ctx(
            "win-box",
            Some(RemoteOs::Windows),
            RemoteMentionStatus::Connected,
            Some("D:/project"),
        )),
        "@",
        1,
    );
    assert!(state.panel().is_none(), "cwd 变更作废旧相对缓存");
    let req2 = state.take_scan_request("@", 1).expect("rescan new cwd");
    assert_ne!(req2.generation(), gen1);
    // 迟到的旧代号结果被丢弃。
    assert!(!state.apply_remote_entries(
        gen1,
        "",
        Some("C:/Users/Lenovo".into()),
        false,
        Ok(vec![file("stale.txt")]),
        "@",
        1,
    ));

    // 扫描错误记录后不再死循环重扫；直到开启新会话或切换目录。
    assert!(state.apply_remote_entries(
        req2.generation(),
        "",
        None,
        false,
        Err("remote scan failed".into()),
        "@",
        1,
    ));
    assert_eq!(state.remote_error(), Some("remote scan failed"));
    assert!(state.take_scan_request("@", 1).is_none());
}

#[test]
fn remote_mention_unknown_base_cwd_scans_root_first_and_truncated_allows_drilldown() {
    use crate::config::remote::RemoteOs;

    let mut state = MentionState::default();
    state.set_remote_context(
        Some(remote_ctx(
            "linux-box",
            Some(RemoteOs::Linux),
            RemoteMentionStatus::Connected,
            None,
        )),
        "@src/ui/",
        8,
    );
    state.refresh("@src/ui/", 8);
    // P1-1: base_cwd 未知时绝不以 base_dir=None + mount_prefix="src/ui/" 误挂 $HOME，
    // 而是先发根扫描（mount_prefix=""）解析真实家目录。
    let MentionScanRequest::Remote {
        generation: gen_root,
        base_dir,
        mount_prefix,
        ..
    } = state
        .take_scan_request("@src/ui/", 8)
        .expect("root scan first")
    else {
        panic!("expected remote root scan");
    };
    assert_eq!(base_dir, None);
    assert_eq!(mount_prefix, "");

    // P2-5: 根扫描被截断（truncated=true）后，子目录仍可按需补扫。
    assert!(state.apply_remote_entries(
        gen_root,
        "",
        Some("/home/dev".into()),
        true,
        Ok(vec![dir("src"), dir("src/ui")]),
        "@src/ui/",
        8,
    ));
    let MentionScanRequest::Remote {
        base_dir: sub_base,
        mount_prefix: sub_mount,
        ..
    } = state
        .take_scan_request("@src/ui/", 8)
        .expect("truncated root must allow sub-scope rescan")
    else {
        panic!("expected remote sub scan");
    };
    assert_eq!(sub_base.as_deref(), Some("/home/dev/src/ui"));
    assert_eq!(sub_mount, "src/ui/");

    // P3-4: 扫描在途时用户切换作用域，递增代号立即产出替换请求；
    // P3-2: `@D:` 未完成盘符中间态不发扫描。
    state.refresh("@D:", 3);
    assert!(state.take_scan_request("@D:", 3).is_none());
    state.refresh("@D:/", 4);
    let req_abs = state
        .take_scan_request("@D:/", 4)
        .expect("replace inflight on scope switch");
    assert_ne!(req_abs.generation(), gen_root);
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

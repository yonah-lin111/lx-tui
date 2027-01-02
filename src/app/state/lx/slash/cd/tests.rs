use std::path::{Path, PathBuf};

use super::*;
use crate::app::state::{CwdSwitchNoticeView, LxCwdSwitch, SlashPanel};
use crate::db::chat::CwdSwitchSource;

fn notice(
    id: &str,
    seq: i64,
    from: &str,
    to: &str,
    source: CwdSwitchSource,
) -> CwdSwitchNoticeView {
    CwdSwitchNoticeView {
        id: id.into(),
        sequence: seq,
        from_cwd: from.into(),
        to_cwd: to.into(),
        source,
        injected_prompt: String::new(),
        created_at_ms: 1_000 + seq,
    }
}

#[test]
fn cd_panel_pins_project_first_dedups_and_marks_current() {
    let startup = Path::new("/work/project-main");
    let repo_a = PathBuf::from("/work/repo-alpha");
    let repo_b = PathBuf::from("/work/repo-beta");
    let history = vec![
        repo_b.clone(),
        startup.to_path_buf(),
        repo_a.clone(),
        repo_b.clone(),
    ];

    let panel = CdPanel::new(Some(startup), Some(&repo_b), &history);
    assert_eq!(panel.all_entries.len(), 3);
    assert_eq!(panel.all_entries[0].path, startup);
    assert!(panel.all_entries[0].is_start);
    assert!(!panel.all_entries[0].is_current);

    assert_eq!(panel.all_entries[1].path, repo_b);
    assert!(!panel.all_entries[1].is_start);
    assert!(panel.all_entries[1].is_current);

    assert_eq!(panel.all_entries[2].path, repo_a);
    assert!(!panel.all_entries[2].is_start);
    assert!(!panel.all_entries[2].is_current);

    assert_eq!(panel.current_index(), Some(1));
    assert_eq!(
        panel.window.active, 0,
        "初始高亮落原项目，兼容空参回项目习惯"
    );
    assert_eq!(
        panel.active_entry().map(|e| e.path.as_path()),
        Some(startup)
    );
    assert!(panel.has_matches());
    assert_eq!(panel.filtered, vec![0, 1, 2]);
}

#[test]
fn cd_panel_marks_project_as_current_when_at_startup() {
    let startup = Path::new("/work/project-main");
    let panel = CdPanel::new(Some(startup), None, &[PathBuf::from("/work/repo-a")]);
    assert!(panel.all_entries[0].is_start);
    assert!(panel.all_entries[0].is_current);
    assert_eq!(panel.current_index(), Some(0));
}

#[test]
fn cd_panel_fuzzy_filter_keeps_project_pinned_when_matched_and_handles_no_match() {
    let startup = Path::new("/work/app-core");
    let history = vec![
        PathBuf::from("/work/app-core-api"),
        PathBuf::from("/work/other-service"),
    ];
    let mut panel = CdPanel::new(Some(startup), Some(&history[0]), &history);

    // 匹配两个带 `core` 的目录：原项目仍排第 0 位。
    panel.set_query("core");
    assert!(panel.has_matches());
    assert_eq!(panel.filtered.len(), 2);
    assert_eq!(panel.all_entries[panel.filtered[0]].path, startup);
    assert!(panel.all_entries[panel.filtered[0]].is_start);
    assert_eq!(panel.current_index(), Some(1));

    // 只匹配历史目录：原项目被过滤掉，高亮重置到 0。
    panel.set_query("service");
    assert_eq!(panel.filtered.len(), 1);
    assert_eq!(
        panel.active_entry().map(|e| e.path.as_path()),
        Some(Path::new("/work/other-service"))
    );
    assert_eq!(panel.current_index(), None);

    // 无匹配：进入占位态。
    panel.set_query("/brand/new/unseen");
    assert!(!panel.has_matches());
    assert!(panel.filtered.is_empty());
    assert_eq!(panel.active_entry(), None);
    assert_eq!(panel.current_index(), None);

    // 清空过滤词恢复完整列表。
    panel.set_query("");
    assert_eq!(panel.filtered, vec![0, 1, 2]);
    assert_eq!(panel.window.active, 0);
}

#[test]
fn slash_panel_cd_navigation_skips_placeholder_and_cycles_matches() {
    let mut panel = SlashPanel::Cd(Box::new(CdPanel::new(
        Some(Path::new("/work/project")),
        None,
        &[PathBuf::from("/work/repo-a")],
    )));
    assert_eq!(panel.item_count(), 2);
    assert_eq!(panel.current_index(), Some(0));
    assert!(panel.move_active(1));
    assert_eq!(panel.window().active, 1);
    assert!(panel.move_active(1));
    assert_eq!(panel.window().active, 0);

    // 过滤到无匹配时，SlashPanel::item_count 返回 0，导航与点击均忽略占位行。
    if let SlashPanel::Cd(cd) = &mut panel {
        cd.set_query("zzz-no-match");
    }
    assert_eq!(panel.item_count(), 0);
    assert!(!panel.move_active(1));
    assert!(!panel.set_active(0));
    assert_eq!(panel.current_index(), None);
}

#[test]
fn cwd_switch_visited_history_combines_sources_dedups_and_resets() {
    let mut cwd_switch = LxCwdSwitch::default();
    cwd_switch.record_visited_cwd(PathBuf::from("/draft-1"));
    cwd_switch.record_visited_cwd(PathBuf::from("/draft-2"));
    // 再次访问 `/draft-1` 应去重并移至最新。
    cwd_switch.record_visited_cwd(PathBuf::from("/draft-1"));
    assert_eq!(
        cwd_switch.draft_history,
        vec![PathBuf::from("/draft-2"), PathBuf::from("/draft-1")]
    );

    cwd_switch.active_cwd = Some(PathBuf::from("/tool-dir"));
    cwd_switch.mention_cwd = Some(PathBuf::from("/user-dir"));
    cwd_switch.switches = vec![
        notice("s1", 1, "/startup", "/user-dir", CwdSwitchSource::User),
        notice("s2", 2, "/user-dir", "/tool-dir", CwdSwitchSource::Tool),
    ];

    let visited = cwd_switch.visited_history_newest_first();
    assert_eq!(
        visited,
        vec![
            PathBuf::from("/tool-dir"),
            PathBuf::from("/user-dir"),
            PathBuf::from("/startup"),
            PathBuf::from("/draft-1"),
            PathBuf::from("/draft-2"),
        ]
    );

    cwd_switch.reset();
    assert!(cwd_switch.draft_history.is_empty());
    assert!(cwd_switch.visited_history_newest_first().is_empty());
}

#[test]
fn visited_history_newest_first_preserves_order_after_user_cd_and_multiple_tool_switches() {
    // 1. 已落时间线场景：User `/cd` 后 Agent 连续调用 2 次 `change_directory`，`mention_cwd` 仍停在 `/user-dir`。
    let persisted = LxCwdSwitch {
        active_cwd: Some(PathBuf::from("/tool-2")),
        mention_cwd: Some(PathBuf::from("/user-dir")),
        switches: vec![
            notice("s1", 1, "/startup", "/user-dir", CwdSwitchSource::User),
            notice("s2", 2, "/user-dir", "/tool-1", CwdSwitchSource::Tool),
            notice("s3", 3, "/tool-1", "/tool-2", CwdSwitchSource::Tool),
        ],
        ..Default::default()
    };
    assert_eq!(
        persisted.visited_history_newest_first(),
        vec![
            PathBuf::from("/tool-2"),
            PathBuf::from("/tool-1"),
            PathBuf::from("/user-dir"),
            PathBuf::from("/startup"),
        ]
    );

    // 2. 草稿态（时间线为空，仅 `draft_history`）：顺序同样为 `[tool2, tool1, user_dir, startup]`。
    let mut draft = LxCwdSwitch {
        active_cwd: Some(PathBuf::from("/tool-2")),
        mention_cwd: Some(PathBuf::from("/user-dir")),
        ..Default::default()
    };
    draft.record_visited_cwd(PathBuf::from("/startup"));
    draft.record_visited_cwd(PathBuf::from("/user-dir"));
    draft.record_visited_cwd(PathBuf::from("/tool-1"));
    draft.record_visited_cwd(PathBuf::from("/tool-2"));
    assert_eq!(
        draft.visited_history_newest_first(),
        vec![
            PathBuf::from("/tool-2"),
            PathBuf::from("/tool-1"),
            PathBuf::from("/user-dir"),
            PathBuf::from("/startup"),
        ]
    );

    // 3. 兜底场景：无时间线与草稿栈时，仍补入 `mention_cwd`。
    let fallback = LxCwdSwitch {
        active_cwd: Some(PathBuf::from("/tool-2")),
        mention_cwd: Some(PathBuf::from("/user-dir")),
        ..Default::default()
    };
    assert_eq!(
        fallback.visited_history_newest_first(),
        vec![PathBuf::from("/tool-2"), PathBuf::from("/user-dir")]
    );
}

#[test]
fn cd_panel_groups_worktrees_nested_repos_and_arrival_sources_per_fixed_sample() {
    let startup = Path::new("/r");
    let docs = PathBuf::from("/r/docs");
    let wt_a = PathBuf::from("/r/.worktrees/a");
    let wt_b = PathBuf::from("/w/b");
    let ext_demo = PathBuf::from("/tmp/demo");
    let prefix_collision = PathBuf::from("/r-two");
    let nested_indep = PathBuf::from("/r/vendor/other");

    let discovery = CdDiscoverySnapshot {
        startup_cwd: startup.to_path_buf(),
        is_git_repo: true,
        project_checkout_root: Some(startup.to_path_buf()),
        other_worktrees: vec![
            CdWorktreeItem {
                path: wt_a.clone(),
                branch: Some("feat-a".into()),
            },
            CdWorktreeItem {
                path: wt_b.clone(),
                branch: Some("feat-b".into()),
            },
        ],
        independent_git_roots: vec![nested_indep.clone()],
    };

    // 1. User /r -> /r/docs
    let mut state = LxCwdSwitch {
        active_cwd: Some(docs.clone()),
        switches: vec![notice("s1", 1, "/r", "/r/docs", CwdSwitchSource::User)],
        ..Default::default()
    };
    let p1 = CdPanel::build(
        Some(startup),
        state.active_cwd.as_deref(),
        &state.visited_history_newest_first(),
        &state.last_arrival_sources(),
        Some(&discovery),
    );
    assert_eq!(p1.all_entries[0].path, startup);
    assert!(p1.all_entries[0].is_start);
    assert_eq!(p1.all_entries[0].group, CdGroup::Project);
    assert_eq!(p1.all_entries[1].path, docs);
    assert!(p1.all_entries[1].is_current);
    assert_eq!(p1.all_entries[1].group, CdGroup::Project);
    assert_eq!(p1.all_entries[1].last_source, Some(CwdSwitchSource::User));

    // 2. Tool /r/docs -> /r/.worktrees/a（嵌套工作树归 Worktrees 且不重复）
    state.active_cwd = Some(wt_a.clone());
    state.switches.push(notice(
        "s2",
        2,
        "/r/docs",
        "/r/.worktrees/a",
        CwdSwitchSource::Tool,
    ));
    let p2 = CdPanel::build(
        Some(startup),
        state.active_cwd.as_deref(),
        &state.visited_history_newest_first(),
        &state.last_arrival_sources(),
        Some(&discovery),
    );
    let a_matches: Vec<_> = p2.all_entries.iter().filter(|e| e.path == wt_a).collect();
    assert_eq!(
        a_matches.len(),
        1,
        "discovered worktree must not duplicate visited path"
    );
    assert_eq!(a_matches[0].group, CdGroup::Worktrees);
    assert!(a_matches[0].is_current);
    assert_eq!(a_matches[0].last_source, Some(CwdSwitchSource::Tool));
    assert_eq!(a_matches[0].branch.as_deref(), Some("feat-a"));

    // 3. Tool a -> /tmp/demo
    state.active_cwd = Some(ext_demo.clone());
    state.switches.push(notice(
        "s3",
        3,
        "/r/.worktrees/a",
        "/tmp/demo",
        CwdSwitchSource::Tool,
    ));
    // 4. User /tmp/demo -> /tmp/demo（仅对齐 @，from == to 不覆盖 Tool 来源）
    state.switches.push(notice(
        "s4",
        4,
        "/tmp/demo",
        "/tmp/demo",
        CwdSwitchSource::User,
    ));
    let p4 = CdPanel::build(
        Some(startup),
        state.active_cwd.as_deref(),
        &state.visited_history_newest_first(),
        &state.last_arrival_sources(),
        Some(&discovery),
    );
    let demo_entry = p4.all_entries.iter().find(|e| e.path == ext_demo).unwrap();
    assert_eq!(demo_entry.group, CdGroup::External);
    assert!(demo_entry.is_current);
    assert_eq!(
        demo_entry.last_source,
        Some(CwdSwitchSource::Tool),
        "from == to User alignment must not overwrite Agent source"
    );
    let docs_entry = p4.all_entries.iter().find(|e| e.path == docs).unwrap();
    assert_eq!(docs_entry.last_source, Some(CwdSwitchSource::User));

    // 5. User /tmp/demo -> a：a 去掉 Agent，/tmp/demo 仍标 Agent，未访问 /w/b 一直可见且无来源
    state.active_cwd = Some(wt_a.clone());
    state.switches.push(notice(
        "s5",
        5,
        "/tmp/demo",
        "/r/.worktrees/a",
        CwdSwitchSource::User,
    ));
    state.record_visited_cwd(prefix_collision.clone());
    state.record_visited_cwd(nested_indep.clone());
    let p5 = CdPanel::build(
        Some(startup),
        state.active_cwd.as_deref(),
        &state.visited_history_newest_first(),
        &state.last_arrival_sources(),
        Some(&discovery),
    );
    assert_eq!(
        p5.all_entries
            .iter()
            .find(|e| e.path == wt_a)
            .unwrap()
            .last_source,
        Some(CwdSwitchSource::User)
    );
    assert_eq!(
        p5.all_entries
            .iter()
            .find(|e| e.path == ext_demo)
            .unwrap()
            .last_source,
        Some(CwdSwitchSource::Tool)
    );
    let b_entry = p5.all_entries.iter().find(|e| e.path == wt_b).unwrap();
    assert_eq!(b_entry.group, CdGroup::Worktrees);
    assert_eq!(b_entry.last_source, None);
    assert_eq!(b_entry.branch.as_deref(), Some("feat-b"));
    // 字符串前缀冲突 `/r-two` 与嵌套独立仓 `/r/vendor/other` 均归 External。
    assert_eq!(
        p5.all_entries
            .iter()
            .find(|e| e.path == prefix_collision)
            .unwrap()
            .group,
        CdGroup::External
    );
    assert_eq!(
        p5.all_entries
            .iter()
            .find(|e| e.path == nested_indep)
            .unwrap()
            .group,
        CdGroup::External
    );
    // 分组连续单调：Project <= Worktrees <= External。
    assert!(p5.all_entries.windows(2).all(|w| w[0].group <= w[1].group));
}

#[test]
fn cd_panel_exact_query_selects_exact_entry_without_breaking_group_order_and_refresh_clears_vanished()
 {
    let startup = Path::new("/work/app");
    let ext = PathBuf::from("/tmp/app");
    let mut panel = CdPanel::build(Some(startup), None, std::slice::from_ref(&ext), &[], None);

    // 精确输入外部路径：列表仍保持 Project 在前、External 在后，但默认选中精确命中的 External 项。
    panel.set_query("/tmp/app");
    assert_eq!(panel.filtered.len(), 1);
    assert_eq!(
        panel.active_entry().map(|e| e.path.as_path()),
        Some(ext.as_path())
    );

    // 模拟刷新后原选中路径消失，而仍有其他候选：清除选中，禁止把原下标静默映射到另一路径。
    let mut refreshed = CdPanel::build(
        Some(startup),
        None,
        &[PathBuf::from("/work/app/docs")],
        &[],
        None,
    );
    refreshed.restore_selection_after_refresh(Some(&ext), true, None);
    assert!(refreshed.selection_cleared);
    assert_eq!(refreshed.active_entry(), None);

    // 用户按方向键后恢复可选状态。
    let mut slash = SlashPanel::Cd(Box::new(refreshed));
    assert!(slash.move_active(1));
    let SlashPanel::Cd(cd) = &slash else {
        panic!("expected Cd panel");
    };
    assert!(!cd.selection_cleared);
    assert_eq!(cd.window.active, 0);
}

#[test]
fn legacy_project_cwd_fallback_prefers_latest_move_then_first_from_then_pane_startup() {
    let mk = |seq: i64, from: &str, to: &str, source: CwdSwitchSource| {
        crate::db::chat::CwdSwitchRecord {
            id: format!("c-{seq}"),
            sequence: seq,
            from_cwd: from.into(),
            to_cwd: to.into(),
            source,
            injected_prompt: String::new(),
            created_at_ms: seq,
        }
    };
    // 1. 有 Move 记录 -> 取最近一次 Move.to_cwd，不取后续 Tool.to_cwd。
    let with_move = vec![
        mk(1, "/orig", "/sub", CwdSwitchSource::User),
        mk(2, "/sub", "/moved", CwdSwitchSource::Move),
        mk(3, "/moved", "/tool-dir", CwdSwitchSource::Tool),
    ];
    assert_eq!(
        LxCwdSwitch::fallback_legacy_project_cwd(&with_move, Some(Path::new("/pane"))),
        Some(PathBuf::from("/moved"))
    );

    // 2. 无 Move 记录 -> 取最早切换的 from_cwd。
    let no_move = vec![
        mk(1, "/orig-linked", "/other", CwdSwitchSource::Tool),
        mk(2, "/other", "/third", CwdSwitchSource::User),
    ];
    assert_eq!(
        LxCwdSwitch::fallback_legacy_project_cwd(&no_move, Some(Path::new("/pane"))),
        Some(PathBuf::from("/orig-linked"))
    );

    // 3. 无记录 -> 回退窗格启动路径。
    assert_eq!(
        LxCwdSwitch::fallback_legacy_project_cwd(&[], Some(Path::new("/pane"))),
        Some(PathBuf::from("/pane"))
    );
}

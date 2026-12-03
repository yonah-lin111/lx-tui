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
    assert!(panel.all_entries[0].is_project);
    assert!(!panel.all_entries[0].is_current);

    assert_eq!(panel.all_entries[1].path, repo_b);
    assert!(!panel.all_entries[1].is_project);
    assert!(panel.all_entries[1].is_current);

    assert_eq!(panel.all_entries[2].path, repo_a);
    assert!(!panel.all_entries[2].is_project);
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
    assert!(panel.all_entries[0].is_project);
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
    assert!(panel.all_entries[panel.filtered[0]].is_project);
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

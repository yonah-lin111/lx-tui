//! `/move` 双 Tab 状态机单元测试：
//! - Tab 切换（`Switched` <-> `Workspaces`）
//! - `Active` / `History` 分层展示、Remote 过滤、git 主工作区归一与 `repo_key` 去重
//! - 模糊搜索过滤与 `(current)` 标记
//! - 分组头跳过逻辑在 UI 模型与状态索引间一致

use std::path::PathBuf;

use super::*;
use crate::app::state::{LxEntry, SlashCommand, SlashPanel};

#[test]
fn move_command_registered_with_mv_alias_for_local_sessions_only() {
    assert!(SlashCommand::ALL.contains(&SlashCommand::Move));
    assert_eq!(SlashCommand::Move.name(), "move");
    assert_eq!(SlashCommand::Move.text(), "/move");
    assert_eq!(SlashCommand::Move.aliases(), &["mv"]);
    assert_eq!(
        SlashPanel::commands_matching("mv"),
        vec![SlashCommand::Move]
    );
    assert_eq!(
        SlashPanel::commands_matching("move"),
        vec![SlashCommand::Move]
    );

    let ai_web = SlashPanel::command_entries_for(LxEntry::AiWeb, "move");
    assert!(ai_web.is_empty(), "AiWeb 不得暴露 /move");
    let automation = SlashPanel::command_entries_for(LxEntry::Automation, "move");
    assert!(automation.is_empty(), "Automation 不得暴露 /move");
}

#[test]
fn tab_switching_cycles_between_switched_and_workspaces() {
    let mut panel = MovePanel::loading(false);
    assert_eq!(panel.tab, MoveTab::Switched);
    assert!(panel.switch_tab(1));
    assert_eq!(panel.tab, MoveTab::Workspaces);
    assert!(panel.switch_tab(1));
    assert_eq!(panel.tab, MoveTab::Switched);
    assert!(panel.switch_tab(-1));
    assert_eq!(panel.tab, MoveTab::Workspaces);
    assert!(!panel.set_tab(MoveTab::Workspaces));
    assert!(panel.set_tab(MoveTab::Switched));
}

#[test]
fn workspace_candidates_normalize_worktrees_filter_remote_and_dedup_by_repo_key() {
    let main_repo = PathBuf::from("/work/alpha");
    let wt_feat = PathBuf::from("/work/alpha/.worktrees/feat");
    let wt_fix = PathBuf::from("/work/alpha/.worktrees/fix");
    let beta = PathBuf::from("/work/beta");

    let active = vec![
        // Remote 工作区必须严格过滤。
        RawMoveWorkspace {
            name: "prod-ssh".into(),
            path: PathBuf::from("remote://prod-1"),
            is_remote: true,
            git_repo_root: None,
            git_main_name: None,
            git_main_branch: None,
        },
        // Active 中打开的是 linked worktree，应归一为主工作区 `/work/alpha`。
        RawMoveWorkspace {
            name: "feat".into(),
            path: wt_feat.clone(),
            is_remote: false,
            git_repo_root: Some(main_repo.clone()),
            git_main_name: Some("alpha-custom".into()),
            git_main_branch: Some("main".into()),
        },
        // 同一仓库的第二个 worktree 紧随其后，按 `repo_key` 去重不得重复出现。
        RawMoveWorkspace {
            name: "fix".into(),
            path: wt_fix,
            is_remote: false,
            git_repo_root: Some(main_repo.clone()),
            git_main_name: Some("alpha-custom".into()),
            git_main_branch: Some("main".into()),
        },
    ];
    let history = vec![
        // History 里再次出现主仓库 `/work/alpha`，因已在 Active 出现过，必须跳过。
        RawMoveWorkspace {
            name: "alpha".into(),
            path: main_repo.clone(),
            is_remote: false,
            git_repo_root: Some(main_repo.clone()),
            git_main_name: Some("alpha-custom".into()),
            git_main_branch: Some("main".into()),
        },
        // History 里的远程工作区也要过滤。
        RawMoveWorkspace {
            name: "staging".into(),
            path: PathBuf::from("/ssh/staging"),
            is_remote: true,
            git_repo_root: None,
            git_main_name: None,
            git_main_branch: None,
        },
        // 非 git 本地工作区保留在 History。
        RawMoveWorkspace {
            name: "beta".into(),
            path: beta.clone(),
            is_remote: false,
            git_repo_root: None,
            git_main_name: None,
            git_main_branch: None,
        },
    ];

    let candidates = build_workspace_candidates(
        active,
        history,
        Some(main_repo.as_path()),
        Some(main_repo.as_path()),
    );
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0].name, "alpha-custom");
    assert_eq!(candidates[0].target_path, main_repo);
    assert_eq!(candidates[0].repo_key, PathBuf::from("/work/alpha"));
    assert_eq!(candidates[0].git_branch.as_deref(), Some("main"));
    assert_eq!(candidates[0].section, MoveSection::ActiveWorkspaces);
    assert!(candidates[0].is_current);

    assert_eq!(candidates[1].name, "beta");
    assert_eq!(candidates[1].target_path, beta);
    assert_eq!(candidates[1].repo_key, PathBuf::from("/work/beta"));
    assert_eq!(candidates[1].section, MoveSection::HistoryWorkspaces);
    assert!(!candidates[1].is_current);
}

#[test]
fn switched_candidates_preserve_order_deduplicate_and_fuzzy_filter() {
    let switched = build_switched_candidates(
        vec![
            RawMoveSwitched {
                name: "wt-feat".into(),
                target_path: PathBuf::from("/work/alpha/.worktrees/feat"),
                repo_key: PathBuf::from("/work/alpha"),
                git_branch: Some("feat".into()),
            },
            RawMoveSwitched {
                name: "wt-feat-dup".into(),
                target_path: PathBuf::from("/work/alpha/.worktrees/feat"),
                repo_key: PathBuf::from("/work/alpha"),
                git_branch: Some("feat".into()),
            },
            RawMoveSwitched {
                name: "docs".into(),
                target_path: PathBuf::from("/work/docs"),
                repo_key: PathBuf::from("/work/docs"),
                git_branch: None,
            },
        ],
        Some(Path::new("/work/alpha")),
        Some(Path::new("/work/alpha/.worktrees/feat")),
    );
    assert_eq!(switched.len(), 2);
    assert!(switched[0].is_current);
    assert!(!switched[1].is_current);

    let workspaces = vec![
        MoveCandidate {
            name: "alpha".into(),
            target_path: PathBuf::from("/work/alpha"),
            repo_key: PathBuf::from("/work/alpha"),
            git_branch: Some("main".into()),
            section: MoveSection::ActiveWorkspaces,
            is_current: false,
        },
        MoveCandidate {
            name: "notes".into(),
            target_path: PathBuf::from("/work/notes"),
            repo_key: PathBuf::from("/work/notes"),
            git_branch: None,
            section: MoveSection::HistoryWorkspaces,
            is_current: false,
        },
    ];

    let mut panel = MovePanel::new(switched, workspaces);
    assert_eq!(panel.current_index(), Some(0));
    panel.set_query("docs");
    assert_eq!(panel.active_filtered().len(), 1);
    assert_eq!(panel.active_entry().map(|c| c.name.as_str()), Some("docs"));
    assert_eq!(panel.current_index(), None);

    // 切到 Workspaces Tab 保持当前过滤词，输入空串恢复全部两层。
    assert!(panel.switch_tab(1));
    assert!(!panel.has_matches());
    panel.set_query("notes");
    assert_eq!(panel.active_filtered().len(), 1);
    assert_eq!(panel.active_entry().map(|c| c.name.as_str()), Some("notes"));
    panel.set_query("");
    assert_eq!(panel.active_filtered().len(), 2);
}

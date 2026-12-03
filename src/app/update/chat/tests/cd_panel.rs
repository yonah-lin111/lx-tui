//! `/cd` 二级目录选择面板交互状态机测试：触发、过滤、确认、手敲回退、`Tab`/`Esc` 与草稿历史。

use std::path::PathBuf;

use super::*;
use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::{LxEntry, SlashPanel};
use crate::app::update::{apply_session_cwd_switched, sync_session_cwd_after_rewind};
use crate::db::chat::{CwdSwitchRecord, CwdSwitchSource};

fn type_str(state: &mut AppState, text: &str) {
    for ch in text.chars() {
        crate::app::update::apply_lx_input(state, LxInput::Char(ch));
    }
}

#[test]
fn typing_cd_space_and_aliases_opens_cd_panel_with_project_and_history() {
    for prefix in ["/cd ", "/dir ", "/cwd "] {
        let mut state = ready_state("");
        state.workspaces[0].cwd = Some(PathBuf::from("/work/main-project"));
        let pane = focus_pane(&state);

        // 草稿态先后切换到 repo-a 和 repo-b，再切回 main-project。
        assert!(apply_session_cwd_switched(
            &mut state,
            pane,
            None,
            PathBuf::from("/work/repo-a").as_path(),
            None,
            true,
            true,
        ));
        assert!(apply_session_cwd_switched(
            &mut state,
            pane,
            None,
            PathBuf::from("/work/repo-b").as_path(),
            None,
            true,
            true,
        ));

        type_str(&mut state, prefix);
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        let Some(SlashPanel::Cd(panel)) = lx.slash.as_ref() else {
            panic!(
                "{prefix:?} 应自动打开 SlashPanel::Cd，实际为 {:?}",
                lx.slash
            );
        };
        let paths: Vec<PathBuf> = panel.all_entries.iter().map(|e| e.path.clone()).collect();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/work/main-project"),
                PathBuf::from("/work/repo-b"),
                PathBuf::from("/work/repo-a"),
            ],
            "{prefix:?} 应保持原项目第 1 位 + 最近访问倒序"
        );
        assert!(panel.all_entries[0].is_project);
        assert_eq!(panel.current_index(), Some(1));
    }
}

#[test]
fn filtering_and_selecting_history_entry_emits_change_cwd_and_keeps_draft() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/work/main-project"));
    let pane = focus_pane(&state);
    assert!(apply_session_cwd_switched(
        &mut state,
        pane,
        None,
        PathBuf::from("/work/api-service").as_path(),
        None,
        true,
        true,
    ));
    assert!(apply_session_cwd_switched(
        &mut state,
        pane,
        None,
        PathBuf::from("/work/main-project").as_path(),
        None,
        true,
        true,
    ));

    type_str(&mut state, "/cd api");
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    let Some(SlashPanel::Cd(panel)) = lx.slash.as_ref() else {
        panic!("expected CdPanel");
    };
    assert_eq!(panel.filtered.len(), 1);
    assert_eq!(
        panel.active_entry().map(|e| e.path.as_path()),
        Some(PathBuf::from("/work/api-service").as_path())
    );

    state.effects.clear();
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.slash.is_none(), "确认后关闭面板");
    assert_eq!(
        lx.input, "/cd api",
        "等待 FinishManualCd 回执前保留草稿防止竞态丢失"
    );
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::ChangeSessionCwd {
                pane: p,
                raw_path,
                ..
            } if *p == pane && raw_path == "/work/api-service"
        )),
        "应派发切换到高亮历史目录的 Effect: {:?}",
        state.effects
    );
}

#[test]
fn selecting_current_entry_closes_clears_and_shows_already_in_toast() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/work/main-project"));
    let pane = focus_pane(&state);

    type_str(&mut state, "/cd ");
    state.effects.clear();
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.slash.is_none(), "选中当前目录后关闭面板");
    assert!(lx.input.is_empty(), "选中当前目录后清空输入");
    assert!(
        lx.toast
            .as_ref()
            .is_some_and(|t| t.message.starts_with("Already in ")),
        "应显示 Already in 轻提示: {:?}",
        lx.toast
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::ChangeSessionCwd { .. }))
    );
}

#[test]
fn unmatched_typed_path_tab_is_noop_and_enter_submits_new_path() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/work/main-project"));
    let pane = focus_pane(&state);

    type_str(&mut state, "/cd /brand/new-repo");
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    let Some(SlashPanel::Cd(panel)) = lx.slash.as_ref() else {
        panic!("expected CdPanel");
    };
    assert!(!panel.has_matches(), "手敲全新路径应进入无匹配占位态");

    // Tab 在无匹配占位行不得误提交或关闭面板。
    state.effects.clear();
    crate::app::update::apply_lx_input(&mut state, LxInput::Tab);
    assert!(matches!(
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.as_ref()),
        Some(SlashPanel::Cd(_))
    ));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::ChangeSessionCwd { .. }))
    );

    // Enter 关闭面板并按手敲路径提交。
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    assert!(
        state
            .pane_anywhere(pane)
            .is_some_and(|t| t.lx.slash.is_none())
    );
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::ChangeSessionCwd { raw_path, .. } if raw_path == "/brand/new-repo"
        )),
        "无匹配时 Enter 应走标准 /cd 提交手敲路径: {:?}",
        state.effects
    );
}

#[test]
fn escape_closes_cd_panel_while_keeping_typed_input() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/work/main-project"));
    let pane = focus_pane(&state);

    type_str(&mut state, "/cd /custom/path");
    assert!(matches!(
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.as_ref()),
        Some(SlashPanel::Cd(_))
    ));

    crate::app::update::apply_lx_input(&mut state, LxInput::Escape);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.slash.is_none(), "Esc 应关闭 /cd 面板");
    assert_eq!(lx.input, "/cd /custom/path", "Esc 必须保留输入框草稿");
}

#[test]
fn rewind_clears_draft_history_from_cd_panel() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/work/main-project"));
    let pane = focus_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess-rw".into());
    }
    assert!(apply_session_cwd_switched(
        &mut state,
        pane,
        Some("sess-rw"),
        PathBuf::from("/work/future-dir").as_path(),
        None,
        true,
        true,
    ));

    let kept = vec![CwdSwitchRecord {
        id: "c1".into(),
        sequence: 1,
        from_cwd: "/work/main-project".into(),
        to_cwd: "/work/past-dir".into(),
        source: CwdSwitchSource::User,
        injected_prompt: String::new(),
        created_at_ms: 1_000,
    }];
    assert!(sync_session_cwd_after_rewind(
        &mut state,
        "sess-rw",
        Some(PathBuf::from("/work/past-dir").as_path()),
        Some(PathBuf::from("/work/past-dir").as_path()),
        &kept,
    ));

    type_str(&mut state, "/cd ");
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    let Some(SlashPanel::Cd(panel)) = lx.slash.as_ref() else {
        panic!("expected CdPanel");
    };
    let paths: Vec<PathBuf> = panel.all_entries.iter().map(|e| e.path.clone()).collect();
    assert_eq!(
        paths,
        vec![
            PathBuf::from("/work/main-project"),
            PathBuf::from("/work/past-dir"),
        ],
        "rewind 后必须清空草稿历史，避免已回滚目录残留"
    );
}

#[test]
fn cd_panel_blocks_while_busy_and_ignores_non_local_entries() {
    // 1. 忙碌态尝试确认历史项弹 LX_CD_BUSY 且不派发切换。
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/work/main-project"));
    let pane = focus_pane(&state);
    assert!(apply_session_cwd_switched(
        &mut state,
        pane,
        None,
        PathBuf::from("/work/other").as_path(),
        None,
        true,
        true,
    ));
    type_str(&mut state, "/cd ");
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: "s1".into(),
                generation: 1,
            },
            assistant_id: "a1".into(),
        };
    }
    state.effects.clear();
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(
        lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(crate::ui::text::LX_CD_BUSY)
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::ChangeSessionCwd { .. }))
    );

    // 2. AiWeb / Automation 不自动打开 CdPanel。
    for entry in [LxEntry::AiWeb, LxEntry::Automation] {
        let mut s = ready_state("");
        let p = focus_pane(&s);
        s.pane_mut_anywhere(p).expect("pane").lx.entry = entry;
        type_str(&mut s, "/cd ");
        assert!(
            !matches!(
                s.pane_anywhere(p).and_then(|t| t.lx.slash.as_ref()),
                Some(SlashPanel::Cd(_))
            ),
            "{entry:?} 不应打开 SlashPanel::Cd"
        );
    }
}

#[test]
fn mouse_click_selects_cd_entry_and_ignores_placeholder() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/work/main-project"));
    let pane = focus_pane(&state);
    assert!(apply_session_cwd_switched(
        &mut state,
        pane,
        None,
        PathBuf::from("/work/repo-a").as_path(),
        None,
        true,
        true,
    ));
    assert!(apply_session_cwd_switched(
        &mut state,
        pane,
        None,
        PathBuf::from("/work/main-project").as_path(),
        None,
        true,
        true,
    ));

    type_str(&mut state, "/cd ");
    state.effects.clear();
    // 第 1 项为 `/work/repo-a`。
    assert!(crate::app::update::select_lx_slash(&mut state, pane, 1));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::ChangeSessionCwd { raw_path, .. } if raw_path == "/work/repo-a"
    )));

    // 无匹配占位行点击返回 false。
    type_str(&mut state, "zzz-no-match");
    state.effects.clear();
    assert!(!crate::app::update::select_lx_slash(&mut state, pane, 0));
    assert!(state.effects.is_empty());
}

#[test]
fn newline_and_enter_folder_are_noop_while_cd_panel_is_open() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/work/main-project"));
    let pane = focus_pane(&state);
    assert!(apply_session_cwd_switched(
        &mut state,
        pane,
        None,
        PathBuf::from("/work/api-service").as_path(),
        None,
        true,
        true,
    ));

    type_str(&mut state, "/cd ");
    crate::app::update::apply_lx_input(&mut state, LxInput::Newline);
    crate::app::update::apply_lx_input(&mut state, LxInput::EnterFolder);
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.input, "/cd ");
        assert_eq!(lx.cursor, 4);
        assert!(matches!(lx.slash, Some(SlashPanel::Cd(_))));
    }

    type_str(&mut state, "main");
    crate::app::update::apply_lx_input(&mut state, LxInput::Newline);
    crate::app::update::apply_lx_input(&mut state, LxInput::EnterFolder);
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.input, "/cd main");
        assert!(!lx.input.contains('\n'));
        let Some(SlashPanel::Cd(panel)) = lx.slash.as_ref() else {
            panic!("CdPanel should stay open and valid");
        };
        assert_eq!(panel.query, "main");
        assert_eq!(
            panel.active_entry().map(|e| e.path.as_path()),
            Some(PathBuf::from("/work/main-project").as_path())
        );
    }

    // 回车仍可正常触发切换到原项目目录。
    state.effects.clear();
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::ChangeSessionCwd { raw_path, .. } if raw_path == "/work/main-project"
    )));
}

#[test]
fn multi_pane_same_session_cwd_switch_and_rewind_refresh_open_cd_panel() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/work/main-project"));
    let pane1 = focus_pane(&state);
    let pane2 = state
        .active_tab_mut()
        .split_pane(pane1, crate::app::state::Direction::Horizontal)
        .expect("split");
    for pane in [pane1, pane2] {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = crate::app::state::PaneView::Lx;
        target.lx.chat.session_id = Some("sess-cd-sync".into());
    }

    // 1. 先切到 dir-a，并在 pane2 打开 /cd 面板（此时 dir-a 为 is_current）。
    let rec1 = CwdSwitchRecord {
        id: "c1".into(),
        sequence: 1,
        from_cwd: "/work/main-project".into(),
        to_cwd: "/work/dir-a".into(),
        source: CwdSwitchSource::User,
        injected_prompt: String::new(),
        created_at_ms: 1_000,
    };
    assert!(apply_session_cwd_switched(
        &mut state,
        pane1,
        Some("sess-cd-sync"),
        PathBuf::from("/work/dir-a").as_path(),
        Some(std::slice::from_ref(&rec1)),
        true,
        true,
    ));

    state.active_tab_mut().layout.focus_pane(pane2);
    type_str(&mut state, "/cd dir");
    // 在 pane2 把高亮落到 dir-a。
    {
        let lx2 = &state.pane_anywhere(pane2).expect("pane2").lx;
        let Some(SlashPanel::Cd(panel2)) = lx2.slash.as_ref() else {
            panic!("pane2 expected CdPanel");
        };
        assert_eq!(panel2.query, "dir");
        assert_eq!(panel2.all_entries.len(), 2);
        assert!(panel2.all_entries[1].is_current);
    }

    // 2. pane1 发生同会话目录切换（如 Agent 切到 dir-b）时，pane2 已打开的 CdPanel 同步刷新。
    let rec2 = CwdSwitchRecord {
        id: "c2".into(),
        sequence: 2,
        from_cwd: "/work/dir-a".into(),
        to_cwd: "/work/dir-b".into(),
        source: CwdSwitchSource::Tool,
        injected_prompt: String::new(),
        created_at_ms: 2_000,
    };
    assert!(apply_session_cwd_switched(
        &mut state,
        pane1,
        Some("sess-cd-sync"),
        PathBuf::from("/work/dir-b").as_path(),
        Some(&[rec1.clone(), rec2]),
        false,
        false,
    ));

    let dir_a_vis_idx = {
        let lx2 = &state.pane_anywhere(pane2).expect("pane2").lx;
        let Some(SlashPanel::Cd(panel2)) = lx2.slash.as_ref() else {
            panic!("pane2 CdPanel should stay open after sync");
        };
        assert_eq!(panel2.query, "dir", "刷新需保留 pane2 原过滤词");
        let cur_idx = panel2.current_index().expect("dir-b current");
        assert_eq!(
            panel2.all_entries[panel2.filtered[cur_idx]].path,
            PathBuf::from("/work/dir-b")
        );
        let dir_a_entry = panel2
            .all_entries
            .iter()
            .find(|e| e.path == std::path::Path::new("/work/dir-a"))
            .expect("dir-a entry");
        assert!(
            !dir_a_entry.is_current,
            "dir-a 的 is_current 必须被刷新为 false，允许用户切回"
        );
        panel2
            .filtered
            .iter()
            .position(|&idx| panel2.all_entries[idx].path == std::path::Path::new("/work/dir-a"))
            .expect("dir-a visible index")
    };

    // 3. 在 pane2 点选切回 dir-a：不得误判为 Already in，必须正常派发 Effect::ChangeSessionCwd。
    state.effects.clear();
    assert!(crate::app::update::select_lx_slash(
        &mut state,
        pane2,
        dir_a_vis_idx
    ));
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::ChangeSessionCwd { pane: p, raw_path, .. }
                if *p == pane2 && raw_path == "/work/dir-a"
        )),
        "刷新后从 pane2 切回 dir-a 应派发切换: {:?}",
        state.effects
    );

    // 4. Rewind 时同样同步刷新 pane2 已打开的 CdPanel。
    state.pane_mut_anywhere(pane2).expect("pane2").lx.clear();
    type_str(&mut state, "/cd dir");
    assert!(sync_session_cwd_after_rewind(
        &mut state,
        "sess-cd-sync",
        Some(PathBuf::from("/work/dir-a").as_path()),
        Some(PathBuf::from("/work/dir-a").as_path()),
        &[rec1],
    ));
    let lx2 = &state.pane_anywhere(pane2).expect("pane2").lx;
    let Some(SlashPanel::Cd(panel2)) = lx2.slash.as_ref() else {
        panic!("pane2 CdPanel should remain open after rewind");
    };
    assert_eq!(panel2.query, "dir");
    assert!(
        !panel2
            .all_entries
            .iter()
            .any(|e| e.path == std::path::Path::new("/work/dir-b")),
        "rewind 后已回滚目录 dir-b 应从 CdPanel 移除"
    );
    let cur_idx = panel2.current_index().expect("dir-a current after rewind");
    assert_eq!(
        panel2.all_entries[panel2.filtered[cur_idx]].path,
        PathBuf::from("/work/dir-a")
    );
}

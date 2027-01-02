//! `/cd` 斜杠命令、目录切换状态同步、撤销恢复与 `@` 提及根联动测试。

use std::path::PathBuf;

use super::*;
use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::{LxEntry, PaneView, SlashCommand, SlashPanel};
use crate::app::update::{
    apply_session_cwd_switched, lx_mention_root_for_pane, set_cwd_switches, sync_lx_mention_root,
    sync_session_cwd_after_rewind, toggle_cwd_switch,
};
use crate::db::chat::{CwdSwitchRecord, CwdSwitchSource};

fn cwd_record(
    id: &str,
    sequence: i64,
    from: &str,
    to: &str,
    source: CwdSwitchSource,
) -> CwdSwitchRecord {
    CwdSwitchRecord {
        id: id.into(),
        sequence,
        from_cwd: from.into(),
        to_cwd: to.into(),
        source,
        injected_prompt: if source == CwdSwitchSource::User {
            format!("switched {from} -> {to}")
        } else {
            String::new()
        },
        created_at_ms: 1_000 + sequence,
    }
}

#[test]
fn selecting_cd_from_slash_panel_echoes_prefix_and_handles_standalone() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    for ch in "/cd".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    assert!(matches!(
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.as_ref()),
        Some(SlashPanel::Commands { .. })
    ));

    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(
        matches!(lx.slash, Some(SlashPanel::Cd(_))),
        "采纳 /cd 后打开二级目录选择面板"
    );
    assert_eq!(lx.input, "/cd ");
    assert_eq!(lx.cursor, 4);
    assert_eq!(
        lx.active_argument_hint(),
        Some(crate::ui::text::LX_CD_ARG_HINT)
    );

    // 退格删掉空格：关闭 /cd 二级面板并无缝恢复命令候选面板。
    crate::app::update::apply_lx_input(&mut state, LxInput::Backspace);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "/cd");
    assert!(matches!(lx.slash, Some(SlashPanel::Commands { .. })));

    // 非独立行上触发 /cd 提示 Run /cd on its own line。
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.replace_input("hello\n/cd");
        target.lx.slash = Some(SlashPanel::Commands {
            items: vec![crate::app::state::SlashEntry::Command(SlashCommand::Cd)],
            window: Default::default(),
            query: "/cd".into(),
        });
    }
    assert!(crate::app::update::accept_slash_command(&mut state, pane));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(
        lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(crate::ui::text::LX_CD_STANDALONE_FAILED)
    );
}

fn seed_non_empty_message(state: &mut AppState, pane: PaneId) {
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target
        .lx
        .chat
        .messages
        .push(crate::app::state::ChatMessageView {
            id: "msg-seed-1".into(),
            sequence: 0,
            turn_index: 0,
            role: "user".into(),
            status: "complete".into(),
            kind: "chat".into(),
            shell: None,
            steps: Vec::new(),
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_context: None,
        });
}

#[test]
fn cd_empty_at_startup_keeps_echo_and_warns_without_effect() {
    // 1. 面板打开态直接回车选中当前项目目录：关闭面板、清空输入并提示 Already in ...，不派发切换。
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/startup-ws"));
    let pane = focus_pane(&state);
    seed_non_empty_message(&mut state, pane);
    for ch in "/cd ".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    assert!(matches!(
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.as_ref()),
        Some(SlashPanel::Cd(_))
    ));
    state.effects.clear();

    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.slash.is_none(), "选中当前目录后关闭面板");
    assert!(lx.input.is_empty(), "选中当前目录后清空输入");
    assert_eq!(
        lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(crate::ui::text::cwd_already_in_toast("/startup-ws").as_str())
    );
    assert!(
        !state.effects.iter().any(|effect| matches!(
            effect,
            Effect::ChangeSessionCwd { .. } | Effect::BeginChatTurn { .. }
        )),
        "已在启动目录且空参时不得派发切目录或发消息"
    );

    // 2. Esc 关闭面板保留 `/cd ` 后再回车：走标准 `/cd` 空参提示并保留 `/cd ` 回显。
    for ch in "/cd ".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    crate::app::update::apply_lx_input(&mut state, LxInput::Escape);
    state.effects.clear();
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "/cd ", "关闭面板后空参提交仍保留 `/cd ` 回显");
    assert_eq!(
        lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(crate::ui::text::LX_CD_EMPTY_AT_STARTUP)
    );
    assert!(!state.effects.iter().any(|effect| matches!(
        effect,
        Effect::ChangeSessionCwd { .. } | Effect::BeginChatTurn { .. }
    )));
}

#[test]
fn cd_empty_when_switched_resets_to_startup_cwd() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/startup-ws"));
    let pane = focus_pane(&state);
    seed_non_empty_message(&mut state, pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-1".into());
        target.lx.cwd_switch.active_cwd = Some(PathBuf::from("/other-repo"));
    }
    for ch in "/cd ".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    state.effects.clear();

    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::ChangeSessionCwd {
                pane: p,
                session_id: Some(sid),
                startup_cwd: Some(start),
                current_cwd,
                raw_path,
                ..
            } if *p == pane
                && sid == "sess-1"
                && start == &PathBuf::from("/startup-ws")
                && current_cwd == &PathBuf::from("/other-repo")
                && raw_path == "/startup-ws"
        )),
        "已切离启动目录时空参 `/cd ` 应重置回启动目录: {:?}",
        state.effects
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::BeginChatTurn { .. }))
    );
}

#[test]
fn cd_with_path_emits_change_session_cwd_effect_in_draft_and_aliases() {
    for typed in ["/cd ../target-repo", "/dir ../target-repo", "/cwd ~/proj"] {
        let expected = typed.split_once(' ').expect("space").1;
        let mut state = ready_state("");
        state.workspaces[0].cwd = Some(PathBuf::from("/startup-ws"));
        let pane = focus_pane(&state);
        seed_non_empty_message(&mut state, pane);
        for ch in typed.chars() {
            crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
        }
        state.effects.clear();

        crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

        assert!(
            state.effects.iter().any(|effect| matches!(
                effect,
                Effect::ChangeSessionCwd {
                    pane: p,
                    session_id: None,
                    workspace: Some(ws),
                    startup_cwd: Some(start),
                    current_cwd,
                    raw_path,
                    draft_revision: _,
                } if *p == pane
                    && ws == &PathBuf::from("/startup-ws")
                    && start == &PathBuf::from("/startup-ws")
                    && current_cwd == &PathBuf::from("/startup-ws")
                    && raw_path == expected
            )),
            "草稿态 {typed} 应派发 ChangeSessionCwd: {:?}",
            state.effects
        );
        assert!(
            !state
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::BeginChatTurn { .. }))
        );
    }
}

#[test]
fn cd_is_blocked_while_streaming_compacting_or_session_busy_elsewhere() {
    // 1. 本窗格正在流式回复
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    seed_non_empty_message(&mut state, pane);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: "sess-1".into(),
                generation: 1,
            },
            assistant_id: "a1".into(),
        };
        target.lx.input = "/cd /other".into();
        target.lx.cursor = target.lx.input.len();
    }
    state.effects.clear();
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "/cd /other", "忙碌拦截应保留用户输入");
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

    // 2. 本窗格正在 compact
    let mut state_compact = ready_state("");
    let pane_c = focus_pane(&state_compact);
    seed_non_empty_message(&mut state_compact, pane_c);
    if let Some(target) = state_compact.pane_mut_anywhere(pane_c) {
        target.lx.compact.running = Some("op-1".into());
        target.lx.input = "/cd /other".into();
        target.lx.cursor = target.lx.input.len();
    }
    crate::app::update::apply_lx_input(&mut state_compact, LxInput::Enter);
    assert_eq!(
        state_compact
            .pane_anywhere(pane_c)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(crate::ui::text::LX_CD_BUSY)
    );

    // 3. 同一会话在另一个窗格流式运行中
    let mut state_other = ready_state("");
    let pane1 = focus_pane(&state_other);
    seed_non_empty_message(&mut state_other, pane1);
    let pane2 = state_other
        .active_tab_mut()
        .split_pane(pane1, crate::app::state::Direction::Horizontal)
        .expect("split");
    if let Some(t1) = state_other.pane_mut_anywhere(pane1) {
        t1.lx.chat.session_id = Some("shared-sess".into());
        t1.lx.input = "/cd /other".into();
        t1.lx.cursor = t1.lx.input.len();
    }
    if let Some(t2) = state_other.pane_mut_anywhere(pane2) {
        t2.view = PaneView::Lx;
        t2.lx.chat.session_id = Some("shared-sess".into());
        t2.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane: pane2,
                session: "shared-sess".into(),
                generation: 1,
            },
            assistant_id: "a2".into(),
        };
    }
    state_other.active_tab_mut().layout.focus_pane(pane1);
    state_other.effects.clear();
    crate::app::update::apply_lx_input(&mut state_other, LxInput::Enter);
    assert_eq!(
        state_other
            .pane_anywhere(pane1)
            .expect("pane1")
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(crate::ui::text::LX_CD_BUSY)
    );
    assert!(
        !state_other
            .effects
            .iter()
            .any(|e| matches!(e, Effect::ChangeSessionCwd { .. }))
    );
}

#[test]
fn cd_is_ignored_in_shell_mode_and_non_local_entries() {
    // 1. `!` shell 模式下不走 `/cd`
    let mut state_shell = ready_state("");
    let _pane = focus_pane(&state_shell);
    for ch in "!/cd /tmp".chars() {
        crate::app::update::apply_lx_input(&mut state_shell, LxInput::Char(ch));
    }
    state_shell.effects.clear();
    crate::app::update::apply_lx_input(&mut state_shell, LxInput::Enter);
    assert!(
        !state_shell
            .effects
            .iter()
            .any(|e| matches!(e, Effect::ChangeSessionCwd { .. }))
    );

    // 2. AiWeb 与 Automation 不触发 `/cd`
    for entry in [LxEntry::AiWeb, LxEntry::Automation] {
        let mut state = ready_state("");
        let pane = focus_pane(&state);
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.entry = entry;
            target.lx.input = "/cd /tmp".into();
            target.lx.cursor = target.lx.input.len();
        }
        state.effects.clear();
        crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
        assert!(
            !state
                .effects
                .iter()
                .any(|e| matches!(e, Effect::ChangeSessionCwd { .. })),
            "{entry:?} 不应派发 ChangeSessionCwd"
        );
    }
}

#[test]
fn mention_root_follows_mention_cwd_not_active_cwd_for_lx_panes_only() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/ws"));
    let pane = focus_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.cwd = Some(PathBuf::from("/pane-term"));
    }

    assert_eq!(
        lx_mention_root_for_pane(&state, pane),
        Some(PathBuf::from("/pane-term"))
    );

    // 仅设置 active_cwd（模拟 Agent 自身 change_directory）：不影响 `@` 提及根，仅更新 project_root。
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.cwd_switch.active_cwd = Some(PathBuf::from("/agent-cwd"));
    }
    assert_eq!(
        lx_mention_root_for_pane(&state, pane),
        Some(PathBuf::from("/pane-term")),
        "Agent 切目录（仅 active_cwd）不得改变 `@` 扫描根"
    );
    assert!(sync_lx_mention_root(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.chat.project_root,
        Some(PathBuf::from("/agent-cwd"))
    );
    assert_eq!(
        target.lx.cwd_switch.startup_cwd,
        Some(PathBuf::from("/ws")),
        "startup_cwd 与 session_cwd_for_pane 对齐，优先工作区 cwd"
    );
    assert_eq!(
        target.lx.mention().root(),
        Some(PathBuf::from("/pane-term").as_path())
    );

    // 设置 mention_cwd（模拟用户 `/cd`）：Lx 视图的 `@` 扫描根切换到 mention_cwd。
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.cwd_switch.mention_cwd = Some(PathBuf::from("/manual-cd"));
    }
    assert_eq!(
        lx_mention_root_for_pane(&state, pane),
        Some(PathBuf::from("/manual-cd")),
        "Lx 视图必须优先使用用户 /cd 设置的 mention_cwd"
    );
    assert!(sync_lx_mention_root(&mut state, pane));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.mention().root(),
        Some(PathBuf::from("/manual-cd").as_path())
    );

    // 切到终端视图时忽略 lx.cwd_switch.mention_cwd，保持 pane.cwd 优先。
    state.pane_mut_anywhere(pane).expect("pane").view = PaneView::Terminal;
    assert_eq!(
        lx_mention_root_for_pane(&state, pane),
        Some(PathBuf::from("/pane-term"))
    );
}

#[test]
fn apply_session_cwd_switched_and_rewind_sync_across_panes() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/ws-startup"));
    let pane1 = focus_pane(&state);
    let pane2 = state
        .active_tab_mut()
        .split_pane(pane1, crate::app::state::Direction::Horizontal)
        .expect("split");
    for pane in [pane1, pane2] {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.chat.session_id = Some("sess-shared".into());
    }

    // 1. Agent 工具切目录（update_mention = false）：仅更新 active_cwd，不改变 mention_cwd 与 `@` 根。
    let tool_records = vec![cwd_record(
        "csw-t0",
        2,
        "/ws-startup",
        "/agent-repo",
        CwdSwitchSource::Tool,
    )];
    assert!(apply_session_cwd_switched(
        &mut state,
        pane1,
        Some("sess-shared"),
        PathBuf::from("/agent-repo").as_path(),
        Some(&tool_records),
        false,
        false,
    ));
    for pane in [pane1, pane2] {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(
            target.lx.cwd_switch.active_cwd,
            Some(PathBuf::from("/agent-repo"))
        );
        assert_eq!(target.lx.cwd_switch.mention_cwd, None);
        assert_eq!(
            lx_mention_root_for_pane(&state, pane),
            Some(PathBuf::from("/ws-startup"))
        );
    }

    // 2. 用户手动 `/cd`（update_mention = true）：同步更新 active_cwd 与 mention_cwd。
    let records = vec![cwd_record(
        "csw-1",
        3,
        "/ws-startup",
        "/external-repo",
        CwdSwitchSource::User,
    )];
    assert!(apply_session_cwd_switched(
        &mut state,
        pane1,
        Some("sess-shared"),
        PathBuf::from("/external-repo").as_path(),
        Some(&records),
        true,
        true,
    ));

    for pane in [pane1, pane2] {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(
            target.lx.cwd_switch.active_cwd,
            Some(PathBuf::from("/external-repo"))
        );
        assert_eq!(
            target.lx.cwd_switch.mention_cwd,
            Some(PathBuf::from("/external-repo"))
        );
        assert_eq!(
            target.lx.cwd_switch.approved_external_dirs,
            vec![PathBuf::from("/external-repo")]
        );
        assert_eq!(target.lx.cwd_switch.switches.len(), 1);
        assert_eq!(
            target.lx.chat.project_root,
            Some(PathBuf::from("/external-repo"))
        );
        assert_eq!(
            lx_mention_root_for_pane(&state, pane),
            Some(PathBuf::from("/external-repo"))
        );
    }

    // 3. 手动切回启动目录：active_cwd 与 mention_cwd 均归一为 None。
    assert!(apply_session_cwd_switched(
        &mut state,
        pane1,
        Some("sess-shared"),
        PathBuf::from("/ws-startup").as_path(),
        Some(&[]),
        true,
        true,
    ));
    for pane in [pane1, pane2] {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(target.lx.cwd_switch.active_cwd, None);
        assert_eq!(target.lx.cwd_switch.mention_cwd, None);
        assert!(target.lx.cwd_switch.switches.is_empty());
        assert_eq!(
            lx_mention_root_for_pane(&state, pane),
            Some(PathBuf::from("/ws-startup"))
        );
    }

    // 4. Rewind 恢复旧目录（含独立的 persisted_mention_cwd）并清空内存态已批准外部目录。
    let rewind_records = vec![
        cwd_record(
            "csw-u",
            4,
            "/ws-startup",
            "/user-dir",
            CwdSwitchSource::User,
        ),
        cwd_record(
            "csw-2",
            5,
            "/user-dir",
            "/rewound-dir",
            CwdSwitchSource::Tool,
        ),
    ];
    assert!(sync_session_cwd_after_rewind(
        &mut state,
        "sess-shared",
        Some(PathBuf::from("/rewound-dir").as_path()),
        Some(PathBuf::from("/user-dir").as_path()),
        &rewind_records,
    ));
    for pane in [pane1, pane2] {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(
            target.lx.cwd_switch.active_cwd,
            Some(PathBuf::from("/rewound-dir"))
        );
        assert_eq!(
            target.lx.cwd_switch.mention_cwd,
            Some(PathBuf::from("/user-dir"))
        );
        assert_eq!(
            lx_mention_root_for_pane(&state, pane),
            Some(PathBuf::from("/user-dir"))
        );
        assert!(
            target.lx.cwd_switch.approved_external_dirs.is_empty(),
            "rewind 后必须清空已批准外部目录"
        );
        assert_eq!(target.lx.cwd_switch.switches.len(), 2);
        assert_eq!(
            target.lx.chat.project_root,
            Some(PathBuf::from("/rewound-dir"))
        );
    }
}

#[test]
fn toggle_cwd_switch_merges_contiguous_user_switches_only() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    let switches = vec![
        cwd_record("csw-u1", 1, "/a", "/b", CwdSwitchSource::User),
        cwd_record("csw-u2", 2, "/b", "/c", CwdSwitchSource::User),
        // seq 4 中间隔了一张消息（假设 seq 3）
        cwd_record("csw-t1", 4, "/c", "/d", CwdSwitchSource::Tool),
        cwd_record("csw-u3", 5, "/d", "/e", CwdSwitchSource::User),
    ];
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.messages.push(ChatMessageView {
            sequence: 3,
            id: "m1".into(),
            kind: "chat".into(),
            role: "user".into(),
            status: "complete".into(),
            turn_index: 0,
            shell: None,
            steps: Vec::new(),
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
        });
    }
    assert!(set_cwd_switches(&mut state, pane, &switches));

    // D4 / §4.1：手动 `/cd`（User）逐条独立展示与折叠，点击 csw-u2 只展开 csw-u2，不影响 csw-u1 与 csw-u3。
    assert!(toggle_cwd_switch(&mut state, pane, "csw-u2"));
    let sw = &state.pane_anywhere(pane).expect("pane").lx.cwd_switch;
    assert!(sw.is_expanded("csw-u2"));
    assert!(!sw.is_expanded("csw-u1"));
    assert!(!sw.is_expanded("csw-u3"));

    // Tool 来源切换不产生外层用户系统事件卡，toggle_cwd_switch 返回 false。
    assert!(!toggle_cwd_switch(&mut state, pane, "csw-t1"));

    // 再次点击 csw-u2 收起自身。
    assert!(toggle_cwd_switch(&mut state, pane, "csw-u2"));
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .cwd_switch
            .is_expanded("csw-u2")
    );
}

#[test]
fn toggle_cwd_switch_supports_move_and_isolates_cross_source_and_hooks() {
    use crate::app::state::HookEventView;
    use crate::chat::hooks::{HookHandlerType, HookRunStatus};
    use crate::config::hooks::{HookEventName, HookSource};

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    let switches = vec![
        cwd_record("csw-m1", 1, "/a", "/b", CwdSwitchSource::Move),
        cwd_record("csw-m2", 2, "/b", "/c", CwdSwitchSource::Move),
        // 跨来源 User 紧跟在 Move 后，不得并入同一组。
        cwd_record("csw-u1", 3, "/c", "/d", CwdSwitchSource::User),
        // 下一组 Move 之间在 seq 5 夹杂一条可见 hook 事件，不得跨 hook 合并。
        cwd_record("csw-m3", 4, "/d", "/e", CwdSwitchSource::Move),
        cwd_record("csw-m4", 6, "/e", "/f", CwdSwitchSource::Move),
    ];
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.hooks.events.push(HookEventView {
            id: "hk-1".into(),
            sequence: 5,
            event_name: HookEventName::SessionStart,
            event_label: "SessionStart".into(),
            handler_type: HookHandlerType::Command,
            source: HookSource::User,
            source_label: "user".into(),
            status: HookRunStatus::Completed,
            status_message: None,
            summary_text: "ok".into(),
            executed_content: String::new(),
            entries: Vec::new(),
            has_injected_context: false,
            visible: true,
            duration_ms: 10,
            created_at_ms: 1,
            message_id: None,
            step_position: None,
            target_summary: None,
            trigger_detail: None,
            tool_call_id: None,
        });
    }
    assert!(set_cwd_switches(&mut state, pane, &switches));

    // 1. 连续同来源 Move 组 [csw-m1, csw-m2] 可自由点击展开与折叠（组状态以首条 csw-m1 为键），不波及紧邻的 User。
    assert!(toggle_cwd_switch(&mut state, pane, "csw-m2"));
    let sw = &state.pane_anywhere(pane).expect("pane").lx.cwd_switch;
    assert!(sw.is_expanded("csw-m1"));
    assert!(!sw.is_expanded("csw-u1"));
    assert!(!sw.is_expanded("csw-m3"));

    assert!(toggle_cwd_switch(&mut state, pane, "csw-m1"));
    let sw = &state.pane_anywhere(pane).expect("pane").lx.cwd_switch;
    assert!(!sw.is_expanded("csw-m1"));

    // 2. 单条 Move（中间被可见 hook 隔开）各自独立展开/折叠。
    assert!(toggle_cwd_switch(&mut state, pane, "csw-m3"));
    let sw = &state.pane_anywhere(pane).expect("pane").lx.cwd_switch;
    assert!(sw.is_expanded("csw-m3"));
    assert!(!sw.is_expanded("csw-m4"));

    assert!(toggle_cwd_switch(&mut state, pane, "csw-m4"));
    let sw = &state.pane_anywhere(pane).expect("pane").lx.cwd_switch;
    assert!(sw.is_expanded("csw-m4"));
}

#[test]
fn permission_switch_after_cd_emits_writable_root_for_switched_cwd() {
    use crate::chat::tools::cwd::canonical_or_self;
    use crate::config::sandbox::SandboxMode;

    let root = std::env::temp_dir().join(format!(
        "lx-perm-cd-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or_default()
    ));
    let startup = root.join("startup");
    let switched = root.join("switched");
    std::fs::create_dir_all(&startup).expect("create startup");
    std::fs::create_dir_all(&switched).expect("create switched");
    let startup_canon = canonical_or_self(&startup);
    let switched_canon = canonical_or_self(&switched);

    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(startup_canon.clone());
    state.sandbox.mode = SandboxMode::ReadOnly;
    let pane = focus_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess-perm-cd".into());
        target.lx.chat.messages.push(ChatMessageView {
            sequence: 0,
            id: "m1".into(),
            kind: "chat".into(),
            role: "user".into(),
            status: "complete".into(),
            turn_index: 0,
            shell: None,
            steps: Vec::new(),
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
        });
    }

    assert!(apply_session_cwd_switched(
        &mut state,
        pane,
        Some("sess-perm-cd"),
        &switched_canon,
        None,
        true,
        true,
    ));
    state.effects.clear();

    assert!(super::super::permission_switch::apply_permission_selection(
        &mut state,
        pane,
        SandboxMode::WorkspaceWrite,
    ));

    let expected_root = format!(
        "<writable_root>{}</writable_root>",
        switched_canon.display()
    );
    let stale_root = format!("<writable_root>{}</writable_root>", startup_canon.display());
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.permission_switch.switches.len(), 1);
    let notice_prompt = &target.lx.permission_switch.switches[0].injected_prompt;
    assert!(
        notice_prompt.contains(&expected_root),
        "permission switch notice must include switched writable_root: {notice_prompt}"
    );
    assert!(
        !notice_prompt.contains(&stale_root),
        "permission switch notice must not use startup writable_root: {notice_prompt}"
    );
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::PersistSandboxMode {
                switch_commit: Some(commit),
                ..
            } if commit.injected_prompt.contains(&expected_root)
                && !commit.injected_prompt.contains(&stale_root)
        )),
        "PersistSandboxMode commit must match switched writable_root: {:?}",
        state.effects
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cd_empty_when_only_mention_cwd_switched_resets_to_startup_cwd() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/startup-ws"));
    let pane = focus_pane(&state);
    seed_non_empty_message(&mut state, pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-1".into());
        // Agent 已切回启动目录（active_cwd == None），但用户曾 /cd 过（mention_cwd == Some）。
        target.lx.cwd_switch.active_cwd = None;
        target.lx.cwd_switch.mention_cwd = Some(PathBuf::from("/other-repo"));
    }
    for ch in "/cd ".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    state.effects.clear();

    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::ChangeSessionCwd {
                pane: p,
                startup_cwd: Some(start),
                raw_path,
                ..
            } if *p == pane
                && start == &PathBuf::from("/startup-ws")
                && raw_path == "/startup-ws"
        )),
        "仅 mention_cwd 偏离启动目录时空参 `/cd ` 也应派发重置回启动目录: {:?}",
        state.effects
    );
}

#[test]
fn try_send_and_steer_resolve_at_references_from_mention_root_while_execution_uses_active_cwd() {
    use crate::chat::tools::cwd::canonical_or_self;

    let root = std::env::temp_dir().join(format!(
        "lx-send-mention-root-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or_default()
    ));
    let dir_a = root.join("dir-a");
    let dir_b = root.join("dir-b");
    std::fs::create_dir_all(&dir_a).expect("dir_a");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    std::fs::write(dir_a.join("file_in_a.rs"), "pub fn from_a() {}\n").expect("write a");
    std::fs::write(dir_b.join("file_in_b.rs"), "pub fn from_b() {}\n").expect("write b");
    let canon_a = canonical_or_self(&dir_a);
    let canon_b = canonical_or_self(&dir_b);

    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(canon_a.clone());
    let pane = focus_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess-ref".into());
    }

    // Agent 通过工具切到 dir_b（update_mention = false）：执行 cwd 为 B，@ 面板根保持 A。
    assert!(apply_session_cwd_switched(
        &mut state,
        pane,
        Some("sess-ref"),
        &canon_b,
        None,
        false,
        false,
    ));
    assert_eq!(state.session_cwd_for_pane(pane), Some(canon_b.clone()));
    assert_eq!(
        lx_mention_root_for_pane(&state, pane),
        Some(canon_a.clone())
    );

    // 1. 普通发送：@file_in_a.rs 按 A（mention root）解析成附件，而仅存在于 B 的 @file_in_b.rs 不会被解析，同时执行 cwd 仍为 B。
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target
            .lx
            .replace_input("please check @file_in_a.rs and @file_in_b.rs");
    }
    state.effects.clear();
    assert!(crate::app::update::try_send(&mut state, pane));
    let begin_attachments = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::BeginChatTurn { attachments, .. } => Some(attachments.clone()),
            _ => None,
        })
        .expect("BeginChatTurn emitted");
    assert!(
        begin_attachments
            .iter()
            .any(|att| att.source_path.as_deref() == Some("file_in_a.rs")),
        "普通发送的 @file_in_a.rs 必须按 mention root (/A) 解析: {begin_attachments:?}"
    );
    assert!(
        !begin_attachments
            .iter()
            .any(|att| att.source_path.as_deref() == Some("file_in_b.rs")),
        "普通发送不应按 active_cwd (/B) 解析 @file_in_b.rs: {begin_attachments:?}"
    );
    assert_eq!(state.session_cwd_for_pane(pane), Some(canon_b.clone()));

    // 2. 流中 steer：同样按 mention root (/A) 解析 @file_in_a.rs，不解析 @file_in_b.rs，执行 cwd 仍为 B。
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.request = RequestState::Streaming {
            key: crate::app::state::RequestKey {
                pane,
                session: "sess-ref".into(),
                generation: 1,
            },
            assistant_id: "asst-1".into(),
        };
        target
            .lx
            .replace_input("also read @file_in_a.rs and @file_in_b.rs");
    }
    assert!(crate::app::update::try_send(&mut state, pane));
    let pending = &state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .pending_steers;
    assert_eq!(pending.len(), 1);
    assert!(
        pending[0]
            .attachments
            .iter()
            .any(|att| att.source_path.as_deref() == Some("file_in_a.rs")),
        "steer 的 @file_in_a.rs 必须按 mention root (/A) 解析: {:?}",
        pending[0].attachments
    );
    assert!(
        !pending[0]
            .attachments
            .iter()
            .any(|att| att.source_path.as_deref() == Some("file_in_b.rs")),
        "steer 不应按 active_cwd (/B) 解析 @file_in_b.rs: {:?}",
        pending[0].attachments
    );
    assert_eq!(state.session_cwd_for_pane(pane), Some(canon_b));

    let _ = std::fs::remove_dir_all(&root);
}

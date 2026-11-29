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
    assert!(lx.slash.is_none(), "采纳 /cd 后关闭命令面板");
    assert_eq!(lx.input, "/cd ");
    assert_eq!(lx.cursor, 4);
    assert_eq!(
        lx.active_argument_hint(),
        Some(crate::ui::text::LX_CD_ARG_HINT)
    );

    // 退格删掉空格：回到 `/cd` 并重新打开命令候选面板。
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

#[test]
fn cd_empty_at_startup_keeps_echo_and_warns_without_effect() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    for ch in "/cd ".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    state.effects.clear();

    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "/cd ", "已在启动目录时保留 `/cd ` 回显");
    assert_eq!(
        lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(crate::ui::text::LX_CD_EMPTY_AT_STARTUP)
    );
    assert!(
        !state.effects.iter().any(|effect| matches!(
            effect,
            Effect::ChangeSessionCwd { .. } | Effect::BeginChatTurn { .. }
        )),
        "已在启动目录且空参时不得派发切目录或发消息"
    );
}

#[test]
fn cd_empty_when_switched_resets_to_startup_cwd() {
    let mut state = ready_state("");
    state.workspaces[0].cwd = Some(PathBuf::from("/startup-ws"));
    let pane = focus_pane(&state);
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
fn mention_root_follows_active_cwd_for_lx_panes_only() {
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

    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.cwd_switch.active_cwd = Some(PathBuf::from("/session-cwd"));
    }
    assert_eq!(
        lx_mention_root_for_pane(&state, pane),
        Some(PathBuf::from("/session-cwd")),
        "Lx 视图必须优先使用 session active_cwd"
    );
    assert!(sync_lx_mention_root(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .project_root,
        Some(PathBuf::from("/session-cwd"))
    );

    // 切到终端视图时忽略 lx.cwd_switch.active_cwd，保持 pane.cwd 优先。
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
    ));

    for pane in [pane1, pane2] {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(
            target.lx.cwd_switch.active_cwd,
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

    // 切回启动目录：active_cwd 归一为 None。
    assert!(apply_session_cwd_switched(
        &mut state,
        pane1,
        Some("sess-shared"),
        PathBuf::from("/ws-startup").as_path(),
        Some(&[]),
        true,
    ));
    for pane in [pane1, pane2] {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(target.lx.cwd_switch.active_cwd, None);
        assert!(target.lx.cwd_switch.switches.is_empty());
        assert_eq!(
            lx_mention_root_for_pane(&state, pane),
            Some(PathBuf::from("/ws-startup"))
        );
    }

    // Rewind 恢复旧目录并清空内存态已批准外部目录。
    let rewind_records = vec![cwd_record(
        "csw-2",
        5,
        "/ws-startup",
        "/rewound-dir",
        CwdSwitchSource::Tool,
    )];
    assert!(sync_session_cwd_after_rewind(
        &mut state,
        "sess-shared",
        Some(PathBuf::from("/rewound-dir").as_path()),
        &rewind_records,
    ));
    for pane in [pane1, pane2] {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(
            target.lx.cwd_switch.active_cwd,
            Some(PathBuf::from("/rewound-dir"))
        );
        assert!(
            target.lx.cwd_switch.approved_external_dirs.is_empty(),
            "rewind 后必须清空已批准外部目录"
        );
        assert_eq!(target.lx.cwd_switch.switches.len(), 1);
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

    // 点击 csw-u2 会展开连续用户组 [csw-u1, csw-u2] 的首条 csw-u1，不影响 seq 3 之后的 csw-u3。
    assert!(toggle_cwd_switch(&mut state, pane, "csw-u2"));
    let sw = &state.pane_anywhere(pane).expect("pane").lx.cwd_switch;
    assert!(sw.is_expanded("csw-u1"));
    assert!(!sw.is_expanded("csw-u3"));

    // Tool 来源切换不产生用户系统事件卡，toggle_cwd_switch 返回 false。
    assert!(!toggle_cwd_switch(&mut state, pane, "csw-t1"));

    // 再次点击收起整组。
    assert!(toggle_cwd_switch(&mut state, pane, "csw-u1"));
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .cwd_switch
            .is_expanded("csw-u1")
    );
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

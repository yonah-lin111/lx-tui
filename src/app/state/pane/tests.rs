//! 侧栏 Agent 标题解析与内存覆盖生命周期测试。

use super::*;

use crate::app::prompt::PromptPageId;
use crate::app::state::{AppState, LxEntry};
use crate::app::update::update_pane_agent;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

fn snapshot(kind: AgentKind, state: AgentState, title: Option<&str>) -> PaneAgentSnapshot {
    PaneAgentSnapshot {
        kind,
        state,
        title: title.map(str::to_string),
    }
}

fn custom(text: &str) -> AgentTitleOverride {
    AgentTitleOverride::custom(text)
}

fn bound(text: &str, item_id: i64, page_id: i64) -> AgentTitleOverride {
    AgentTitleOverride {
        text: text.to_string(),
        prompt: Some(AgentPromptRef {
            item_id,
            page_id: PromptPageId::Saved(page_id),
        }),
    }
}

fn active_lx_pane() -> Pane {
    let mut pane = Pane::new();
    pane.lx.chat.session_id = Some("session-1".to_string());
    pane.agent = Some(snapshot(AgentKind::Lx, AgentState::Idle, None));
    pane
}

#[test]
fn pane_new_has_no_agent_title_overrides() {
    let pane = Pane::new();
    assert_eq!(pane.terminal_agent_title, None);
    assert_eq!(pane.agent_display_title(AgentKind::Lx), None);
}

#[test]
fn lx_session_title_is_not_used_without_override() {
    let mut pane = active_lx_pane();
    assert_eq!(pane.agent_display_title(AgentKind::Lx), None);

    pane.lx.chat.session_title = Some("Fix login bug".to_string());
    assert_eq!(
        pane.agent_display_title(AgentKind::Lx),
        None,
        "lx 会话标题不再作为侧栏标题来源"
    );
}

#[test]
fn lx_override_shows_custom_title_and_clear_removes_title() {
    let mut pane = active_lx_pane();
    pane.lx.chat.session_title = Some("Auto title".to_string());

    pane.set_agent_title_override(AgentKind::Lx, Some(custom("  Manual title  ")));
    assert_eq!(
        pane.agent_display_title(AgentKind::Lx),
        Some("Manual title"),
        "覆盖首尾空白被裁掉"
    );
    assert_eq!(
        pane.lx.chat.session_title.as_deref(),
        Some("Auto title"),
        "设置覆盖不得修改会话真实标题"
    );

    pane.set_agent_title_override(AgentKind::Lx, None);
    assert_eq!(
        pane.agent_display_title(AgentKind::Lx),
        None,
        "清除覆盖后不再回退会话标题"
    );

    pane.set_agent_title_override(AgentKind::Lx, Some(custom("Manual title")));
    pane.set_agent_title_override(AgentKind::Lx, Some(custom("   ")));
    assert_eq!(
        pane.agent_display_title(AgentKind::Lx),
        None,
        "空白覆盖按清除处理"
    );
}

#[test]
fn lx_override_write_requires_agent_snapshot_but_clear_is_unconditional() {
    let mut pane = Pane::new();
    pane.set_agent_title_override(AgentKind::Lx, Some(custom("No snapshot")));
    assert_eq!(pane.terminal_agent_title, None, "无 Agent 快照不得写入");

    pane.agent = Some(snapshot(AgentKind::Lx, AgentState::Idle, None));
    pane.set_agent_title_override(AgentKind::Lx, Some(custom("With snapshot")));
    assert_eq!(
        pane.agent_display_title(AgentKind::Lx),
        Some("With snapshot"),
        "有 Agent 快照时可写入标题"
    );

    pane.agent = None;
    pane.set_agent_title_override(AgentKind::Lx, None);
    assert_eq!(
        pane.terminal_agent_title, None,
        "条目消失后清除必须仍然生效"
    );
}

#[test]
fn terminal_override_clear_is_unconditional_on_kind_change() {
    let mut pane = Pane::new();
    pane.terminal_agent_title = Some((AgentKind::Claude, custom("Stale")));
    pane.agent = Some(snapshot(AgentKind::Codex, AgentState::Idle, None));

    pane.set_agent_title_override(AgentKind::Claude, None);
    assert_eq!(pane.terminal_agent_title, None);
}

#[test]
fn lx_override_keeps_prompt_binding() {
    let mut pane = active_lx_pane();
    pane.set_agent_title_override(AgentKind::Lx, Some(bound("Auth Flow", 7, 9)));

    let title = pane
        .agent_title_override(AgentKind::Lx)
        .expect("title override");
    assert_eq!(title.text, "Auth Flow");
    assert_eq!(
        title.prompt,
        Some(AgentPromptRef {
            item_id: 7,
            page_id: PromptPageId::Saved(9)
        })
    );
    assert_eq!(pane.agent_display_title(AgentKind::Lx), Some("Auth Flow"));
}

#[test]
fn lx_override_requires_agent_snapshot() {
    let mut pane = Pane::new();
    pane.lx.chat.session_title = Some("Auto title".to_string());

    pane.set_agent_title_override(AgentKind::Lx, Some(custom("Manual title")));

    assert_eq!(pane.terminal_agent_title, None);
    assert_eq!(pane.agent_display_title(AgentKind::Lx), None);
}

#[test]
fn terminal_snapshot_title_is_not_used_without_override() {
    let mut pane = Pane::new();

    assert_eq!(pane.agent_display_title(AgentKind::Claude), None);
    pane.agent = Some(snapshot(
        AgentKind::Claude,
        AgentState::Idle,
        Some("Refactor parser"),
    ));
    assert_eq!(
        pane.agent_display_title(AgentKind::Claude),
        None,
        "终端 OSC 标题不再作为侧栏标题来源"
    );
}

#[test]
fn terminal_override_only_applies_to_matching_kind() {
    let mut pane = Pane::new();
    pane.agent = Some(snapshot(
        AgentKind::Claude,
        AgentState::Idle,
        Some("Claude OSC"),
    ));

    pane.set_agent_title_override(AgentKind::Claude, Some(custom("Manual")));
    assert_eq!(pane.agent_display_title(AgentKind::Claude), Some("Manual"));
    assert_eq!(
        pane.agent_display_title(AgentKind::Codex),
        None,
        "没有对应快照时不得借用别的 Agent 覆盖"
    );
    assert_eq!(
        pane.terminal_agent_title,
        Some((AgentKind::Claude, custom("Manual")))
    );

    // 当前窗格是 Claude 时，写入 Codex 的覆盖无效。
    pane.set_agent_title_override(AgentKind::Codex, Some(custom("Wrong")));
    assert_eq!(
        pane.terminal_agent_title,
        Some((AgentKind::Claude, custom("Manual")))
    );

    // 覆盖按 AgentKind 存储：查询另一种 Agent 不借用 Claude 的覆盖。
    assert_eq!(pane.agent_display_title(AgentKind::Codex), None);
}

#[test]
fn update_pane_agent_clears_override_across_kind_change() {
    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    update_pane_agent(
        &mut state,
        pane_id,
        Some(snapshot(
            AgentKind::Claude,
            AgentState::Idle,
            Some("Claude OSC"),
        )),
    );
    state
        .pane_mut_anywhere(pane_id)
        .expect("pane")
        .set_agent_title_override(AgentKind::Claude, Some(custom("Manual")));

    assert!(update_pane_agent(
        &mut state,
        pane_id,
        Some(snapshot(
            AgentKind::Codex,
            AgentState::Idle,
            Some("Codex OSC"),
        )),
    ));

    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert_eq!(pane.terminal_agent_title, None);
    assert!(!pane.terminal_agent_exited);
}

#[test]
fn update_pane_agent_clears_override_and_session_on_exit_retaining_only_worktree() {
    use crate::app::state::{AgentSessionBinding, AgentWorktreeBinding};
    use std::path::PathBuf;

    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    update_pane_agent(
        &mut state,
        pane_id,
        Some(snapshot(
            AgentKind::Claude,
            AgentState::Idle,
            Some("Claude OSC"),
        )),
    );
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.set_agent_title_override(AgentKind::Claude, Some(custom("Manual")));
        pane.set_agent_session(
            AgentKind::Claude,
            Some(AgentSessionBinding {
                session_id: "ses_1".into(),
                title: Some("Session Title".into()),
                manual: false,
            }),
        );
    }

    assert!(update_pane_agent(&mut state, pane_id, None));

    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert_eq!(pane.terminal_agent_title, None);
    assert_eq!(pane.terminal_agent_session, None);
    assert!(!pane.terminal_agent_exited);
    assert_eq!(pane.retained_terminal_agent(), None);

    // 存在 worktree 绑定时仍保留 exited 占位，但 title 与 session 均已清空。
    let mut state2 = AppState::demo();
    let p2 = state2.active_tab().layout.focus();
    update_pane_agent(
        &mut state2,
        p2,
        Some(snapshot(AgentKind::Codex, AgentState::Working, None)),
    );
    {
        let pane = state2.pane_mut_anywhere(p2).expect("pane2");
        pane.set_agent_title_override(AgentKind::Codex, Some(custom("Drop Me")));
        pane.set_agent_worktree(
            AgentKind::Codex,
            Some(AgentWorktreeBinding {
                path: PathBuf::from("/tmp/wt-keep"),
                branch: Some("feat/keep".into()),
                manual: true,
            }),
        );
    }
    assert!(update_pane_agent(&mut state2, p2, None));
    let pane2 = state2.pane_anywhere(p2).expect("pane2");
    assert!(pane2.terminal_agent_title.is_none());
    assert!(pane2.terminal_agent_session.is_none());
    assert!(pane2.terminal_agent_command.is_none());
    assert!(pane2.terminal_agent_exited);
    assert_eq!(
        pane2.retained_terminal_agent(),
        Some((AgentKind::Codex, AgentState::Idle))
    );
}

#[test]
fn update_pane_agent_keeps_override_for_same_kind() {
    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    update_pane_agent(
        &mut state,
        pane_id,
        Some(snapshot(
            AgentKind::Claude,
            AgentState::Idle,
            Some("First OSC"),
        )),
    );
    state
        .pane_mut_anywhere(pane_id)
        .expect("pane")
        .set_agent_title_override(AgentKind::Claude, Some(custom("Manual")));

    assert!(update_pane_agent(
        &mut state,
        pane_id,
        Some(snapshot(
            AgentKind::Claude,
            AgentState::Working,
            Some("Second OSC"),
        )),
    ));

    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert_eq!(
        pane.terminal_agent_title,
        Some((AgentKind::Claude, custom("Manual")))
    );
    assert_eq!(pane.agent_display_title(AgentKind::Claude), Some("Manual"));
}

#[test]
fn reset_session_view_keeps_pane_agent_title() {
    let mut pane = active_lx_pane();
    pane.set_agent_title_override(AgentKind::Lx, Some(custom("Manual title")));

    pane.lx.chat.reset_session_view();

    assert_eq!(
        pane.agent_display_title(AgentKind::Lx),
        Some("Manual title"),
        "重置会话视图不得清除窗格级侧栏标题"
    );
    assert_eq!(pane.lx.entry, LxEntry::Native);
}

#[test]
fn exited_pane_with_bound_session_is_retained_and_accepts_title() {
    let mut pane = Pane::new();
    pane.agent = Some(snapshot(AgentKind::OpenCode, AgentState::Idle, None));
    pane.set_agent_session(
        AgentKind::OpenCode,
        Some(AgentSessionBinding {
            session_id: "ses_1".into(),
            title: Some("  Fix bug  ".into()),
            manual: true,
        }),
    );
    assert_eq!(pane.bound_session_id(AgentKind::OpenCode), Some("ses_1"));
    assert_eq!(
        pane.bound_session_title(AgentKind::OpenCode),
        Some("Fix bug")
    );
    assert_eq!(pane.bound_session(AgentKind::Claude), None);

    pane.agent = None;
    pane.terminal_agent_exited = true;
    assert_eq!(
        pane.retained_terminal_agent(),
        Some((AgentKind::OpenCode, AgentState::Idle))
    );
    assert!(pane.accepts_agent_title(AgentKind::OpenCode));
    assert!(!pane.accepts_agent_title(AgentKind::Claude));

    // 清空绑定后（无自定义标题），不再保留。
    pane.set_agent_session(AgentKind::OpenCode, None);
    assert_eq!(pane.retained_terminal_agent(), None);
}

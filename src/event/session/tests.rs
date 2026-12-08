use super::*;
use crate::app::state::Pane;
use crate::detect::{AgentKind, AgentState};

#[test]
fn polled_pane_snapshot_prefers_lx_osc_state_even_when_task_panel_hides_working_footer() {
    let mut pane = Pane::new();
    pane.terminal.feed(
        b"\x1b[?1049hProcesses \xc2\xb7 Agents \xc2\xb7 BTW\r\n[\xe2\x86\x91\xe2\x86\x93 select]  [^d stop]  [\xe2\x86\x90\xe2\x86\x92 tabs]  [esc back]\x1b]777;lx-state;working\x07",
    );

    // 仅看屏幕尾部抓屏会落回 Idle（因为打开了后台任务面板，底栏没有 Working...），
    // 但 OSC 777;lx-state;working 必须使 Lx 快照保持 Working。
    let snap = polled_pane_snapshot(&pane, "lxc").expect("lx snapshot");
    assert_eq!(snap.kind, AgentKind::Lx);
    assert_eq!(snap.state, AgentState::Working);

    // 非 Lx Agent（如 claude）不得采信 lx_agent_state。
    let claude_snap = polled_pane_snapshot(&pane, "claude").expect("claude snapshot");
    assert_eq!(claude_snap.kind, AgentKind::Claude);
    assert_eq!(claude_snap.state, AgentState::Idle);
}

#[test]
fn polled_pane_snapshot_falls_back_to_tail_scraping_without_osc_state() {
    let mut pane = Pane::new();
    pane.terminal.feed(b"\x1b[?1049hWorking...\r\n");
    let working = polled_pane_snapshot(&pane, "lx").expect("lx snapshot");
    assert_eq!(working.kind, AgentKind::Lx);
    assert_eq!(working.state, AgentState::Working);

    let mut idle_pane = Pane::new();
    idle_pane.terminal.feed(b"\x1b[?1049hAsk anything\r\n");
    let idle = polled_pane_snapshot(&idle_pane, "lx").expect("lx snapshot");
    assert_eq!(idle.kind, AgentKind::Lx);
    assert_eq!(idle.state, AgentState::Idle);
}

#[test]
fn should_poll_inactive_pane_keeps_blocked_and_live_recognized_panes_but_skips_plain_shell() {
    let mut pane = Pane::new();
    assert!(
        !should_poll_inactive_pane(&pane),
        "plain shell pane without agent or restore window must not be polled"
    );

    // 1. 恢复宽限期内的窗格保持轮询。
    pane.restoring_agent = Some((AgentKind::Lx, Instant::now() + Duration::from_secs(5)));
    assert!(should_poll_inactive_pane(&pane));
    pane.restoring_agent = None;
    assert!(!should_poll_inactive_pane(&pane));

    // 2. 已识别的 pane.agent（含 Working / Blocked / Idle）均需继续轮询，退出清空后停止轮询。
    for state in [AgentState::Working, AgentState::Blocked, AgentState::Idle] {
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state,
            title: None,
        });
        assert!(
            should_poll_inactive_pane(&pane),
            "inactive pane with agent state {state:?} must keep polling"
        );
    }
    pane.agent = None;
    assert!(!should_poll_inactive_pane(&pane));

    // 3. 经 OSC 777;lx-state 上报的 Working / Blocked / Idle 均保留轮询，直到收到 none 或退出备用屏。
    pane.terminal
        .feed(b"\x1b[?1049h\x1b]777;lx-state;working\x07");
    assert!(should_poll_inactive_pane(&pane));

    pane.terminal.feed(b"\x1b]777;lx-state;blocked\x07");
    assert!(should_poll_inactive_pane(&pane));

    pane.terminal.feed(b"\x1b]777;lx-state;idle\x07");
    assert!(should_poll_inactive_pane(&pane));

    pane.terminal.feed(b"\x1b]777;lx-state;none\x07");
    assert!(!should_poll_inactive_pane(&pane));

    pane.terminal.feed(b"\x1b]777;lx-state;blocked\x07");
    assert!(should_poll_inactive_pane(&pane));
    pane.terminal.feed(b"\x1b[?1049l");
    assert!(!should_poll_inactive_pane(&pane));
}

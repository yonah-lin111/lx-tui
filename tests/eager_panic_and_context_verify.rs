//! `fix-matcher-and-then-some-eager-panics` 全链路独立验证套件（V1–V8）。
//!
//! 本文件专门覆盖本分支 Phase 1–5 全部改动的跨模块边界与真实场景，
//! 与 `src/` 内既有单元测试保持用例隔离、不重复断言。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::{Direction, Rect};

use lx_tui::agent_session::AgentSessionSummary;
use lx_tui::agent_session::matcher::{PaneProbeInput, match_workspace_sessions};
use lx_tui::app::prompt::geometry::{
    prompt_body_rect, prompt_body_split, prompt_body_split_with_todo,
};
use lx_tui::app::prompt::{Prompt, PromptMode};
use lx_tui::app::state::AppState;
use lx_tui::chat::agent::AgentRole;
use lx_tui::chat::context::{AssemblyInput, assemble};
use lx_tui::chat::events::ModelItem;
use lx_tui::config::Config;
use lx_tui::db::Database;
use lx_tui::db::chat::{
    ChatPart, CwdSwitchCommit, CwdSwitchSource, ModelSnapshot, ReportPayload, ToolCallResult,
    TurnOutcome, Usage,
};
use lx_tui::detect::AgentKind;
use lx_tui::tiling::{PaneId, TileLayout};
use lx_tui::ui;
use lx_tui::ui::right_panel::prompt::geometry::{
    PromptToolbarButton, prompt_scrollbar_rect, prompt_toolbar_button_rect,
    prompt_tree_scrollbar_rect,
};

fn alloc_four_panes() -> [PaneId; 4] {
    let mut layout = TileLayout::new();
    let p0 = layout.focus();
    let p1 = layout.split_focused(Direction::Horizontal, 0.5);
    let p2 = layout.split_focused(Direction::Vertical, 0.5);
    let p3 = layout.split_focused(Direction::Horizontal, 0.5);
    [p0, p1, p2, p3]
}

fn probe(
    pane_id: PaneId,
    pid: u32,
    osc_title: Option<&str>,
    is_focused: bool,
    is_working: bool,
    current_session_id: Option<&str>,
    manual: bool,
) -> PaneProbeInput {
    PaneProbeInput {
        pane_id,
        kind: AgentKind::OpenCode,
        pid: Some(pid),
        argv: vec!["opencode".into()],
        osc_title: osc_title.map(str::to_string),
        osc_reset_to_default: false,
        is_focused,
        is_working,
        was_working_since_sync: false,
        current_session_id: current_session_id.map(str::to_string),
        current_title: if manual && current_session_id == Some("s-manual") {
            Some("Pinned".to_string())
        } else {
            osc_title
                .filter(|_| current_session_id.is_some())
                .map(|t| t.trim_start_matches("OC | ").to_string())
        },
        manual,
        consumed_argv_session: None,
    }
}

fn summary(id: &str, title: &str, ts: i64) -> AgentSessionSummary {
    AgentSessionSummary {
        id: id.into(),
        title: Some(title.into()),
        updated_at_ms: ts,
        viewed_at_ms: None,
    }
}

#[test]
fn verify_v1_matcher_multi_round_mixed_four_panes_never_panics() {
    let [p_manual, p_osc, p_idle_1, p_idle_2] = alloc_four_panes();
    let mut last_ts: Option<i64> = None;

    // 第 1 轮冷启动：仅建基线 Some(1000)，且 p_osc 走 Level 2 解析。
    let r1_sessions = vec![
        summary("s-manual", "Pinned", 900),
        summary("s-osc", "OSC Session", 1000),
    ];
    let r1_panes = vec![
        probe(p_manual, 1, None, false, false, Some("s-manual"), true),
        probe(
            p_osc,
            2,
            Some("OC | OSC Session"),
            false,
            false,
            None,
            false,
        ),
        probe(p_idle_1, 3, None, false, false, None, false),
        probe(p_idle_2, 4, None, false, false, None, false),
    ];
    let empty_claimed = HashSet::new();
    let u1 = match_workspace_sessions(
        &r1_panes,
        &r1_sessions,
        &HashMap::new(),
        &empty_claimed,
        &mut last_ts,
    );
    assert_eq!(u1.len(), 1);
    assert_eq!(u1[0].pane_id, p_osc);
    assert_eq!(last_ts, Some(1000));

    // 第 2 轮：新会话 s-new-1 活跃（ts=2000），两空闲窗格均 unfocused 且 not working（原必崩路径）。
    let mut r2_sessions = r1_sessions.clone();
    r2_sessions.push(summary("s-new-1", "Background Task", 2000));
    let r2_panes = vec![
        probe(p_manual, 1, None, true, false, Some("s-manual"), true),
        probe(
            p_osc,
            2,
            Some("OC | OSC Session"),
            false,
            false,
            Some("s-osc"),
            false,
        ),
        probe(p_idle_1, 3, None, false, false, None, false),
        probe(p_idle_2, 4, None, false, false, None, false),
    ];
    let u2 = match_workspace_sessions(
        &r2_panes,
        &r2_sessions,
        &HashMap::new(),
        &empty_claimed,
        &mut last_ts,
    );
    assert!(u2.is_empty());
    assert_eq!(last_ts, Some(2000));

    // 第 3 轮：新会话 s-new-2 活跃（ts=3000），两空闲窗格同时 working -> 并发歧义，冻结时间戳。
    let mut r3_sessions = r2_sessions.clone();
    r3_sessions.push(summary("s-new-2", "Concurrent Task", 3000));
    let r3_panes = vec![
        probe(p_manual, 1, None, false, false, Some("s-manual"), true),
        probe(
            p_osc,
            2,
            Some("OC | OSC Session"),
            false,
            false,
            Some("s-osc"),
            false,
        ),
        probe(p_idle_1, 3, None, false, true, None, false),
        probe(p_idle_2, 4, None, false, true, None, false),
    ];
    let u3 = match_workspace_sessions(
        &r3_panes,
        &r3_sessions,
        &HashMap::new(),
        &empty_claimed,
        &mut last_ts,
    );
    assert!(u3.is_empty());
    assert_eq!(last_ts, Some(2000), "双路 working 并发时不得吞掉时间戳");

    // 第 4 轮：仅 p_idle_1 仍在 working -> 立即把 s-new-2 归属给 p_idle_1。
    let r4_panes = vec![
        probe(p_manual, 1, None, false, false, Some("s-manual"), true),
        probe(
            p_osc,
            2,
            Some("OC | OSC Session"),
            false,
            false,
            Some("s-osc"),
            false,
        ),
        probe(p_idle_1, 3, None, false, true, None, false),
        probe(p_idle_2, 4, None, false, false, None, false),
    ];
    let u4 = match_workspace_sessions(
        &r4_panes,
        &r3_sessions,
        &HashMap::new(),
        &empty_claimed,
        &mut last_ts,
    );
    assert_eq!(u4.len(), 1);
    assert_eq!(u4[0].pane_id, p_idle_1);
    assert_eq!(u4[0].session_id.as_deref(), Some("s-new-2"));
    assert_eq!(last_ts, Some(3000));
}

#[test]
fn verify_v2_prompt_supple_body_nested_fenced_and_multibyte_boundaries() {
    let [id, _, _, _] = alloc_four_panes();

    // 1. 嵌套在 &&& 模板块内的空闭合 +++ 补充块（line 2）：不 panic 且返回 None。
    let mut nested_empty = Prompt::new(id);
    nested_empty.set_text(
        "&&& addTemplate --start\n{title: 模板}\n+++ supplement --start\n+++ supplement --end\n&&& addTemplate --end",
    );
    assert_eq!(nested_empty.supple_body_at_start(2), None);

    // 2. 含多字节中文/emoji 与代码围栏假结束标记的未闭合末行补充块：不 panic。
    let mut multibyte_tail = Prompt::new(id);
    multibyte_tail.set_text("说明 🚀中文\n```\n+++ supplement --end\n```\n+++ supplement --start");
    assert_eq!(multibyte_tail.supple_body_at_start(4), None);

    // 3. 含代码围栏假结束标记的正常闭合块：围栏内的 +++ 不提前闭合，返回完整多字节正文。
    let mut fenced_body = Prompt::new(id);
    fenced_body.set_text(
        "+++ supplement --start\n```md\n+++ supplement --end\n```\n正文🚀\n+++ supplement --end",
    );
    assert_eq!(
        fenced_body.supple_body_at_start(0).as_deref(),
        Some("```md\n+++ supplement --end\n```\n正文🚀")
    );

    // 4. 非补充块起始行返回 None。
    assert_eq!(fenced_body.supple_body_at_start(1), None);
}

#[test]
fn verify_v3_prompt_geometry_exhaustive_extreme_coordinate_sweep() {
    let coords = [0u16, 1, 7, u16::MAX - 2, u16::MAX];
    let buttons = [
        PromptToolbarButton::Mode,
        PromptToolbarButton::Recent,
        PromptToolbarButton::TempPrompt,
        PromptToolbarButton::Folders,
        PromptToolbarButton::Undo,
        PromptToolbarButton::Redo,
        PromptToolbarButton::Save,
    ];
    let modes = [PromptMode::Editor, PromptMode::Pages, PromptMode::Tree];

    for &x in &coords {
        for &y in &coords {
            for w in 0..=6u16 {
                for h in 0..=8u16 {
                    let panel = Rect::new(x, y, w, h);
                    let _ = prompt_body_rect(panel);
                    let _ = prompt_body_split(panel, true, 3);
                    for todo_collapsed in [false, true] {
                        let split = prompt_body_split_with_todo(panel, true, 3, 2, todo_collapsed);
                        if w < 4 {
                            assert!(split.main_scrollbar.is_none());
                            assert!(split.recent_scrollbar.is_none());
                            assert!(split.todo_scrollbar.is_none());
                        }
                    }
                    let sb = prompt_scrollbar_rect(panel);
                    let tsb = prompt_tree_scrollbar_rect(panel);
                    if w < 4 {
                        assert!(sb.is_none());
                        assert!(tsb.is_none());
                    }
                    for &mode in &modes {
                        for &btn in &buttons {
                            let _ = prompt_toolbar_button_rect(panel, btn, mode, Some("1/3"));
                            let _ = prompt_toolbar_button_rect(panel, btn, mode, None);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn verify_v4_ui_render_extreme_scroll_and_tiny_viewports_never_underflow() {
    let mut state = AppState::demo();
    let config = Config::default();
    let pane_id = state.active_tab().layout.focus();
    if let Some(pane) = state.pane_mut_anywhere(pane_id) {
        pane.lx.chat.history_scroll = usize::MAX;
    }

    for &(w, h) in &[(0u16, 0u16), (1, 1), (4, 3), (16, 5), (60, 12)] {
        if w == 0 || h == 0 {
            continue;
        }
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| ui::render(frame, &state, &config))
            .expect("render extreme viewport");
    }
}

#[test]
fn verify_v7_db_replay_heals_legacy_sess_18eccea8fc8da878_0_shape() {
    let db = Database::open_in_memory().expect("open in-memory db");
    let ws = PathBuf::from("/tmp/verify-sess-18eccea8");
    db.trust_workspace(&ws, "verify").expect("trust workspace");
    let model = ModelSnapshot {
        provider: "provider-alq374".into(),
        model: "cbcn/deepseek-v4.1-flash".into(),
        variant: Some("medium".into()),
    };

    // Turn 0
    let t0 = db
        .begin_turn(&ws, None, "这个项目是说什么的？", &model)
        .expect("turn 0");
    let sid = t0.session_id.clone();
    db.finish(
        &ws,
        &t0.assistant_message_id,
        &[ChatPart {
            position: 0,
            kind: "text".into(),
            content: "lx-tui 概览".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        }],
        &TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish t0");

    // 轮间手动 /cd（User 来源）
    db.record_cwd_switch(
        &ws,
        &CwdSwitchCommit {
            session_id: sid.clone(),
            from_cwd: "/tmp/verify-sess-18eccea8".into(),
            to_cwd: "/tmp/verify-sess-18eccea8/sub".into(),
            source: CwdSwitchSource::User,
            injected_prompt:
                "Working directory switched manually to /tmp/verify-sess-18eccea8/sub.".into(),
        },
    )
    .expect("manual user cd");

    // Turn 1：包含 write + auto-cd 工具卡 + 显式切回（并模拟历史库中残留非空 Tool 切换行）
    let t1 = db
        .begin_turn(&ws, Some(&sid), "在桌面测试全部工具", &model)
        .expect("turn 1");
    let ticket_write = db
        .begin_tool_call(
            &ws,
            &sid,
            &t1.assistant_message_id,
            "call_write_1",
            "write",
            r#"{"path":"/tmp/deleted-desktop/notes.md","content":"hi"}"#,
        )
        .expect("begin write");
    db.mark_tool_running(&ws, &ticket_write)
        .expect("running write");
    let ticket_auto = db
        .begin_tool_call(
            &ws,
            &sid,
            &t1.assistant_message_id,
            "auto-cd:call_write_1",
            "change_directory",
            r#"{"directory":"/tmp/deleted-desktop"}"#,
        )
        .expect("begin auto-cd");
    db.mark_tool_running(&ws, &ticket_auto)
        .expect("running auto-cd");
    db.finish_tool_call(
        &ws,
        &ticket_auto,
        &ToolCallResult::completed(Some(r#"{"changed":true}"#.into())),
    )
    .expect("finish auto-cd");
    db.finish_tool_call(
        &ws,
        &ticket_write,
        &ToolCallResult::completed(Some(r#"{"added":1}"#.into())),
    )
    .expect("finish write");

    // 刻意注入与 sess-18eccea8fc8da878-0 一致的历史遗留非空 Tool 行，再加一条切回空 Tool 行。
    db.record_cwd_switch(
        &ws,
        &CwdSwitchCommit {
            session_id: sid.clone(),
            from_cwd: "/tmp/verify-sess-18eccea8/sub".into(),
            to_cwd: "/tmp/deleted-desktop".into(),
            source: CwdSwitchSource::Tool,
            injected_prompt: "Automatically switched the session working directory to /tmp/deleted-desktop before running `write`.".into(),
        },
    )
    .expect("legacy auto-cd row");
    db.record_cwd_switch(
        &ws,
        &CwdSwitchCommit {
            session_id: sid.clone(),
            from_cwd: "/tmp/deleted-desktop".into(),
            to_cwd: "/tmp/verify-sess-18eccea8".into(),
            source: CwdSwitchSource::Tool,
            injected_prompt: String::new(),
        },
    )
    .expect("explicit tool cd back");

    db.finish(
        &ws,
        &t1.assistant_message_id,
        &[ChatPart {
            position: 3,
            kind: "text".into(),
            content: "已删除桌面测试目录并切回项目根".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        }],
        &TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish t1");

    let loaded = db
        .load_chat_session(&ws, &sid)
        .expect("load session")
        .expect("session exists");
    let switches = db.cwd_switches(&ws, &sid).expect("cwd switches");
    assert_eq!(switches.len(), 3);

    let assembly = assemble(&AssemblyInput {
        messages: &loaded,
        draft: "现在你的目录是什么？",
        draft_attachments: &[],
        model: &model,
        context_limit: Some(128_000),
        output_limit: Some(4096),
        variant_params: None,
        compact: None,
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &switches,
        hook_contexts: &[],
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });

    let serialized = format!("{:?}", assembly.request.items);
    assert!(
        serialized
            .contains("Working directory switched manually to /tmp/verify-sess-18eccea8/sub."),
        "手动 User /cd 必须按序保留"
    );
    assert!(
        !serialized.contains(
            "Automatically switched the session working directory to /tmp/deleted-desktop"
        ),
        "历史库遗留的非空 Tool AutoBeforeWrite 绝不得倒置重放: {serialized}"
    );
    assert!(
        !assembly.request.items.iter().any(|item| matches!(
            item,
            ModelItem::AssistantToolCall { call_id, .. } if call_id.starts_with("auto-cd:")
        )),
        "合成 auto-cd 工具卡不得伪造回放进模型上下文"
    );
}

#[test]
fn verify_v8_db_close_idle_subagent_subtree_cascade_dismisses_all_pending_reports() {
    let db = Database::open_in_memory().expect("open in-memory db");
    let ws = PathBuf::from("/tmp/verify-subagent-close");
    db.trust_workspace(&ws, "verify").expect("trust");
    let model = ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };

    let parent = db
        .begin_turn(&ws, None, "spawn two subagents", &model)
        .expect("parent turn");
    db.finish(
        &ws,
        &parent.assistant_message_id,
        &[],
        &TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish parent");

    let child_a = db
        .begin_subagent_turn(
            &ws,
            &parent.session_id,
            AgentRole::Explorer,
            "Read A",
            "read a",
            &model,
            None,
        )
        .expect("spawn child a");
    let child_b = db
        .begin_subagent_turn(
            &ws,
            &parent.session_id,
            AgentRole::Explorer,
            "Read B",
            "read b",
            &model,
            None,
        )
        .expect("spawn child b");

    for (child, body) in [(&child_a, "report A body"), (&child_b, "report B body")] {
        let payload = ReportPayload {
            title: "Read".into(),
            body: body.into(),
            files_changed: 0,
            changed_paths: Vec::new(),
            duration_ms: Some(150),
        };
        db.finish_subagent_turn(
            &ws,
            &child.agent_id,
            &child.child_assistant_id,
            &[],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
            Usage::default(),
            Default::default(),
            Some(&payload),
        )
        .expect("finish child");
    }

    assert_eq!(
        db.pending_reports(&ws, &parent.session_id)
            .expect("pending before")
            .len(),
        2
    );

    // 级联关闭两个子代理，模拟 close_agent 关闭子树。
    db.close_idle_subagent(&ws, &parent.session_id, &child_a.agent_id)
        .expect("close child a");
    db.close_idle_subagent(&ws, &parent.session_id, &child_b.agent_id)
        .expect("close child b");

    assert!(
        db.pending_reports(&ws, &parent.session_id)
            .expect("pending after")
            .is_empty(),
        "全部已关闭子代理的未投递报告必须清零"
    );

    // 通过公开 list_subagents 接口验证状态、已投递标记与 report_json 原文均符合预期。
    let listed = db
        .list_subagents(&ws, &parent.session_id)
        .expect("list subagents");
    assert_eq!(listed.len(), 2);
    for (agent_id, expected) in [
        (&child_a.agent_id, "report A body"),
        (&child_b.agent_id, "report B body"),
    ] {
        let rec = listed
            .iter()
            .find(|item| &item.agent_id == agent_id)
            .expect("subagent record");
        assert_eq!(rec.status, "cancelled");
        assert!(rec.report_delivered);
        assert!(
            rec.report_json
                .as_deref()
                .is_some_and(|json| json.contains(expected)),
            "历史报告正文必须保留供 UI 查看"
        );
    }
}

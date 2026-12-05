//! 本地流监听器的回环协议与鉴权边界测试。

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::spawn_stream_listener;

/// 向监听器发送一次 HTTP POST，返回完整响应文本。
async fn post(url: &str, path: &str, body: &str) -> std::io::Result<String> {
    let authority = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once('/').map(|(authority, _)| authority))
        .expect("http url with port");
    let mut stream = tokio::net::TcpStream::connect(authority).await?;
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {authority}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await?;
    let mut response = String::new();
    stream.read_to_string(&mut response).await?;
    Ok(response)
}

fn token_path(url: &str) -> String {
    let rest = url.strip_prefix("http://").expect("http url");
    let (_, path) = rest.split_once('/').expect("token path");
    format!("/{path}")
}

#[tokio::test]
async fn stream_listener_rejects_unknown_token_and_accepts_protocol_frames() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let url = spawn_stream_listener(tx).await.expect("listener url").0;
    let path = token_path(&url);

    let response = post(
        &url,
        "/wrong-token",
        "{\"event\":\"text\",\"delta\":\"injected\"}",
    )
    .await
    .expect("404 response");
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
    assert!(rx.try_recv().is_err(), "未知 token 不得注入事件");

    let response = post(
        &url,
        &path,
        "{\"event\":\"text\",\"delta\":\"hello\"}\n{\"event\":\"done\"}",
    )
    .await
    .expect("200 response");
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert_eq!(
        rx.recv().await.as_deref(),
        Some("{\"event\":\"text\",\"delta\":\"hello\"}")
    );
    assert_eq!(rx.recv().await.as_deref(), Some("{\"event\":\"done\"}"));
}

#[tokio::test]
async fn stream_listener_closes_oversized_body_without_emitting() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let url = spawn_stream_listener(tx).await.expect("listener url").0;
    let path = token_path(&url);
    let response = post(&url, &path, &"x".repeat(1024 * 1024 + 1))
        .await
        .unwrap_or_default();
    // 超限连接被直接关闭，不会回 200，也不产生事件。
    assert!(
        response.is_empty() || !response.starts_with("HTTP/1.1 200"),
        "{response}"
    );
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn pending_stop_blocks_wait_until_released_and_honors_cancel() {
    use crate::app::state::AiWebSite;
    use std::time::Duration;
    use tokio::sync::watch;

    // 1. 连续登记两次同站点动作凭据（不互相覆盖）：不同站点立即放行，同站点须等全部凭据释放。
    let guard1 = super::reserve_site_op(AiWebSite::Deepseek);
    let guard2 = super::reserve_site_op(AiWebSite::Deepseek);
    let (_other_cancel_tx, mut other_cancel_rx) = watch::channel(false);
    assert!(
        super::runner::wait_site_idle(AiWebSite::Gemini, &mut other_cancel_rx).await,
        "不同站点的动作不应阻塞 Gemini"
    );

    let (_cancel_tx, mut cancel_rx) = watch::channel(false);
    let waiter = tokio::spawn(async move {
        super::runner::wait_site_idle(AiWebSite::Deepseek, &mut cancel_rx).await
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!waiter.is_finished(), "仍有在途动作时应持续等待");
    drop(guard1);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        !waiter.is_finished(),
        "第一个凭据释放后第二个仍在途，不得提前放行"
    );
    drop(guard2);
    let waited = tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .expect("release timeout")
        .expect("join waiter");
    assert!(waited, "全部凭据释放后应返回 true 继续发送");

    // 2. 等待期间如果本轮请求被取消，必须立刻中断并返回 false。
    let _guard3 = super::reserve_site_op(AiWebSite::Grok);
    let (cancel_tx2, mut cancel_rx2) = watch::channel(false);
    let waiter2 = tokio::spawn(async move {
        super::runner::wait_site_idle(AiWebSite::Grok, &mut cancel_rx2).await
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!waiter2.is_finished());
    let _ = cancel_tx2.send(true);
    let cancelled = tokio::time::timeout(Duration::from_secs(1), waiter2)
        .await
        .expect("cancel timeout")
        .expect("join waiter2");
    assert!(!cancelled, "等待期间取消必须立即返回 false");
}

#[test]
fn deepseek_stop_and_rewind_driver_contracts() {
    use crate::app::state::AiWebSite;
    use crate::chat::web::{ScriptParams, script_source};

    let stop_src = script_source(
        AiWebSite::Deepseek,
        ScriptParams {
            action: "stop",
            ..Default::default()
        },
    );
    let stop_fn_start = stop_src
        .find("async function stopDeepSeekGeneration")
        .expect("stopDeepSeekGeneration helper");
    let stop_fn_end = stop_src[stop_fn_start..]
        .find("async function ensureDeepSeekIdle")
        .expect("end of stopDeepSeekGeneration");
    let stop_fn_body = &stop_src[stop_fn_start..stop_fn_start + stop_fn_end];
    assert!(
        !stop_fn_body.contains(".ds-button--primary:not(.ds-button--disabled)"),
        "DeepSeek stop 不得回退点击空闲态发送按钮"
    );
    assert!(stop_fn_body.contains("__reactProps"));

    let chat_src = script_source(
        AiWebSite::Deepseek,
        ScriptParams {
            action: "chat",
            prompt: Some("retry"),
            edit_user_index: Some(1),
            ..Default::default()
        },
    );
    assert!(chat_src.contains("await ensureDeepSeekIdle()"));
    assert!(chat_src.contains("await waitDeepSeekHistoryReady(EDIT_INDEX + 1)"));
    assert!(
        !chat_src.contains("DeepSeek /rewind target turn not found"),
        "DeepSeek missing_turn 必须回退普通发送，不再直接报错卡死"
    );
    assert!(
        !chat_src.contains("btns[1] || btns[btns.length - 1]"),
        "单按钮时不得误点 Copy 按钮"
    );
    assert!(chat_src.contains("if (KEEP_FILES.length > 0)"));
    assert!(chat_src.contains("runId = await installDeepSeekStreamCollector()"));
}

#[test]
fn all_web_drivers_ensure_idle_before_submit() {
    use crate::app::state::AiWebSite;
    use crate::chat::web::{ScriptParams, script_source};

    let gemini_src = script_source(
        AiWebSite::Gemini,
        ScriptParams {
            action: "chat",
            prompt: Some("retry"),
            edit_user_index: Some(0),
            ..Default::default()
        },
    );
    assert!(gemini_src.contains("await ensureGeminiIdle()"));
    assert!(gemini_src.contains("await waitGeminiHistoryReady(EDIT_INDEX + 1)"));
    assert!(gemini_src.contains("runId = await installGeminiStreamCollector(false, 0)"));
    assert!(gemini_src.contains("if (KEEP_FILES.length > 0)"));

    let grok_src = script_source(
        AiWebSite::Grok,
        ScriptParams {
            action: "chat",
            prompt: Some("retry"),
            ..Default::default()
        },
    );
    assert!(grok_src.contains("await stopGrokGeneration(2500)"));
    let idle_pos = grok_src
        .find("await ensureGrokIdle();")
        .expect("ensureGrokIdle");
    let history_pos = grok_src
        .find("await waitGrokHistoryReady();")
        .expect("waitGrokHistoryReady");
    assert!(
        idle_pos < history_pos,
        "Grok 必须在 waitGrokHistoryReady 之前先停稳"
    );
}

#[tokio::test]
async fn web_report_without_local_model_emits_no_model_error() {
    use crate::app::effects::Effect;
    use crate::app::state::{AiWebSite, AppState};
    use crate::chat::compact::WebReportTranscript;
    use crate::event::AppEvent;

    let mut state = AppState::demo();
    state.models = crate::app::state::ModelsSnapshot::default();
    let pane = state.active_pane_ids()[0];
    let mut streams = crate::event::chat::ChatStreams::default();
    let (tx, mut rx) = mpsc::unbounded_channel();

    let effect = Effect::GenerateWebReport {
        pane,
        operation_id: "web-report-1".into(),
        site: AiWebSite::Deepseek,
        session_title: Some("News".into()),
        note: String::new(),
        transcript: WebReportTranscript {
            transcript: "User:\nhi\n\nAssistant:\nhello\n\n".into(),
            start_sequence: 0,
            end_sequence: 1,
            message_count: 2,
            omitted_turns: 0,
        },
    };
    assert!(super::is_ai_web_effect(&state, &effect));
    assert!(super::apply_effect(&mut state, &mut streams, &tx, effect));

    match rx.recv().await {
        Some(AppEvent::AiWeb(super::AiWebEvent::ReportFinished {
            pane: got_pane,
            operation_id,
            result: Err(message),
        })) => {
            assert_eq!(got_pane, pane);
            assert_eq!(operation_id, "web-report-1");
            assert_eq!(message, crate::ui::text::LX_CHAT_NO_MODEL);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn handoff_file_round_trip_removes_consumed_file_and_cleans_stale_files() {
    use std::time::Duration;

    let dir = std::env::temp_dir().join(format!("lx-handoff-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");

    let stale = dir.join("web-report-stale.json");
    std::fs::write(&stale, "{}").expect("write stale");
    super::report::cleanup_stale_handoffs_in_dir(&dir, Duration::ZERO);
    assert!(!stale.exists(), "过期临时文件应被清理");

    let handoff = super::report::WebReportHandoff {
        entry: "hybrid".into(),
        source: "deepseek:ai-web-ds-1".into(),
        body: "Line 1\nLine 2".into(),
    };
    let written = super::report::write_handoff_file_in_dir(&dir, &handoff).expect("write handoff");
    assert!(written.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&written)
            .expect("meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "handoff 临时文件必须收紧为 0600");
    }

    let consumed = super::report::consume_web_report_handoff(&written).expect("consume");
    assert_eq!(consumed, handoff);
    assert!(!written.exists(), "消费后必须立即删除临时文件");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn launch_web_report_tab_creates_focused_tab_and_preserves_right_web_tab() {
    use crate::app::effects::Effect;
    use crate::app::state::{AppState, FocusedContainer, LxEntry, RightTab};

    let mut state = AppState::demo();
    crate::app::update::select_right_tab(&mut state, RightTab::Web);
    let initial_tabs = state.active_workspace().tabs.len();
    let web_id = state.right_web_id;

    let effect = Effect::LaunchWebReportTab {
        pane: web_id,
        workspace: 0,
        target_entry: LxEntry::Native,
        source: "gemini:ai-web-gm-9".into(),
        body: "Report body".into(),
    };
    assert!(super::is_ai_web_effect(&state, &effect));

    let (tx, _rx) = mpsc::unbounded_channel();
    let mut streams = crate::event::chat::ChatStreams::default();
    assert!(super::apply_effect(&mut state, &mut streams, &tx, effect));

    assert_eq!(state.active_workspace().tabs.len(), initial_tabs + 1);
    assert_eq!(state.focus(), FocusedContainer::Panes);
    assert_eq!(state.right_tab, RightTab::Web);
    let new_pane_id = state.active_tab().layout.focus();
    let new_pane = state.pane_anywhere(new_pane_id).expect("new pane");
    let persisted = new_pane
        .terminal_agent_command
        .as_deref()
        .expect("persisted cmd");
    let expected_cmd =
        crate::detect::resolve_builtin_lx_command().unwrap_or_else(|| "lxc".to_string());
    assert_eq!(persisted, expected_cmd);
    assert!(!persisted.contains("--report-file"), "{persisted}");

    let launch = new_pane
        .pending_launch
        .as_ref()
        .expect("pending launch")
        .command
        .as_str();
    assert!(
        launch.starts_with(&format!("{expected_cmd} --entry native --report-file ")),
        "{launch}"
    );
    assert!(launch.contains("--entry native"), "{launch}");
    assert!(launch.contains("--report-file "), "{launch}");

    // 清理测试写出的临时 handoff 文件
    if let Some((_, file_arg)) = launch.split_once("--report-file ") {
        let trimmed = file_arg.trim().trim_matches('\'').trim_matches('"');
        let _ = std::fs::remove_file(trimmed);
    }

    assert_eq!(
        state
            .right_web
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(crate::ui::text::detail::LX_REPORT_OPENED_TAB)
    );
}

#[tokio::test]
async fn web_report_effects_survive_persistence_pump_and_reach_chat_stream_pump() {
    use crate::app::actions::LxInput;
    use crate::app::effects::Effect;
    use crate::app::state::{
        AiWebSite, AppState, AssistantStepView, ChatMessageView, ChatPartView, FocusedContainer,
        LxEntry, PaneView, RightTab,
    };
    use crate::app::update::{apply_lx_input, on_web_report_finished, select_right_tab, try_send};
    use crate::chat::events::PartKind;
    use crate::db::service::Persistence;
    use crate::event::AppEvent;

    let sample_messages = |prefix: &str| {
        vec![
            ChatMessageView {
                id: format!("{prefix}-u1"),
                sequence: 0,
                kind: "chat".into(),
                role: "user".into(),
                status: "complete".into(),
                turn_index: 0,
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: "inspect issue".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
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
            },
            ChatMessageView {
                id: format!("{prefix}-a1"),
                sequence: 1,
                kind: "chat".into(),
                role: "assistant".into(),
                status: "complete".into(),
                turn_index: 0,
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: "root cause found".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
                model_label: Some("DeepSeek".into()),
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
            },
        ]
    };

    // 场景 A：主区 lx AI Web — 模拟真实事件循环先 persistence.pump 再 pump_chat_streams。
    let mut state = AppState::demo();
    state.models = crate::app::state::ModelsSnapshot::default();
    let pane = state.active_pane_ids()[0];
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.view = PaneView::Lx;
        target.lx.entry = LxEntry::AiWeb;
        target.lx.ai_web_site = AiWebSite::Deepseek;
        target.lx.chat.session_id = Some("ai-web-ds-e2e".into());
        target.lx.chat.messages = sample_messages("main");
        target.lx.input = "/report".into();
    }
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .web_report
            .is_some()
    );

    let mut persistence = Persistence::without_database();
    let mut streams = crate::event::chat::ChatStreams::default();
    let (tx, mut rx) = mpsc::unbounded_channel();

    persistence.pump(&mut state);
    crate::event::chat::pump_chat_streams(&mut state, &mut streams, &tx, &persistence);

    let report_event = tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            match rx.recv().await {
                Some(AppEvent::AiWeb(event)) => break event,
                Some(_) => continue,
                None => panic!("channel closed before AiWeb::ReportFinished"),
            }
        }
    })
    .await
    .expect("GenerateWebReport 被持久化泵吞掉或未触发 ReportFinished");
    assert!(super::handle_event(&mut state, report_event));
    let main_lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(main_lx.web_report.is_none(), "回投后必须解除 loading");
    assert_eq!(
        main_lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(crate::ui::text::LX_CHAT_NO_MODEL)
    );

    // 场景 B：右侧 Web Tab — LaunchWebReportTab 同样必须穿过 persistence.pump 到达 pump_chat_streams。
    let mut state = AppState::demo();
    let web_id = state.right_web_id;
    select_right_tab(&mut state, RightTab::Web);
    {
        let lx = &mut state.right_web.lx;
        lx.ai_web_site = AiWebSite::Gemini;
        lx.chat.session_id = Some("ai-web-gm-e2e".into());
        lx.chat.messages = sample_messages("right");
        lx.input = "/report handoff".into();
    }
    assert!(try_send(&mut state, web_id));
    apply_lx_input(&mut state, LxInput::Down); // Hybrid Agent
    apply_lx_input(&mut state, LxInput::Enter);
    let op_id = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::GenerateWebReport { operation_id, .. } => Some(operation_id.clone()),
            _ => None,
        })
        .expect("GenerateWebReport");
    state.effects.clear();
    assert!(on_web_report_finished(
        &mut state,
        web_id,
        &op_id,
        Ok("Summary for hybrid".into()),
    ));
    let initial_tabs = state.active_workspace().tabs.len();

    persistence.pump(&mut state);
    crate::event::chat::pump_chat_streams(&mut state, &mut streams, &tx, &persistence);

    struct HandoffCleanupGuard(Option<std::path::PathBuf>);
    impl Drop for HandoffCleanupGuard {
        fn drop(&mut self) {
            if let Some(path) = self.0.take() {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    assert_eq!(
        state.active_workspace().tabs.len(),
        initial_tabs + 1,
        "LaunchWebReportTab 必须穿过 persistence.pump 并新开目标终端 Tab"
    );
    assert_eq!(state.focus(), FocusedContainer::Panes);
    let new_pane_id = state.active_tab().layout.focus();
    let launch = state
        .pane_anywhere(new_pane_id)
        .expect("new pane")
        .pending_launch
        .as_ref()
        .expect("pending launch")
        .command
        .as_str();
    let _cleanup = HandoffCleanupGuard(launch.split_once("--report-file ").map(|(_, file_arg)| {
        std::path::PathBuf::from(file_arg.trim().trim_matches('\'').trim_matches('"'))
    }));
    assert!(launch.contains("--entry hybrid"), "{launch}");
    assert!(launch.contains("--report-file "), "{launch}");
    assert_eq!(state.right_web.lx.entry, LxEntry::AiWeb);
    assert_eq!(
        state.right_web.lx.chat.session_id.as_deref(),
        Some("ai-web-gm-e2e")
    );
    assert_eq!(state.right_web.lx.chat.messages.len(), 2);
    assert!(state.right_web.lx.input.is_empty());
    assert!(state.right_web.lx.web_report.is_none());
    assert_eq!(
        state
            .right_web
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(crate::ui::text::detail::LX_REPORT_OPENED_TAB)
    );
}

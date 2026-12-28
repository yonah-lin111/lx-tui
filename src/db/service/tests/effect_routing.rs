//! 持久化泵效应分流防回归测试：确保 AI Web `/report` 与外部模型切换效应不会被 `persistence.pump` 吞掉。

use super::tests::trusted_service;
use crate::app::effects::Effect;
use crate::app::state::{AiWebSite, LxEntry};
use crate::chat::compact::WebReportTranscript;

#[test]
fn persistence_pump_defers_web_report_effects_for_main_and_right_web_panes() {
    let (mut service, mut state, _cwd, _) = trusted_service("defer-web-report");
    let main_pane = state.active_pane_ids()[0];
    let right_web_pane = state.right_web_id;
    let transcript = WebReportTranscript {
        transcript: "User:\nhi\n\nAssistant:\nhello\n\n".into(),
        start_sequence: 0,
        end_sequence: 1,
        message_count: 2,
        omitted_turns: 0,
    };

    let main_generate = Effect::GenerateWebReport {
        pane: main_pane,
        operation_id: "web-report-main-1".into(),
        site: AiWebSite::Deepseek,
        session_title: Some("Main".into()),
        note: String::new(),
        transcript: transcript.clone(),
    };
    let right_generate = Effect::GenerateWebReport {
        pane: right_web_pane,
        operation_id: "web-report-right-1".into(),
        site: AiWebSite::Gemini,
        session_title: Some("Right".into()),
        note: "focus".into(),
        transcript,
    };
    let launch_native = Effect::LaunchWebReportTab {
        pane: right_web_pane,
        workspace: 0,
        target_entry: LxEntry::Native,
        source: "deepseek:ai-web-ds-1".into(),
        body: "Summary native".into(),
    };
    let launch_hybrid = Effect::LaunchWebReportTab {
        pane: right_web_pane,
        workspace: 0,
        target_entry: LxEntry::Hybrid,
        source: "gemini:ai-web-gm-2".into(),
        body: "Summary hybrid".into(),
    };

    let expected = vec![
        main_generate.clone(),
        right_generate.clone(),
        launch_native.clone(),
        launch_hybrid.clone(),
    ];
    state.effects.extend(expected.iter().cloned());

    service.pump(&mut state);

    assert_eq!(
        state.effects, expected,
        "GenerateWebReport 与 LaunchWebReportTab 必须留给事件层 pump_chat_streams，绝不能被持久化泵吞掉"
    );
}

#[test]
fn persistence_pump_defers_external_agent_model_effects() {
    let (mut service, mut state, _cwd, _) = trusted_service("defer-external-model");
    let pane = state.active_pane_ids()[0];
    let set_agent_model = Effect::SetExternalAgentModel {
        pane,
        session_id: "sess-1".into(),
        agent_id: "codex-1".into(),
        model: "gpt-5".into(),
    };
    let set_default_model = Effect::SetExternalDefaultModel {
        pane,
        provider: "codex".into(),
        model: "gpt-5".into(),
    };

    let expected = vec![set_agent_model, set_default_model];
    state.effects.extend(expected.iter().cloned());

    service.pump(&mut state);

    assert_eq!(
        state.effects, expected,
        "SetExternalAgentModel 与 SetExternalDefaultModel 必须留给事件层 pump_chat_streams"
    );
}

#[test]
fn effect_is_ai_web_matches_web_module_predicate() {
    use std::path::PathBuf;

    let (mut service, mut state, cwd, _) = trusted_service("is-ai-web-parity");
    let main_pane = state.active_pane_ids()[0];
    let web_pane = state.right_web_id;
    let unknown_pane = crate::tiling::PaneId::from_raw_for_test(999_999);
    let transcript = WebReportTranscript {
        transcript: "User:\nhi\n\nAssistant:\nhello\n\n".into(),
        start_sequence: 0,
        end_sequence: 1,
        message_count: 2,
        omitted_turns: 0,
    };

    let main_web_pane = state
        .active_tab_mut()
        .split_pane(main_pane, ratatui::layout::Direction::Horizontal)
        .expect("split");
    if let Some(target) = state.pane_mut_anywhere(main_web_pane) {
        target.lx.entry = LxEntry::AiWeb;
    }

    let cases = vec![
        (
            Effect::StartAiWebStream {
                key: crate::app::state::RequestKey {
                    pane: web_pane,
                    session: "ai-web-ds-1".into(),
                    generation: 1,
                },
                site: AiWebSite::Deepseek,
                model: "DeepSeek".into(),
                thinking: "off".into(),
                prompt: "hi".into(),
                files: Vec::new(),
                keep_files: Vec::new(),
                edit_user_index: None,
            },
            true,
        ),
        (
            Effect::ResetAiWebSession {
                site: AiWebSite::Deepseek,
            },
            true,
        ),
        (
            Effect::SaveAiWebPromptEnabled {
                site: AiWebSite::Gemini,
                enabled: false,
            },
            true,
        ),
        (
            Effect::GenerateWebReport {
                pane: web_pane,
                operation_id: "op-1".into(),
                site: AiWebSite::Deepseek,
                session_title: None,
                note: String::new(),
                transcript,
            },
            true,
        ),
        (
            Effect::LaunchWebReportTab {
                pane: web_pane,
                workspace: 0,
                target_entry: LxEntry::Native,
                source: "deepseek:ai-web-ds-1".into(),
                body: "body".into(),
            },
            true,
        ),
        (
            Effect::DownloadAiWebOriginalImage {
                pane: web_pane,
                session_id: "ai-web-gm-1".into(),
                attachment_id: "att-1".into(),
                site: AiWebSite::Gemini,
                original_url: "https://example.com/a.png".into(),
                fallback_url: "https://example.com/b.png".into(),
                file_stem: "img".into(),
            },
            true,
        ),
        (Effect::ListChatSessions { pane: web_pane }, true),
        (
            Effect::ListChatSessions {
                pane: main_web_pane,
            },
            true,
        ),
        (Effect::ListChatSessions { pane: main_pane }, false),
        (Effect::ListChatSessions { pane: unknown_pane }, false),
        (
            Effect::LoadChatSession {
                pane: web_pane,
                session_id: "ai-web-ds-1".into(),
                intent: crate::app::effects::LoadChatIntent::Open,
            },
            true,
        ),
        (
            Effect::LoadChatSession {
                pane: main_pane,
                session_id: "local-sess-1".into(),
                intent: crate::app::effects::LoadChatIntent::Open,
            },
            false,
        ),
        (
            Effect::RenameChatSession {
                workspace: cwd.clone(),
                session_id: "ai-web-grok-1".into(),
                title: "Renamed".into(),
            },
            true,
        ),
        (
            Effect::RenameChatSession {
                workspace: cwd.clone(),
                session_id: "local-sess-1".into(),
                title: "Renamed".into(),
            },
            false,
        ),
        (
            Effect::DeleteChatSession {
                workspace: cwd.clone(),
                session_id: "ai-web-1".into(),
            },
            true,
        ),
        (
            Effect::DeleteChatSession {
                workspace: cwd,
                session_id: "local-sess-1".into(),
            },
            false,
        ),
        (
            Effect::RevealInFileManager {
                path: PathBuf::from("/tmp/example"),
            },
            false,
        ),
    ];

    state.right_web.lx.entry = LxEntry::AiWeb;
    for (effect, expected) in cases {
        assert_eq!(
            effect.is_ai_web(&state),
            expected,
            "Effect::is_ai_web 与预期不符: {effect:?}"
        );
        assert_eq!(
            crate::event::chat::web::is_ai_web_effect(&state, &effect),
            expected,
            "web::is_ai_web_effect 与预期不符: {effect:?}"
        );
    }

    // 通用文件定位效应虽不属于 AI Web，仍必须由持久化泵放行给事件层。
    let reveal = Effect::RevealInFileManager {
        path: PathBuf::from("/tmp/example"),
    };
    state.effects.push(reveal.clone());
    service.pump(&mut state);
    assert_eq!(state.effects, vec![reveal]);
}

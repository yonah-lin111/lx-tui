//! 已发送 prompt 写入全局历史的测试：ack 成功才记录、失败不记录、
//! 发送后退出浏览态、重复发送去重置顶。

use super::*;

/// 发送并走完 DB ack（成功）。
///
/// 末尾把请求状态机复位为 Idle，模拟"上一轮已收流结束"，以便同状态连续发多轮。
fn send_and_commit(state: &mut AppState, draft: &str) {
    let pane = focus_pane(state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.request = RequestState::Idle;
        target.lx.input = draft.into();
    }
    assert!(try_send(state, pane), "发送受理");
    let generation = match &state.pane_anywhere(pane).unwrap().lx.chat.request {
        RequestState::Committing { generation, .. } => *generation,
        other => panic!("expected committing, got {other:?}"),
    };
    assert!(on_turn_committed(
        state,
        pane,
        generation,
        &committed("sess-1")
    ));
}

#[test]
fn commit_ack_records_prompt_into_global_history() {
    let mut state = ready_state("");
    send_and_commit(&mut state, "第一问");
    assert_eq!(
        state
            .prompt_history
            .entries()
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>(),
        vec!["第一问"],
        "ack 成功后写入全局历史"
    );
    // 同时入队持久化效应。
    let recorded = state
        .effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                crate::app::effects::Effect::RecordPromptHistory { .. }
            )
        })
        .count();
    assert_eq!(recorded, 1, "恰好一条持久化效应");
}

#[test]
fn commit_failure_does_not_record_history() {
    let mut state = ready_state("不会入库");
    let pane = focus_pane(&state);
    assert!(try_send(&mut state, pane));
    let generation = match &state.pane_anywhere(pane).unwrap().lx.chat.request {
        RequestState::Committing { generation, .. } => *generation,
        other => panic!("expected committing, got {other:?}"),
    };
    // DB ack 失败。
    assert!(on_turn_failed(&mut state, pane, generation));
    assert!(
        state.prompt_history.is_empty(),
        "提交失败不写入历史（草稿保留可重试）"
    );
}

#[test]
fn repeated_prompt_is_deduplicated_to_newest() {
    let mut state = ready_state("");
    send_and_commit(&mut state, "alpha");
    send_and_commit(&mut state, "beta");
    send_and_commit(&mut state, "alpha");
    assert_eq!(
        state
            .prompt_history
            .entries()
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha", "beta", "alpha"],
        "仅相邻去重，非相邻重复保留"
    );
}

#[test]
fn commit_ack_clears_history_browse() {
    let mut state = ready_state("");
    state.prompt_history.record("旧历史");
    let pane = focus_pane(&state);
    // 进入浏览态。
    crate::app::update::pane::apply_lx_input(&mut state, crate::app::actions::LxInput::Up);
    assert!(state.pane_anywhere(pane).unwrap().lx.history_browsing());
    // 浏览到历史文本后直接发送（模拟用户从历史里重发）。
    try_send(&mut state, pane);
    let generation = match &state.pane_anywhere(pane).unwrap().lx.chat.request {
        RequestState::Committing { generation, .. } => *generation,
        other => panic!("expected committing, got {other:?}"),
    };
    assert!(on_turn_committed(
        &mut state,
        pane,
        generation,
        &committed("sess-2")
    ));
    assert!(
        !state.pane_anywhere(pane).unwrap().lx.history_browsing(),
        "发送成功后退出浏览态，下一次 `↑` 从最新一条开始"
    );
}

#[test]
fn oversized_prompt_is_sent_but_not_recorded() {
    let mut state = ready_state("");
    let oversized = "x".repeat(crate::app::state::PROMPT_HISTORY_MAX_BYTES + 1);
    send_and_commit(&mut state, &oversized);
    assert!(
        state.prompt_history.is_empty(),
        "超长 prompt 仍可发送，但不写入历史"
    );
}

#[test]
fn at_mention_attachments_are_recorded_and_recallable_while_pasted_images_are_skipped() {
    use crate::db::chat::{MessageAttachmentKind, MessageAttachmentMeta};

    let mut state = ready_state("");
    let pane = focus_pane(&state);

    // 1. 包含 `@[refer-external]` / `@AGENTS.md` 等正文内联引用附件的消息应正常写入 prompt_history。
    let mention_draft = "@[refer-external](opencode:google/gemini-4-neon#high) inspect @AGENTS.md";
    state.pane_mut_anywhere(pane).unwrap().lx.input = mention_draft.into();
    assert!(try_send(&mut state, pane));
    let generation = match &state.pane_anywhere(pane).unwrap().lx.chat.request {
        RequestState::Committing { generation, .. } => *generation,
        other => panic!("expected committing, got {other:?}"),
    };
    let mut ack = committed("sess-mention");
    ack.attachments = vec![
        MessageAttachmentMeta {
            id: "att-ext".into(),
            position: 0,
            kind: MessageAttachmentKind::External,
            label: "opencode:google/gemini-4-neon#high".into(),
            marker_start: Some(0),
            marker_end: Some(53),
            source_path: None,
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentMeta {
            id: "att-file".into(),
            position: 1,
            kind: MessageAttachmentKind::File,
            label: "AGENTS.md".into(),
            marker_start: Some(62),
            marker_end: Some(72),
            source_path: Some("AGENTS.md".into()),
            mime: None,
            width: None,
            height: None,
        },
    ];
    assert!(on_turn_committed(&mut state, pane, generation, &ack));
    assert_eq!(
        state
            .prompt_history
            .entries()
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>(),
        vec![mention_draft]
    );

    // 空输入框按 `↑` 召回刚才带 `@` 提及的提示词，再按 `↓` 恢复空草稿。
    crate::app::update::pane::apply_lx_input(&mut state, crate::app::actions::LxInput::Up);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.input, mention_draft);
    // 先把光标移至文末再按 `↓` 退回空草稿（对齐 opencode 文首↑/文末↓规则）。
    crate::app::update::pane::apply_lx_input(&mut state, crate::app::actions::LxInput::End);
    crate::app::update::pane::apply_lx_input(&mut state, crate::app::actions::LxInput::Down);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.input, "");

    // 2. 剪贴板直接粘贴的图片（marker_start == None）仍不写入纯文本 prompt_history。
    state.pane_mut_anywhere(pane).unwrap().lx.chat.request = RequestState::Idle;
    state.pane_mut_anywhere(pane).unwrap().lx.input = "看这张图".into();
    assert!(try_send(&mut state, pane));
    let gen2 = match &state.pane_anywhere(pane).unwrap().lx.chat.request {
        RequestState::Committing { generation, .. } => *generation,
        other => panic!("expected committing, got {other:?}"),
    };
    let mut pasted_ack = committed("sess-mention");
    pasted_ack.attachments = vec![MessageAttachmentMeta {
        id: "att-img".into(),
        position: 0,
        kind: MessageAttachmentKind::Image,
        label: "paste.png".into(),
        marker_start: None,
        marker_end: None,
        source_path: Some("/tmp/paste.png".into()),
        mime: Some("image/png".into()),
        width: Some(100),
        height: Some(100),
    }];
    assert!(on_turn_committed(&mut state, pane, gen2, &pasted_ack));
    assert_eq!(
        state
            .prompt_history
            .entries()
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>(),
        vec![mention_draft],
        "剪贴板粘贴图片轮次不得写入纯文本历史"
    );
}

#[test]
fn ctrl_c_retains_long_draft_and_rich_content_in_history() {
    use crate::app::actions::LxInput;
    use crate::app::effects::Effect;
    use crate::app::markdown::TrackedSpanKind;
    use crate::app::update::pane::apply_lx_input;

    let mut state = ready_state("");
    let pane = focus_pane(&state);

    // 1. 短纯文本（< 20 字符）：Ctrl+C 清空，不写入历史。
    state.pane_mut_anywhere(pane).unwrap().lx.input = "short draft".into();
    apply_lx_input(&mut state, LxInput::Clear);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.input, "");
    assert!(state.prompt_history.is_empty());

    // 2. 长纯文本（>= 20 字符）：Ctrl+C 清空前自动写入历史并派发落库 Effect。
    let long_draft = "12345678901234567890";
    state.pane_mut_anywhere(pane).unwrap().lx.input = long_draft.into();
    apply_lx_input(&mut state, LxInput::Clear);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.input, "");
    assert_eq!(state.prompt_history.len(), 1);
    assert_eq!(
        state.prompt_history.get(0).map(|e| e.text.as_str()),
        Some(long_draft)
    );
    assert!(
        state.effects.iter().any(
            |e| matches!(e, Effect::RecordPromptHistory { entry } if entry.text == long_draft)
        )
    );

    // 3. 短文本但含 TrackedSpans：Ctrl+C 保留并随 ↑ 完整恢复 TrackedSpans。
    state.effects.clear();
    {
        let lx = &mut state.pane_mut_anywhere(pane).unwrap().lx;
        lx.input = "@src/main.rs".into();
        lx.cursor = lx.input.len();
        lx.tracked_spans_mut()
            .insert(0..12, TrackedSpanKind::FileMention, "@src/main.rs");
    }
    apply_lx_input(&mut state, LxInput::Clear);
    assert_eq!(state.prompt_history.len(), 2);
    apply_lx_input(&mut state, LxInput::Up);
    let lx = &state.pane_anywhere(pane).unwrap().lx;
    assert_eq!(lx.input, "@src/main.rs");
    assert_eq!(lx.tracked_spans().as_slice().len(), 1);
    assert_eq!(lx.tracked_spans().as_slice()[0].range, 0..12);

    // 4. 短文本但含折叠粘贴芯片：Ctrl+C 同样保留。
    let folded = crate::app::paste::encode_pasted_text("line1\nline2");
    state.pane_mut_anywhere(pane).unwrap().lx.input = folded.clone();
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .tracked_spans_mut()
        .clear();
    apply_lx_input(&mut state, LxInput::Clear);
    assert_eq!(
        state
            .prompt_history
            .entries()
            .last()
            .map(|e| e.text.as_str()),
        Some(folded.as_str())
    );
}

#[test]
fn send_message_snaps_follow_bottom_on_commit_daemon_and_steer() {
    use crate::app::effects::Effect;
    use crate::app::state::RequestKey;
    use crate::daemon::DaemonClientEvent;

    // 1. try_send 进入 Committing 时立即恢复 follow_bottom 并清 jump_bottom_hover。
    let mut state = ready_state("hello bottom");
    let pane = focus_pane(&state);
    {
        let chat = &mut state.pane_mut_anywhere(pane).unwrap().lx.chat;
        chat.follow_bottom = false;
        chat.jump_bottom_hover = true;
    }
    assert!(try_send(&mut state, pane));
    {
        let chat = &state.pane_anywhere(pane).unwrap().lx.chat;
        assert!(chat.follow_bottom, "进入 Committing 立即滚到底部");
        assert!(!chat.jump_bottom_hover);
    }

    // 2. 共享 Daemon TurnSubmitted（promoting_steers == 0）：
    //    用户在提交后、ACK 前主动上翻阅读时，ACK 保留用户的离底意图，同时照常清草稿、记录历史并退浏览态。
    let generation = match &state.pane_anywhere(pane).unwrap().lx.chat.request {
        RequestState::Committing { generation, .. } => *generation,
        other => panic!("expected committing, got {other:?}"),
    };
    {
        let lx = &mut state.pane_mut_anywhere(pane).unwrap().lx;
        lx.chat.follow_bottom = false;
        lx.chat.jump_bottom_hover = true;
    }
    state.effects.clear();
    assert!(crate::app::update::chat::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::TurnSubmitted {
            pane,
            local_generation: generation,
            session_id: "sess-daemon".into(),
            daemon_generation: 7,
            user_message_id: "u-1".into(),
            user_text: "hello bottom".into(),
            user_attachments: Vec::new(),
            assistant_message_id: "a-1".into(),
            assistant_sequence: 1,
            title: "title".into(),
            record_history: true,
            turn_context: None,
            model_switch: None,
        },
    ));
    {
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert!(
            !lx.chat.follow_bottom,
            "等待 Daemon TurnSubmitted 期间用户已上翻，ACK 不得抢回视口"
        );
        assert_eq!(lx.input, "");
        assert!(!lx.history_browsing());
    }
    assert_eq!(
        state
            .prompt_history
            .entries()
            .last()
            .map(|e| e.text.as_str()),
        Some("hello bottom"),
        "Daemon TurnSubmitted 必须记录提示词历史"
    );
    assert!(state.effects.iter().any(
        |e| matches!(e, Effect::RecordPromptHistory { entry } if entry.text == "hello bottom")
    ));

    // 3. 流中 steer::try_submit：恢复 follow_bottom 并清 jump_bottom_hover。
    {
        let lx = &mut state.pane_mut_anywhere(pane).unwrap().lx;
        lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: "sess-daemon".into(),
                generation: 7,
            },
            assistant_id: "a-1".into(),
        };
        lx.chat.follow_bottom = false;
        lx.chat.jump_bottom_hover = true;
        lx.input = "steer follow bottom".into();
    }
    assert!(try_send(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert!(lx.chat.follow_bottom, "流中 steer 发送必须恢复跟底");
        assert!(!lx.chat.jump_bottom_hover);
        assert_eq!(lx.input, "");
    }

    // 4. Daemon TurnSubmitted 后台 promoting_steers > 0：不强行抢夺用户翻看历史的视口。
    {
        let lx = &mut state.pane_mut_anywhere(pane).unwrap().lx;
        lx.chat.request = RequestState::Committing {
            generation: 99,
            draft: "promoted".into(),
            record_history: true,
        };
        lx.chat.promoting_steers = 1;
        lx.chat.follow_bottom = false;
    }
    assert!(crate::app::update::chat::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::TurnSubmitted {
            pane,
            local_generation: 99,
            session_id: "sess-daemon".into(),
            daemon_generation: 8,
            user_message_id: "u-2".into(),
            user_text: "promoted".into(),
            user_attachments: Vec::new(),
            assistant_message_id: "a-2".into(),
            assistant_sequence: 3,
            title: "title".into(),
            record_history: true,
            turn_context: None,
            model_switch: None,
        },
    ));
    assert!(
        !state.pane_anywhere(pane).unwrap().lx.chat.follow_bottom,
        "后台队列提升不得抢夺用户阅读视口"
    );
}

#[test]
fn synthetic_report_turn_never_records_prompt_history_local_or_daemon() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    // 1. 本地 Committing(record_history = false) -> on_turn_committed 不写历史。
    {
        let lx = &mut state.pane_mut_anywhere(pane).unwrap().lx;
        lx.chat.request = RequestState::Committing {
            generation: 51,
            draft: "<preview-result call_id=\"c1\">done</preview-result>".into(),
            record_history: false,
        };
    }
    let committed_turn = committed("sess-synth");
    assert!(on_turn_committed(&mut state, pane, 51, &committed_turn));
    assert!(state.prompt_history.entries().is_empty());
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, crate::app::effects::Effect::RecordPromptHistory { .. })),
        "合成汇报轮不得触发 RecordPromptHistory"
    );

    // 2. Daemon TurnSubmitted(record_history = false) 在 SSE 已先进入 Streaming 时同样不得写历史。
    assert!(crate::app::update::chat::on_daemon_client_event(
        &mut state,
        crate::daemon::DaemonClientEvent::TurnSubmitted {
            pane,
            local_generation: 51,
            session_id: "sess-synth".into(),
            daemon_generation: 1,
            user_message_id: committed_turn.user_message_id.clone(),
            user_text: "normal text from synthetic turn".into(),
            user_attachments: Vec::new(),
            assistant_message_id: committed_turn.assistant_message_id.clone(),
            assistant_sequence: committed_turn.assistant_sequence,
            title: "title".into(),
            record_history: false,
            turn_context: None,
            model_switch: None,
        },
    ));
    assert!(state.prompt_history.entries().is_empty());
}

#[test]
fn prompt_history_filters_legacy_preview_and_background_results_but_keeps_html() {
    let mut history = crate::app::state::PromptHistory::new();
    history.replace_all(vec![
        crate::app::state::PromptHistoryEntry {
            text: "first user prompt".into(),
            spans: Default::default(),
        },
        crate::app::state::PromptHistoryEntry {
            text: "  <preview-result call_id=\"c1\">ans</preview-result>".into(),
            spans: Default::default(),
        },
        crate::app::state::PromptHistoryEntry {
            text: "\n<background-result kind=\"subagent\">ok</background-result>".into(),
            spans: Default::default(),
        },
        crate::app::state::PromptHistoryEntry {
            text: "<div class=\"app\">keep html</div>".into(),
            spans: Default::default(),
        },
    ]);
    let texts: Vec<&str> = history.entries().iter().map(|e| e.text.as_str()).collect();
    assert_eq!(
        texts,
        vec!["first user prompt", "<div class=\"app\">keep html</div>"]
    );
    assert!(!history.record("<preview-result>blocked</preview-result>"));
    assert!(!history.record("<background-result>blocked</background-result>"));
}

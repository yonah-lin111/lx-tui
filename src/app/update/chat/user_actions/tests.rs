//! `lx` 用户消息操作测试：芯片解码复制、可撤销回填、视图能力裁剪与从消息分叉。

use super::*;
use crate::app::effects::Effect;
use crate::app::paste::{FoldedKind, encode_pasted_kind};
use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, LxEntry, RequestState,
    StickyTargetSurface,
};
use crate::chat::events::PartKind;

fn user_msg(id: &str, content: &str) -> ChatMessageView {
    ChatMessageView {
        sequence: 1,
        id: id.into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: content.into(),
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
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: None,
    }
}

#[test]
fn copy_user_message_decodes_folded_pastes_and_emits_pane_clipboard_effect() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    let chip = encode_pasted_kind(FoldedKind::Code, "fn main() {\n    println!(\"hi\");\n}");
    let raw = format!("check @src/lib.rs\n{chip}");
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .push(user_msg("u1", &raw));

    assert!(copy_user_message(
        &mut state,
        pane,
        StickyTargetSurface::MainChat,
        "u1"
    ));
    assert_eq!(
        state.effects.pop(),
        Some(Effect::CopyToClipboard {
            text: "check @src/lib.rs\nfn main() {\n    println!(\"hi\");\n}".into(),
            anchor: Some(pane),
        })
    );
}

#[test]
fn edit_user_message_in_input_preserves_tags_and_is_single_step_undoable() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    let chip = encode_pasted_kind(FoldedKind::Text, "line1\nline2\nline3");
    let raw = format!("fix @src/main.rs {chip}");
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.replace_input("existing draft");
        lx.chat.messages.push(user_msg("u1", &raw));
    }

    assert!(edit_user_message_in_input(
        &mut state,
        pane,
        StickyTargetSurface::MainChat,
        "u1"
    ));
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.input, raw, "回填应保留芯片标签与 @ 引用原文");
        lx.undo();
        assert_eq!(
            lx.input, "existing draft",
            "单步 Undo 应完整恢复被覆盖的旧草稿"
        );
    }
}

#[test]
fn user_message_menu_commands_tailors_per_surface_and_web_mode() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.chat.session_id = Some("ses_1".into());
        lx.chat.messages.push(user_msg("u1", "hello"));
    }

    // 1. 主聊天本地会话：Copy / Edit in input / Fork from here
    assert_eq!(
        user_message_menu_commands(&state, pane, StickyTargetSurface::MainChat, "u1"),
        vec![
            MenuCommand::LxUserCopy,
            MenuCommand::LxUserEditInInput,
            MenuCommand::LxUserForkFromHere,
        ]
    );

    // 2. AI Web 模式：无 Fork from here
    state.pane_mut_anywhere(pane).expect("pane").lx.entry = LxEntry::AiWeb;
    assert_eq!(
        user_message_menu_commands(&state, pane, StickyTargetSurface::MainChat, "u1"),
        vec![MenuCommand::LxUserCopy, MenuCommand::LxUserEditInInput]
    );
}

#[test]
fn fork_from_message_dispatches_effect_when_idle_and_warns_when_busy() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.chat.session_id = Some("ses_1".into());
        lx.chat.messages.push(user_msg("u1", "hello"));
    }

    // 空闲时直接派发 ForkChatSession { before: Some("u1") }
    assert!(crate::app::update::chat::fork_from_message(
        &mut state,
        pane,
        "u1".into()
    ));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::ForkChatSession {
            pane: p,
            session_id,
            before: Some(before_id),
            ..
        } if *p == pane && session_id == "ses_1" && before_id == "u1"
    )));

    // 流式忙碌时拒绝分叉并在窗格内弹 Warning Toast
    state.effects.clear();
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request = RequestState::Streaming {
        key: crate::app::state::RequestKey {
            pane,
            session: "ses_1".into(),
            generation: 1,
        },
        assistant_id: "a1".into(),
    };
    assert!(crate::app::update::chat::fork_from_message(
        &mut state,
        pane,
        "u1".into()
    ));
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::ForkChatSession { .. })),
        "忙碌时不得派发分叉效应"
    );
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.toast.is_some(),
        "忙碌时应在当前 lx 窗格内弹出提示"
    );
}

/// U5 + U7 + U14：Build 交接消息菜单 Copy 只复制附言或默认短句（展开芯片、不含 XML）；
/// 保持 Edit in input / Fork 限制；撤销回填区分无附言 vs 用户手写 `Implement the plan.`。
#[test]
fn u5_u7_u14_build_approved_copy_edit_restrictions_and_rewind_fill() {
    use crate::app::state::RewindAction;
    use crate::chat::work_mode::{ReviewBody, ReviewedFile, build_approved_execution_prompt};

    let body = ReviewBody::Documents {
        files: vec![ReviewedFile {
            path: "docs/design.md".into(),
            sha256: "aaa".into(),
            bytes: 40,
        }],
    };
    let chip = encode_pasted_kind(FoldedKind::Text, "pasted detail");
    let with_note = build_approved_execution_prompt(
        "Plan A",
        &body,
        "12345678",
        Some(&format!("Focus tests {chip}")),
        false,
    );
    let without_note = build_approved_execution_prompt("Plan B", &body, "12345678", None, false);
    let manual_default = build_approved_execution_prompt(
        "Plan C",
        &body,
        "12345678",
        Some("Implement the plan."),
        false,
    );

    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.chat.session_id = Some("ses_build_copy".into());
        lx.chat.messages.push(user_msg("b1", &with_note));
        lx.chat.messages.push(user_msg("b2", &without_note));
    }

    // Copy 有附言：展开芯片且不含 XML。
    state.effects.clear();
    assert!(copy_user_message(
        &mut state,
        pane,
        StickyTargetSurface::MainChat,
        "b1"
    ));
    assert_eq!(
        state.effects.pop(),
        Some(Effect::CopyToClipboard {
            text: "Focus tests pasted detail".into(),
            anchor: Some(pane),
        })
    );

    // Copy 无附言：返回英文默认短句 `Implement the plan.`。
    state.effects.clear();
    assert!(copy_user_message(
        &mut state,
        pane,
        StickyTargetSurface::MainChat,
        "b2"
    ));
    assert_eq!(
        state.effects.pop(),
        Some(Effect::CopyToClipboard {
            text: "Implement the plan.".into(),
            anchor: Some(pane),
        })
    );

    // Edit in input 对合成 Build 交接保持禁用。
    assert!(!edit_user_message_in_input(
        &mut state,
        pane,
        StickyTargetSurface::MainChat,
        "b1"
    ));

    // U7 + U14: 撤销回填——无附言不填任何字；有手写 `Implement the plan.` 则回填真实附言。
    for (raw, expected_input) in [
        (&without_note, ""),
        (&manual_default, "Implement the plan."),
    ] {
        let mut s = AppState::demo_lx();
        let p = s.active_tab().layout.focus();
        {
            let lx = &mut s.pane_mut_anywhere(p).expect("pane").lx;
            lx.chat.session_id = Some("ses_rw".into());
            lx.clear();
            lx.rewind.executing = Some(crate::app::state::RewindExecution {
                operation_id: "op-rw".into(),
                action: RewindAction::DeleteOnly,
                target: crate::app::state::RewindTarget {
                    session_id: "ses_rw".into(),
                    user_message_id: "b-rw".into(),
                    expected_revision: 1,
                    pane: p,
                    input_at_open: String::new(),
                    user_text: raw.clone(),
                    kind: crate::app::state::RewindTargetKind::Turn,
                },
            });
        }
        assert!(crate::app::update::on_rewind_succeeded(
            &mut s,
            p,
            RewindAction::DeleteOnly,
            raw,
        ));
        assert_eq!(s.pane_anywhere(p).unwrap().lx.input, expected_input);
    }
}

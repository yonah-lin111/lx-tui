//! `@External` 二级模型选择器的按键闭环处理与切换/保存效应排空。

use crate::app::actions::LxInput;
use crate::app::overlay::TextInput;
use crate::app::state::{AppState, ExternalModelAction, Lx};
use crate::ui::text;

/// `@External` 二级模型/思考等级选择器打开时的按键闭环路由：
/// 所有 `LxInput` 均在面板内消费或吞掉，绝不泄漏到主草稿、`try_send` 或任务页。
pub(super) fn apply_external_model_input(lx: &mut Lx, command: LxInput) {
    match command {
        LxInput::Escape => {
            lx.close_external_models();
        }
        LxInput::Up if lx.mention().external_model_len() > 0 => {
            lx.mention_move(-1);
        }
        LxInput::Down if lx.mention().external_model_len() > 0 => {
            lx.mention_move(1);
        }
        LxInput::Tab | LxInput::Enter | LxInput::EnterFolder
            if lx.mention().external_model_len() > 0 =>
        {
            lx.mention_confirm();
        }
        LxInput::Char(ch) => {
            lx.mention_model_insert_char(ch);
        }
        LxInput::Backspace => {
            lx.mention_model_backspace();
        }
        LxInput::Delete => {
            lx.mention_model_delete();
        }
        LxInput::DeleteWordBackward => {
            lx.mention_model_delete_word_left();
        }
        LxInput::DeleteWordForward => {
            lx.mention_model_edit_filter(TextInput::delete_word_forward);
        }
        LxInput::DeleteToLineStart => {
            lx.mention_model_delete_to_line_start();
        }
        LxInput::DeleteToLineEnd => {
            lx.mention_model_edit_filter(TextInput::delete_to_line_end);
        }
        LxInput::Clear => {
            lx.mention_model_clear_filter();
        }
        LxInput::Left => {
            lx.mention_model_move_left();
        }
        LxInput::Right => {
            lx.mention_model_move_right();
        }
        LxInput::WordLeft => {
            lx.mention_model_move_word_left();
        }
        LxInput::WordRight => {
            lx.mention_model_move_word_right();
        }
        LxInput::Home | LxInput::LineStart | LxInput::DocStart => {
            lx.mention_model_move_home();
        }
        LxInput::End | LxInput::LineEnd | LxInput::DocEnd => {
            lx.mention_model_move_end();
        }
        LxInput::Undo => {
            lx.mention_model_undo();
        }
        LxInput::Redo => {
            lx.mention_model_redo();
        }
        _ => {}
    }
}

/// 排空当前焦点窗格 `@` External 二级模型选择产生的切换或默认模型保存请求。
pub(crate) fn drain_pending_external_model(state: &mut AppState) {
    let Some(pane) = state.active_lx_pane_id() else {
        return;
    };
    let Some(action) = state
        .pane_mut_anywhere(pane)
        .and_then(|pane| pane.lx.pending_external_model.take())
    else {
        return;
    };
    match action {
        ExternalModelAction::SwitchActiveRun { agent_id, model } => {
            let Some(session_id) = state
                .pane_anywhere(pane)
                .and_then(|pane| pane.lx.chat.session_id.clone())
            else {
                return;
            };
            state
                .effects
                .push(crate::app::effects::Effect::SetExternalAgentModel {
                    pane,
                    session_id,
                    agent_id,
                    model: model.clone(),
                });
            crate::app::update::show_lx_toast(
                state,
                pane,
                crate::app::toast::Toast::new(
                    crate::app::toast::ToastKind::Default,
                    text::agent::external_model_switching_toast(&model),
                    Some(pane),
                    std::time::Instant::now(),
                ),
            );
        }
        ExternalModelAction::SetCatalogDefault { provider, model } => {
            state
                .effects
                .push(crate::app::effects::Effect::SetExternalDefaultModel {
                    pane,
                    provider: provider.clone(),
                    model: model.clone(),
                });
            crate::app::update::show_lx_toast(
                state,
                pane,
                crate::app::toast::Toast::new(
                    crate::app::toast::ToastKind::Default,
                    text::agent::external_model_default_toast(&provider, &model),
                    Some(pane),
                    std::time::Instant::now(),
                ),
            );
        }
    }
}

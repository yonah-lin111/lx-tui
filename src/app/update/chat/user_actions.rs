//! `lx` 用户消息操作：`Copy`（解码折叠芯片）、`Edit in input`（单步可撤销回填）、
//! `Fork from here`（复用 `/fork`）以及按视图能力裁剪的 `Message Actions` 菜单。

use crate::app::effects::Effect;
use crate::app::overlay::{Menu, MenuCommand, Overlay, OverlayTarget};
use crate::app::state::{AppState, PaneView, StickyTargetSurface};
use crate::tiling::PaneId;

fn find_user_message<'a>(
    state: &'a AppState,
    pane: PaneId,
    surface: StickyTargetSurface,
    message_id: &str,
) -> Option<&'a crate::app::state::ChatMessageView> {
    let target = state.pane_anywhere(pane)?;
    if target.view != PaneView::Lx {
        return None;
    }
    let messages = match surface {
        StickyTargetSurface::MainChat => &target.lx.chat.messages,
        StickyTargetSurface::TaskAgents => {
            let page = target.lx.task.as_ref()?;
            let idx = page.detail_agent_index(&target.lx.agents)?;
            &target.lx.agents.runs.get(idx)?.chat.messages
        }
        StickyTargetSurface::TaskBtw => &target.lx.btw.active_thread()?.chat.messages,
        StickyTargetSurface::TaskExternal => {
            let page = target.lx.task.as_ref()?;
            let idx = page.detail_external_index(&target.lx.external_agents)?;
            &target.lx.external_agents.runs.get(idx)?.chat.messages
        }
    };
    messages
        .iter()
        .find(|message| message.id == message_id && message.role == "user")
}

/// 按视图归属查找目标用户消息的原始正文（保留 `<pasted-...>` 标签与 `@` 引用）。
pub fn user_message_raw_text(
    state: &AppState,
    pane: PaneId,
    surface: StickyTargetSurface,
    message_id: &str,
) -> Option<String> {
    find_user_message(state, pane, surface, message_id).map(|message| message.text())
}

fn user_message_can_edit(
    state: &AppState,
    pane: PaneId,
    surface: StickyTargetSurface,
    message_id: &str,
) -> bool {
    surface != StickyTargetSurface::TaskExternal
        && find_user_message(state, pane, surface, message_id).is_some_and(|message| {
            message.kind == "chat" && !message.is_build_approved() && !message.is_async_answer()
        })
}

/// 复制用户消息解码后的纯文本正文（把所有 `<pasted-...>` 芯片还原为原始正文），
/// Build 批准交接轮只复制上方展示的用户附言或默认动作短句，绝不复制内部 XML 信封。
/// 经 `Effect::CopyToClipboard` 落剪贴板并在当前 `lx` 窗格内弹 Toast。
pub fn copy_user_message(
    state: &mut AppState,
    pane: PaneId,
    surface: StickyTargetSurface,
    message_id: &str,
) -> bool {
    let Some(visible) = find_user_message(state, pane, surface, message_id)
        .map(crate::app::state::ChatMessageView::user_visible_text)
    else {
        return false;
    };
    let decoded = crate::app::paste::expand_pasted_text(&visible);
    if decoded.is_empty() {
        return false;
    }
    state.effects.push(Effect::CopyToClipboard {
        text: decoded,
        anchor: Some(pane),
    });
    true
}

/// 将用户消息原始文本（保留 `<pasted-...>` 芯片与 `@` 引用）可撤销地回填至当前视图输入框。
///
/// - 主聊天（Native / Hybrid / Automation / AI Web）：回填 `pane.lx.replace_input`；
/// - Subagent 详情：回填当前子 Agent 的 `composer.editor_mut().replace_input`；
/// - BTW 面板：回填当前 BTW 线程的 `composer.editor_mut().replace_input`；
/// - External 详情（只读无输入框）：返回 `false`。
pub fn edit_user_message_in_input(
    state: &mut AppState,
    pane: PaneId,
    surface: StickyTargetSurface,
    message_id: &str,
) -> bool {
    if !user_message_can_edit(state, pane, surface, message_id) {
        return false;
    }
    let Some(raw) = user_message_raw_text(state, pane, surface, message_id) else {
        return false;
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.view != PaneView::Lx {
        return false;
    }
    match surface {
        StickyTargetSurface::MainChat => {
            target.lx.replace_input(&raw);
        }
        StickyTargetSurface::TaskAgents => {
            let Some(agent_id) = target
                .lx
                .task
                .as_ref()
                .and_then(|page| page.detail_agent_index(&target.lx.agents))
                .and_then(|idx| target.lx.agents.runs.get(idx))
                .map(|run| run.agent_id.clone())
            else {
                return false;
            };
            target
                .lx
                .agents
                .ensure_composer(&agent_id)
                .editor_mut()
                .replace_input(&raw);
        }
        StickyTargetSurface::TaskBtw => {
            let Some(thread) = target.lx.btw.active_thread_mut() else {
                return false;
            };
            thread.composer.editor_mut().replace_input(&raw);
        }
        StickyTargetSurface::TaskExternal => return false,
    }
    crate::app::update::focus_pane(state, pane);
    true
}

/// 计算指定视图与用户消息可用的菜单命令列表（按视图能力自动裁剪）。
pub fn user_message_menu_commands(
    state: &AppState,
    pane: PaneId,
    surface: StickyTargetSurface,
    message_id: &str,
) -> Vec<MenuCommand> {
    if user_message_raw_text(state, pane, surface, message_id).is_none() {
        return Vec::new();
    }
    let mut commands = Vec::with_capacity(3);
    commands.push(MenuCommand::LxUserCopy);
    if user_message_can_edit(state, pane, surface, message_id) {
        commands.push(MenuCommand::LxUserEditInInput);
    }
    if surface == StickyTargetSurface::MainChat
        && super::fork::can_fork_message(state, pane, message_id)
    {
        commands.push(MenuCommand::LxUserForkFromHere);
    }
    commands
}

/// 打开用户消息 `Message Actions` 菜单（复用全局 `Overlay::Menu`）。
pub fn open_user_message_menu(
    state: &mut AppState,
    pane: PaneId,
    surface: StickyTargetSurface,
    message_id: String,
    anchor: (u16, u16),
) -> bool {
    let commands = user_message_menu_commands(state, pane, surface, &message_id);
    if commands.is_empty() {
        return false;
    }
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::LxUserMessage {
            pane,
            surface,
            message_id,
        },
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
    true
}

#[cfg(test)]
mod tests;

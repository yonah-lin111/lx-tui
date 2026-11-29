//! 最新轮次撤销的状态转换：双 Esc 待命、最新目标、四项面板、执行与回执。
//!
//! 这里只改纯状态并入队 `Effect`；文件/DB IO 全部由事件层执行。成功回执到达后才
//! 刷新历史与回填，绝不做 UI 乐观删除。

use std::time::Instant;

use crate::app::actions::LxInput;
use crate::app::effects::{Effect, RewindRequest};
use crate::app::state::{
    AppState, InputHintLevel, RequestState, RewindAction, RewindExecution, RewindPanel,
    RewindTarget, SnapshotState, lx::SlashPanel, lx::rewind::REWIND_ARM_WINDOW,
    lx::slash::PanelWindow,
};
use crate::db::chat::FileAvailability;
use crate::tiling::PaneId;
use crate::ui::text;

use super::{refresh_lx_status, show_lx_hint};

/// 面板之前的输入路由结果。
pub enum Route {
    /// 已消费该键，不再进入普通编辑/发送。
    Consumed,
    /// 不属于撤销；按原语义继续。
    Pass,
}

/// 处理可能有撤销语义的按键（在任务页之后、历史/面板之前调用）。
///
/// - 执行中吞掉全部输入；
/// - 动作面板由 `/` 面板路由接管（本函数 Pass，Esc 在面板分支单独处理）；
/// - 选中最新轮次时 Enter 开面板、Esc 取消、上下键不改目标；
/// - 空闲空输入的双 Esc：第一次待命、第二次选中最新轮次。
pub fn apply_input(state: &mut AppState, pane: PaneId, command: LxInput) -> Route {
    let Some(view_ok) = state
        .pane_anywhere(pane)
        .map(|target| target.view == crate::app::state::PaneView::Lx)
    else {
        return Route::Pass;
    };
    if !view_ok {
        return Route::Pass;
    }
    // 即便事件循环节拍尚未清除，超过 3 秒的待命也必须作废：本次 Esc 重新开始计时。
    let expired = state.pane_anywhere(pane).is_some_and(|target| {
        target
            .lx
            .rewind
            .armed_at
            .is_some_and(|at| at.elapsed() > REWIND_ARM_WINDOW)
    });
    if expired && let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.rewind.armed_at = None;
    }
    let Some(target) = state.pane_anywhere(pane) else {
        return Route::Pass;
    };
    if target.lx.rewind.is_executing() {
        return Route::Consumed;
    }
    if matches!(target.lx.slash, Some(SlashPanel::Rewind(_))) {
        // 面板上下/Enter/Esc 由 `/` 面板路由处理（见 `apply_slash_enter` 与 pane 分支）。
        return Route::Pass;
    }
    // 其它覆盖层同样优先消费 Esc：`/model`、`/resume` 打开时输入框为空，若放行到这里，
    // 关闭面板的 Esc 会被误算成撤销待命的第一下。
    if target.lx.slash.is_some()
        || target.lx.panel.is_some()
        || target.lx.mention_open()
        || target.lx.refer_active()
        || target.lx.paste_panel().is_some()
        || target.lx.text_paste_panel().is_some()
    {
        return Route::Pass;
    }
    if target.lx.rewind.selected.is_some() {
        match command {
            LxInput::Enter => {
                open_panel(state, pane);
                return Route::Consumed;
            }
            LxInput::Escape => {
                cancel_selection(state, pane);
                return Route::Consumed;
            }
            // 上下键不能选择更早轮次；思考档位快捷键在撤销选中态下不穿透；滚轮仍可浏览历史。
            LxInput::Up | LxInput::Down | LxInput::CycleThinking => return Route::Consumed,
            _ => {
                cancel_selection(state, pane);
                return Route::Pass;
            }
        }
    }
    if target.lx.rewind.armed_at.is_some() {
        if command == LxInput::Escape {
            if target.lx.entry == crate::app::state::LxEntry::Automation
                || target
                    .lx
                    .chat
                    .session_id
                    .as_deref()
                    .is_some_and(crate::app::state::is_openclaw_session)
            {
                if !super::openclaw::open_openclaw_rewind(state, pane)
                    && let Some(target) = state.pane_mut_anywhere(pane)
                {
                    target.lx.rewind.armed_at = None;
                }
                return Route::Consumed;
            }
            if target.lx.entry == crate::app::state::LxEntry::AiWeb
                || target
                    .lx
                    .chat
                    .session_id
                    .as_deref()
                    .is_some_and(super::web::is_ai_web_session)
            {
                super::web::rewind_ai_web(state, pane);
                return Route::Consumed;
            }
            if select_latest(state, pane).is_some() {
                return Route::Consumed;
            }
            // 目标已不可选（忙/会话变化）：作废旧待命，避免结束后误触发。
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.rewind.armed_at = None;
            }
            return Route::Pass;
        }
        // 任何其它输入都使待命失效，再按普通输入处理。
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.rewind.armed_at = None;
        }
        return Route::Pass;
    }
    if command == LxInput::Escape {
        return arm(state, pane).map_or(Route::Pass, |_| Route::Consumed);
    }
    Route::Pass
}

/// 空闲空输入第一次 Esc：只在可撤销时进入 3 秒待命。
fn arm(state: &mut AppState, pane: PaneId) -> Option<()> {
    let target = state.pane_anywhere(pane)?;
    if target.view != crate::app::state::PaneView::Lx {
        return None;
    }
    // 有主轮/subagent/shell/受管进程可停时，Esc 归停止面板，不做撤销待命。
    if crate::app::state::StopAvailability::from_lx(&target.lx).any() {
        return None;
    }
    // 忙时保留现有双 Esc 停止语义；草稿非空或根本没有聊天用户轮次时不进入撤销。
    //
    // 本地命令不占用 `RequestState`：命令在跑时仍是 `Idle`，且命令卡片 `role == "user"`。
    // 必须显式排除这两种情况，否则 Esc 会被这里抢走，停止待命（含空 shell 模式退出）
    // 永远收不到按键。
    if !matches!(target.lx.chat.request, RequestState::Idle)
        || (target.lx.entry.uses_local_chat() && target.lx.chat.pending_lazy_load)
        || target.lx.chat.loading_session
        || target.lx.shell_mode()
        || target.lx.chat.has_running_shell()
        || target.lx.compact.is_running()
        || target.lx.web_report.is_some()
        || !target.lx.input.trim().is_empty()
        || target.lx.chat.session_id.is_none()
        || (!target
            .lx
            .chat
            .messages
            .iter()
            .any(|message| message.role == "user" && !message.is_user_shell())
            && target.lx.compact.checkpoints.is_empty()
            && target.lx.model_switch.switches.is_empty()
            && target.lx.recap.entries.is_empty())
    {
        return None;
    }
    let target = state.pane_mut_anywhere(pane)?;
    target.lx.rewind.armed_at = Some(Instant::now());
    target.lx.chat.stop_armed_at = None;
    Some(())
}

/// 选中最新**可撤销操作**：用户轮次、compact、模型切换或 recap，按时间线取更晚者。
///
/// 四者共用同一 `sequence` 编号空间（recap 用挂接消息的 `end_sequence`）；先撤销
/// 最新事件，下一次 `/rewind` 才会轮到更早的条目。
pub fn select_latest(state: &mut AppState, pane: PaneId) -> Option<()> {
    let (session_id, kind) = {
        let target = state.pane_anywhere(pane)?;
        // 本地命令在途时拒绝：截断会删掉正在运行命令的记录，而进程仍在写文件。
        if !matches!(target.lx.chat.request, RequestState::Idle)
            || (target.lx.entry.uses_local_chat() && target.lx.chat.pending_lazy_load)
            || target.lx.chat.loading_session
            || target.lx.chat.has_running_shell()
            || target.lx.compact.is_running()
        {
            return None;
        }
        // 待命后可能经粘贴等非键盘路径写入草稿：选中时再复核一次空输入。
        if !target.lx.input.trim().is_empty() {
            return None;
        }
        let session_id = target.lx.chat.session_id.clone()?;
        let mut latest: Option<(i64, LatestKind)> = None;
        if let Some(message) = target
            .lx
            .chat
            .messages
            .iter()
            .rev()
            .find(|message| message.role == "user" && !message.is_user_shell())
        {
            consider_latest(&mut latest, message.sequence, LatestKind::Turn);
        }
        if let Some(checkpoint) = target
            .lx
            .compact
            .checkpoints
            .iter()
            .rev()
            .find(|checkpoint| checkpoint.active)
        {
            consider_latest(&mut latest, checkpoint.sequence, LatestKind::Compact);
        }
        if let Some(switch) = target.lx.model_switch.switches.last() {
            consider_latest(&mut latest, switch.sequence, LatestKind::ModelSwitch);
        }
        if let Some((_, recap)) = latest_recap(&target.lx.recap) {
            consider_latest(&mut latest, recap.end_sequence, LatestKind::Recap);
        }
        let kind = latest.map(|(_, kind)| kind)?;
        (session_id, kind)
    };
    // 开始撤销即取消在途 recap：避免回执在时间线被改动后重新挂回。
    let _ = super::recap::cancel_pending_recap(state, pane);
    match kind {
        LatestKind::Turn => select_turn(state, pane, &session_id),
        LatestKind::Compact => select_compact(state, pane, &session_id),
        LatestKind::ModelSwitch => select_model_switch(state, pane, &session_id),
        LatestKind::Recap => select_recap(state, pane, &session_id),
    }
}

/// 可撤销的最新时间线事件类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LatestKind {
    Turn,
    Compact,
    ModelSwitch,
    Recap,
}

fn consider_latest(best: &mut Option<(i64, LatestKind)>, sequence: i64, kind: LatestKind) {
    if best.as_ref().is_none_or(|(current, _)| sequence > *current) {
        *best = Some((sequence, kind));
    }
}

/// 最新一条 recap（按挂接消息的 sequence 排序）。
fn latest_recap(
    recap: &crate::app::state::lx::LxRecap,
) -> Option<(&String, &crate::app::state::lx::MessageRecapView)> {
    recap
        .entries
        .iter()
        .max_by_key(|(_, value)| value.end_sequence)
}

/// 选中最新用户轮次（文件 scope + 对话）。
fn select_turn(state: &mut AppState, pane: PaneId, session_id: &str) -> Option<()> {
    let target = state.pane_anywhere(pane)?;
    let message = target
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|message| message.role == "user" && !message.is_user_shell())?;
    let user_text = message
        .text_parts()
        .map(|part| part.content.as_str())
        .collect::<String>();
    let revision = target.lx.chat.revision;
    let input_at_open = target.lx.input.clone();
    let user_message_id = message.id.clone();
    let target = state.pane_mut_anywhere(pane)?;
    target.lx.rewind.armed_at = None;
    target.lx.rewind.snapshot = SnapshotState::Loading;
    target.lx.rewind.selected = Some(RewindTarget {
        session_id: session_id.to_string(),
        user_message_id: user_message_id.clone(),
        expected_revision: revision,
        pane,
        input_at_open,
        user_text,
        kind: crate::app::state::RewindTargetKind::Turn,
    });
    target.lx.rewind.panel = None;
    // 最新轮次在列表底部；先跟随底部，取得几何后再把目标滚到视口居中。
    target.lx.chat.follow_bottom = true;
    target.lx.rewind.center_target = Some(user_message_id.clone());
    state.effects.push(Effect::PrepareRewind {
        pane,
        session_id: session_id.to_string(),
        user_message_id,
    });
    Some(())
}

/// 选中最新模型切换条目（只回滚模型，不碰消息与文件）。
fn select_model_switch(state: &mut AppState, pane: PaneId, session_id: &str) -> Option<()> {
    let target = state.pane_anywhere(pane)?;
    let switch = target.lx.model_switch.switches.last()?;
    let switch_id = switch.id.clone();
    let revision = target.lx.chat.revision;
    let input_at_open = target.lx.input.clone();
    let target = state.pane_mut_anywhere(pane)?;
    target.lx.rewind.armed_at = None;
    target.lx.rewind.snapshot = SnapshotState::KnownEmpty;
    target.lx.rewind.selected = Some(RewindTarget {
        session_id: session_id.to_string(),
        user_message_id: switch_id.clone(),
        expected_revision: revision,
        pane,
        input_at_open,
        user_text: String::new(),
        kind: crate::app::state::RewindTargetKind::ModelSwitch,
    });
    target.lx.rewind.panel = None;
    target.lx.chat.follow_bottom = true;
    target.lx.rewind.center_target = Some(switch_id);
    Some(())
}

/// 选中最新 recap 条目（只删回顾，不碰消息与文件）。
fn select_recap(state: &mut AppState, pane: PaneId, session_id: &str) -> Option<()> {
    let target = state.pane_anywhere(pane)?;
    let (message_id, _) = latest_recap(&target.lx.recap)?;
    let message_id = message_id.clone();
    let revision = target.lx.chat.revision;
    let input_at_open = target.lx.input.clone();
    let target = state.pane_mut_anywhere(pane)?;
    target.lx.rewind.armed_at = None;
    target.lx.rewind.snapshot = SnapshotState::KnownEmpty;
    target.lx.rewind.selected = Some(RewindTarget {
        session_id: session_id.to_string(),
        user_message_id: message_id.clone(),
        expected_revision: revision,
        pane,
        input_at_open,
        user_text: String::new(),
        kind: crate::app::state::RewindTargetKind::Recap,
    });
    target.lx.rewind.panel = None;
    target.lx.chat.follow_bottom = true;
    target.lx.rewind.center_target = Some(message_id);
    Some(())
}

/// 选中最近的 compact 检查点：只冻结检查点 id 与 revision，不请求文件预检。
fn select_compact(state: &mut AppState, pane: PaneId, session_id: &str) -> Option<()> {
    let target = state.pane_anywhere(pane)?;
    // 自动压缩检查点不可撤销；只有最新 active 且为手动压缩时才作为目标。
    let checkpoint = target.lx.compact.rewindable()?.clone();
    let revision = target.lx.chat.revision;
    let input_at_open = target.lx.input.clone();
    let target = state.pane_mut_anywhere(pane)?;
    target.lx.rewind.armed_at = None;
    // compact 撤销不涉及文件：快照状态固定为“无文件动作可用”的已知空。
    target.lx.rewind.snapshot = SnapshotState::KnownEmpty;
    target.lx.rewind.selected = Some(RewindTarget {
        session_id: session_id.to_string(),
        user_message_id: checkpoint.id.clone(),
        expected_revision: revision,
        pane,
        input_at_open,
        user_text: String::new(),
        kind: crate::app::state::RewindTargetKind::Compact,
    });
    target.lx.rewind.panel = None;
    target.lx.chat.follow_bottom = true;
    target.lx.rewind.center_target = Some(checkpoint.id);
    Some(())
}

/// `/rewind` 命令采纳：选中最新轮次并直接打开动作面板（采纳 Enter 不执行）。
/// AI Web 模式无本地文件快照，直接一键撤回最新一轮并回填输入框。
pub fn open_from_command(state: &mut AppState, pane: PaneId) -> bool {
    // 撤销会改变时间线：取消在途 recap，避免回执挂到即将被删除的消息上。
    let _ = super::recap::cancel_pending_recap(state, pane);
    if state.pane_anywhere(pane).is_some_and(|target| {
        target.lx.entry == crate::app::state::LxEntry::Automation
            || target
                .lx
                .chat
                .session_id
                .as_deref()
                .is_some_and(crate::app::state::is_openclaw_session)
    }) {
        return super::openclaw::open_openclaw_rewind(state, pane);
    }
    if state.pane_anywhere(pane).is_some_and(|target| {
        target.lx.entry == crate::app::state::LxEntry::AiWeb
            || target
                .lx
                .chat
                .session_id
                .as_deref()
                .is_some_and(super::web::is_ai_web_session)
    }) {
        return super::web::rewind_ai_web(state, pane);
    }
    if select_latest(state, pane).is_none() {
        show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_REWIND_FAILED);
        return false;
    }
    open_panel(state, pane)
}

/// 选中态 Enter：打开动作面板（普通轮次四项；compact 只有恢复与取消）。
fn open_panel(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(selected) = target.lx.rewind.selected.as_ref() else {
        return false;
    };
    let panel = match selected.kind {
        crate::app::state::RewindTargetKind::Turn => RewindPanel::new(target.lx.rewind.snapshot),
        crate::app::state::RewindTargetKind::Compact => RewindPanel::for_compact(),
        crate::app::state::RewindTargetKind::ModelSwitch => RewindPanel::for_model_switch(),
        crate::app::state::RewindTargetKind::Recap => RewindPanel::for_recap(),
        // 报告只走详情 composer，主 `/rewind` 不会选中它。
        crate::app::state::RewindTargetKind::Report => return false,
    };
    target.lx.rewind.panel = Some(panel.clone());
    target.lx.slash = Some(SlashPanel::Rewind(Box::new(panel)));
    true
}

/// 面板 Esc：退回选中态（不取消目标）。
pub fn close_panel(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.rewind.executing.is_some() {
        return true;
    }
    target.lx.rewind.panel = None;
    if matches!(target.lx.slash, Some(SlashPanel::Rewind(_))) {
        target.lx.slash = None;
    }
    target.lx.rewind.selected.is_some()
}

/// 鼠标滚动历史时退出撤销高亮/面板（执行中不打断）。
///
/// 返回是否清除了撤销状态（调用方据此置脏并吞掉该滚轮事件）。
pub fn cancel_on_scroll(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.lx.rewind.is_executing() {
        return false;
    }
    let active = target.lx.rewind.selected.is_some()
        || target.lx.rewind.panel.is_some()
        || matches!(target.lx.slash, Some(SlashPanel::Rewind(_)));
    if !active {
        return false;
    }
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.rewind.clear();
    if matches!(target.lx.slash, Some(SlashPanel::Rewind(_))) {
        target.lx.slash = None;
    }
    true
}

/// 取消选择：清空 arm/selected/panel，恢复普通编辑。
pub fn cancel_selection(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.rewind.executing.is_some() {
        return true;
    }
    target.lx.rewind.clear();
    if matches!(target.lx.slash, Some(SlashPanel::Rewind(_))) {
        target.lx.slash = None;
    }
    true
}

/// 面板 Enter：执行高亮动作；Cancel 只关闭面板。
pub fn apply_enter(state: &mut AppState, pane: PaneId) -> bool {
    let (action, selected) = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        if target.lx.rewind.executing.is_some() {
            return true;
        }
        // 高亮/可用性以 `/` 面板为准（上下键与鼠标都只改那一份窗口状态）。
        let Some(SlashPanel::Rewind(panel)) = target.lx.slash.as_ref() else {
            return false;
        };
        let action = panel.active_action();
        if !panel.enabled(action) {
            // 含文件动作在快照不可用/未就绪时禁用：吞掉 Enter，不降级成删对话。
            return true;
        }
        if action == RewindAction::Cancel {
            cancel_selection(state, pane);
            return true;
        }
        let Some(selected) = target.lx.rewind.selected.clone() else {
            return true;
        };
        (action, selected)
    };
    if crate::app::state::is_openclaw_session(&selected.session_id) {
        return super::openclaw::confirm_openclaw_rewind(state, pane, &selected, action);
    }
    // 执行前最后一道本地预检：忙、后台任务、其他窗格在途都拒绝。
    if let Some(reason) = execute_blocker(state, pane, &selected) {
        show_lx_hint(state, pane, InputHintLevel::Warning, reason);
        return true;
    }
    match selected.kind {
        // compact 撤销只回退上下文指针：不建文件操作、不碰消息。
        crate::app::state::RewindTargetKind::Compact => {
            return apply_compact_enter(state, pane, &selected);
        }
        // 模型切换只回滚会话模型并删除时间线条目。
        crate::app::state::RewindTargetKind::ModelSwitch => {
            return apply_model_switch_enter(state, pane, &selected, action);
        }
        // recap 只删除回顾，不动消息与文件。
        crate::app::state::RewindTargetKind::Recap => {
            return apply_recap_enter(state, pane, &selected, action);
        }
        // 报告只走详情 composer，主 `/rewind` 不会选中它。
        crate::app::state::RewindTargetKind::Report => return false,
        crate::app::state::RewindTargetKind::Turn => {}
    }
    let operation_id = crate::db::new_external_id("rewind-op");
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.rewind.executing = Some(RewindExecution {
        operation_id: operation_id.clone(),
        action,
        target: selected.clone(),
    });
    target.lx.rewind.panel = None;
    target.lx.slash = None;
    state.effects.push(Effect::ExecuteRewind(RewindRequest {
        pane,
        session_id: selected.session_id.clone(),
        target_user_message_id: selected.user_message_id.clone(),
        expected_revision: selected.expected_revision,
        action,
        workspace,
        input_at_open: selected.input_at_open.clone(),
        user_text: selected.user_text.clone(),
        operation_id,
    }));
    true
}

/// compact 撤销执行：冻结检查点 id 与 revision，入队 `RevertCompact`。
fn apply_compact_enter(state: &mut AppState, pane: PaneId, selected: &RewindTarget) -> bool {
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let operation_id = crate::db::new_external_id("compact-rewind-op");
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.rewind.executing = Some(RewindExecution {
        operation_id: operation_id.clone(),
        action: RewindAction::RestoreCompact,
        target: selected.clone(),
    });
    target.lx.rewind.panel = None;
    target.lx.slash = None;
    state.effects.push(Effect::RevertCompact(
        crate::app::effects::CompactRevertRequest {
            pane,
            workspace,
            session_id: selected.session_id.clone(),
            checkpoint_id: selected.user_message_id.clone(),
            expected_revision: selected.expected_revision,
            operation_id,
        },
    ));
    true
}

/// 模型切换撤销执行：冻结切换 id 与 revision，入队 `RevertModelSwitch`。
fn apply_model_switch_enter(
    state: &mut AppState,
    pane: PaneId,
    selected: &RewindTarget,
    action: RewindAction,
) -> bool {
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let operation_id = crate::db::new_external_id("model-rewind-op");
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.rewind.executing = Some(RewindExecution {
        operation_id: operation_id.clone(),
        action,
        target: selected.clone(),
    });
    target.lx.rewind.panel = None;
    target.lx.slash = None;
    state.effects.push(Effect::RevertModelSwitch(
        crate::app::effects::ModelSwitchRevertRequest {
            pane,
            workspace,
            session_id: selected.session_id.clone(),
            switch_id: selected.user_message_id.clone(),
            expected_revision: selected.expected_revision,
            operation_id,
        },
    ));
    true
}

/// recap 撤销执行：冻结消息 id 与 revision，入队 `DeleteRecap`。
fn apply_recap_enter(
    state: &mut AppState,
    pane: PaneId,
    selected: &RewindTarget,
    action: RewindAction,
) -> bool {
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let operation_id = crate::db::new_external_id("recap-rewind-op");
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.rewind.executing = Some(RewindExecution {
        operation_id: operation_id.clone(),
        action,
        target: selected.clone(),
    });
    target.lx.rewind.panel = None;
    target.lx.slash = None;
    state.effects.push(Effect::DeleteRecap(
        crate::app::effects::RecapDeleteRequest {
            pane,
            workspace,
            session_id: selected.session_id.clone(),
            message_id: selected.user_message_id.clone(),
            expected_revision: selected.expected_revision,
            operation_id,
        },
    ));
    true
}

/// 执行前的本地预检：本会话无在途请求、无存活后台任务、其他窗格不忙。
fn execute_blocker(
    state: &AppState,
    pane: PaneId,
    selected: &RewindTarget,
) -> Option<&'static str> {
    let target = state.pane_anywhere(pane)?;
    if target.lx.background_tasks > 0 {
        return Some(text::LX_REWIND_BUSY);
    }
    // 压缩进行中同样不能撤销：检查点集合会在回执到达时整体替换。
    if !matches!(target.lx.chat.request, RequestState::Idle) || target.lx.compact.is_running() {
        return Some(text::LX_REWIND_SESSION_BUSY);
    }
    let other_busy = state.all_pane_ids().into_iter().any(|other| {
        other != pane
            && state.pane_anywhere(other).is_some_and(|other_pane| {
                other_pane.lx.chat.session_id.as_deref() == Some(selected.session_id.as_str())
                    && (other_pane.lx.chat.request.is_busy() || other_pane.lx.compact.is_running())
            })
    });
    other_busy.then_some(text::LX_REWIND_SESSION_BUSY)
}

/// PrepareRewind 回执：更新快照可用性与目标原文/revision。
pub fn on_prepared(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    user_message_id: &str,
    availability: &FileAvailability,
    revision: i64,
    user_text: &str,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(selected) = target.lx.rewind.selected.as_mut() else {
        return false;
    };
    if selected.session_id != session_id || selected.user_message_id != user_message_id {
        return false;
    }
    selected.user_text = user_text.to_string();
    selected.expected_revision = u64::try_from(revision).unwrap_or(0);
    let snapshot = SnapshotState::from_db(availability);
    target.lx.rewind.snapshot = snapshot;
    if let Some(panel) = target.lx.rewind.panel.as_mut() {
        panel.snapshot = snapshot;
    }
    if let Some(SlashPanel::Rewind(panel)) = target.lx.slash.as_mut() {
        panel.snapshot = snapshot;
    }
    true
}

/// 撤销成功后的历史重载：替换消息与独立提示，保留草稿；清掉被删轮次的交互状态。
pub fn on_session_reloaded(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    messages: &[crate::db::chat::ChatMessage],
    notices: &[crate::db::chat::NoticeRecord],
    revision: i64,
) -> bool {
    let models = state.models.clone();
    let project_root = state.chat_project_root_for_pane(pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.session_id.as_deref() != Some(session_id) {
        return false;
    }
    target.lx.chat.messages = messages
        .iter()
        .map(|message| super::view::view_message_of(message, &models))
        .collect();
    target.lx.chat.rebuild_steered_user_messages(messages);
    target.lx.set_project_root(project_root);
    target.lx.chat.notices = notices
        .iter()
        .map(crate::app::state::RewindNoticeView::from_record)
        .collect();
    target.lx.chat.revision = u64::try_from(revision).unwrap_or(0);
    target.lx.chat.thinking_toggled.clear();
    target.lx.chat.detail_expanded.clear();
    target.lx.chat.report_expand_steps.clear();
    target.lx.chat.selected_tool = None;
    target.lx.chat.selected_compact = None;
    target.lx.chat.hover = None;
    target.lx.chat.plan = None;
    target.lx.chat.follow_bottom = true;
    target.lx.chat.viewport_top = None;
    target.lx.chat.suppressed_prompt_header = None;
    target.lx.chat.turn_started_at_ms = None;
    target.lx.chat.turn_elapsed_ms = None;
    target.lx.chat.reset_loading_display();
    // 其他 pane 的旧选择/面板随被删轮次作废；发起 pane 的 executing 必须保留到回填。
    if target.lx.rewind.executing.is_none() {
        target.lx.clear_rewind();
    }
    // 用量按剩余消息与生效压缩边界重算，避免残留被删轮次或压缩前的高占用。
    let recent = messages.iter().rev().find(|message| {
        message.role == "assistant"
            && (message.input_tokens.is_some() || message.output_tokens.is_some())
    });
    target.lx.chat.last_tokens_model = recent.and_then(|message| {
        message
            .model_provider
            .as_deref()
            .zip(message.model_id.as_deref())
            .map(|(provider, model)| format!("{provider}/{model}"))
    });
    target.lx.chat.recompute_context_tokens(&target.lx.compact);
    // 计划从剩余消息的最后一条成功 update_plan 重建：revert_only 时对话未变，
    // 计划卡片与下一轮运行上下文都不能因重载而丢。
    let restored_messages = target.lx.chat.messages.clone();
    refresh_lx_status(state, pane);
    super::restore_plan(state, pane, &restored_messages);
    true
}

/// 执行失败/冲突：保留对话与草稿、清执行态、提示原因。
pub fn on_failed(state: &mut AppState, pane: PaneId, message: &str) {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return;
    };
    target.lx.rewind.clear();
    if matches!(target.lx.slash, Some(SlashPanel::Rewind(_))) {
        target.lx.slash = None;
    }
    show_lx_hint(state, pane, InputHintLevel::Error, message);
    refresh_lx_status(state, pane);
}

/// 执行成功：清除撤销状态；仅删对话时回填原文（草稿未被用户改过才回填）。
///
/// 历史与提示由事件层在回执前重载；这里只处理发起窗格的草稿。
pub fn on_succeeded(
    state: &mut AppState,
    pane: PaneId,
    action: RewindAction,
    user_text: &str,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let bound = target
        .lx
        .rewind
        .executing
        .as_ref()
        .is_some_and(|execution| {
            target.lx.chat.session_id.as_deref() == Some(execution.target.session_id.as_str())
        });
    let input_at_open = target
        .lx
        .rewind
        .executing
        .as_ref()
        .map(|execution| execution.target.input_at_open.clone());
    let unchanged = input_at_open.as_deref() == Some(target.lx.input.as_str());
    target.lx.rewind.clear();
    if matches!(target.lx.slash, Some(SlashPanel::Rewind(_))) {
        target.lx.slash = None;
    }
    if action.fills_draft() && unchanged && bound {
        target.lx.replace_input(user_text);
        target.lx.slash = None;
        target.lx.rewind.clear();
        target.lx.chat.stop_armed_at = None;
        return true;
    }
    refresh_lx_status(state, pane);
    true
}

/// 向上/向下移动面板高亮（循环）。
pub fn move_active(state: &mut AppState, pane: PaneId, delta: isize) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(SlashPanel::Rewind(panel)) = target.lx.slash.as_mut() else {
        return false;
    };
    let len = panel.len();
    panel.window.move_active(delta, len);
    let window = panel.window;
    if let Some(stored) = target.lx.rewind.panel.as_mut() {
        stored.window = window;
    }
    true
}

/// 鼠标悬停面板条目。
pub fn set_active(state: &mut AppState, pane: PaneId, index: usize) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(SlashPanel::Rewind(panel)) = target.lx.slash.as_mut() else {
        return false;
    };
    let len = panel.len();
    if index >= len || panel.window.active == index {
        return false;
    }
    panel.window.set_active(index);
    let window = panel.window;
    if let Some(stored) = target.lx.rewind.panel.as_mut() {
        stored.window = window;
    }
    true
}

/// 面板是否需要同时被画在 `/` 面板位置（状态侧只看 `lx.slash`）。
pub fn panel_open(state: &AppState, pane: PaneId) -> bool {
    state
        .pane_anywhere(pane)
        .is_some_and(|target| matches!(target.lx.slash, Some(SlashPanel::Rewind(_))))
}

/// 面板窗口（测试与渲染共用）。
pub fn window(state: &AppState, pane: PaneId) -> Option<PanelWindow> {
    match state.pane_anywhere(pane)?.lx.slash.as_ref()? {
        SlashPanel::Rewind(panel) => Some(panel.window),
        _ => None,
    }
}

/// 待命窗口是否已过期（显示层据此清提示）。
pub fn armed_expired(state: &AppState, pane: PaneId) -> bool {
    state.pane_anywhere(pane).is_some_and(|target| {
        target
            .lx
            .rewind
            .armed_at
            .is_some_and(|at| at.elapsed() > REWIND_ARM_WINDOW)
    })
}

/// 清空已过期的待命（事件循环节拍调用）。
///
/// 停止待命与 rewind 待命同一节拍失效：只有子 agent/后台任务在跑时
/// `advance_lx_loading` 才会推进，不能只靠流中分支清理，否则提示会永久留在输入框上方。
pub fn clear_expired_arms(state: &mut AppState) -> bool {
    let mut changed = false;
    for pane in state.all_lx_pane_ids() {
        if armed_expired(state, pane)
            && let Some(target) = state.pane_mut_anywhere(pane)
        {
            target.lx.rewind.armed_at = None;
            changed = true;
        }
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        if target
            .lx
            .chat
            .stop_armed_at
            .is_some_and(|at| at.elapsed() > super::STOP_ARM_WINDOW)
        {
            target.lx.chat.stop_armed_at = None;
            changed = true;
        }
        // 目标在面板打开期间自然结束：别留下一个按 Enter 只会提示 Nothing to stop 的旧面板。
        if matches!(target.lx.slash, Some(SlashPanel::Stop(_)))
            && !crate::app::state::StopAvailability::from_lx(&target.lx).any()
        {
            target.lx.slash = None;
            changed = true;
        }
    }
    changed
}

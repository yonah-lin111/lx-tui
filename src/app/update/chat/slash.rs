//! `/` 斜杠命令与二级面板（`/model`、`/resume`、`/fork`、`/rename`）的分派与状态更新。

use crate::app::state::lx::slash::{SlashCommand, SlashPanel};
use crate::app::state::{AppState, InputHintLevel, LxEntry, ModelPicker, ModelPickerStage};
use crate::tiling::PaneId;
use crate::ui::text;

use super::session::{new_session, rename_session, resume_session, show_lx_hint};

pub(super) use super::slash_model::variant_keys_for_pane;
pub use super::slash_model::{
    apply_models_changed, persist_default_model, remember_model_used, toggle_model_picker_favorite,
    toggle_model_picker_favorite_at,
};
use super::slash_model::{current_variant_index_for_pane, default_variant_index_for_pane};
pub(crate) use super::slash_model::{finish_model_selection, next_pane_sequence};

/// `/model` 打开模型面板（第一级）。
pub fn open_model_picker(state: &mut AppState, pane: PaneId) -> bool {
    let Some((is_lx, entry, ai_web_site, ai_web_config)) =
        state.pane_anywhere(pane).map(|target| {
            (
                target.view == crate::app::state::PaneView::Lx,
                target.lx.entry,
                target.lx.ai_web_site,
                target.lx.ai_web_config,
            )
        })
    else {
        return false;
    };
    if !is_lx {
        return false;
    }
    if entry == LxEntry::Automation {
        return super::openclaw::open_openclaw_model_picker(state, pane);
    }
    if entry == LxEntry::AiWeb {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        target.lx.slash = Some(SlashPanel::Model(Box::new(ModelPicker::for_ai_web(
            ai_web_site,
            ai_web_config,
        ))));
        return true;
    }
    // 当前生效的模型（行首 `❯` 标记 + 底色）；也是打开时的定位目标。
    //
    // 必须走 `effective_selection`：窗格级 `chat.selection` 只在本进程选过模型时才有值，
    // 重启后是 None，此时真正生效的是配置里的 `defaultModel`。只读 `chat.selection`
    // 会让"重启后打开面板看不到当前模型"——重启前选的模型明明还在生效。
    let effective = state.pane_anywhere(pane).and_then(|target| {
        target
            .lx
            .pending_model_switch()
            .map(|pending| pending.to_selection.clone())
            .or_else(|| target.lx.chat.effective_selection(&state.models))
    });
    let Some(picker) = ModelPicker::for_local(&state.models.settings, effective.as_ref()) else {
        show_lx_hint(state, pane, InputHintLevel::Error, text::LX_CHAT_NO_MODEL);
        return true;
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.slash = Some(SlashPanel::Model(Box::new(picker)));
    true
}

/// `/permission` 打开沙箱模式选择面板。
pub fn open_permission_picker(state: &mut AppState, pane: PaneId) -> bool {
    use crate::app::state::lx::slash::PermissionPicker;
    let global = state.sandbox.mode;
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let session = target
        .lx
        .pending_permission_mode()
        .or(target.lx.sandbox_mode);
    target.lx.slash = Some(SlashPanel::Permission(Box::new(PermissionPicker::new(
        global, session,
    ))));
    true
}

/// `/resume` 打开历史面板（事件层提供当前工作区分页列表）。
pub fn open_history(state: &mut AppState, pane: PaneId) -> bool {
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.entry == LxEntry::Automation)
    {
        return super::openclaw::open_openclaw_history(state, pane);
    }
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    // 列表由事件层按需加载（Effect::ListChatSessions）；先打开带 loading 标记的面板骨架。
    target.lx.slash = Some(SlashPanel::History(Box::new(
        crate::app::state::HistoryPanel {
            loading: true,
            ..Default::default()
        },
    )));
    state
        .effects
        .push(crate::app::effects::Effect::ListChatSessions { pane });
    true
}

/// `/` 面板确认（Enter / 鼠标点击）：按当前视图与高亮项推进。
///
/// - 命令候选 → 消费命令文本并执行（`/model`、`/resume`、`/new`）。
/// - `/model` 第一级 → 有 variants 进入第二级，否则直接完成。
/// - `/model` 第二级 → 以高亮 variant 完成选择（真正写入下一轮选择）。
/// - `/resume` → 打开高亮会话。
pub fn apply_slash_enter(state: &mut AppState, pane: PaneId) -> bool {
    apply_slash_confirm(state, pane, false)
}

/// `/` 面板 `Tab` 采纳：与 `Enter` 语义一致，但 `/cd` 在无匹配占位行不提交未输完路径。
pub(crate) fn apply_slash_tab(state: &mut AppState, pane: PaneId) -> bool {
    apply_slash_confirm(state, pane, true)
}

fn apply_slash_confirm(state: &mut AppState, pane: PaneId, from_tab: bool) -> bool {
    // 详情 composer：命令集与主输入不同，交给 composer 路由。
    if super::composer::context_of(state, pane).is_some() {
        return super::composer::apply_enter(state, pane);
    }
    let Some(panel) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.slash.clone())
    else {
        return false;
    };
    match panel {
        SlashPanel::Commands { .. } => accept_slash_command(state, pane),
        SlashPanel::Permission(picker) => {
            let Some(mode) = picker.active_mode() else {
                return true;
            };
            clear_lx_input(state, pane);
            super::permission_switch::apply_permission_selection(state, pane, mode)
        }
        SlashPanel::BuildReview(_) => {
            if from_tab {
                return true;
            }
            super::work_mode::apply_build_review_enter(state, pane)
        }
        SlashPanel::Review(_) => super::review::apply_review_panel_enter(state, pane),
        SlashPanel::Model(picker) => match &picker.stage {
            ModelPickerStage::Models => {
                // 高亮位置是**过滤视图**内的位置，采纳时换算回原始候选索引。
                let Some(candidate) = picker.active_candidate().cloned() else {
                    // 空态占位：吞掉 Enter，不误采纳。
                    return true;
                };
                let selection = candidate.selection;
                let variants = variant_keys_for_pane(state, pane, &selection);
                // 选中模型即清空过滤词：无论直接完成选择，还是换到第二级继续挑等级，
                // 输入框里那段临时搜索词都不再保留。
                clear_lx_input(state, pane);
                if variants.is_empty() {
                    finish_model_selection(state, pane, selection);
                } else {
                    let active = default_variant_index_for_pane(state, pane, &selection, &variants);
                    // 当前生效的 variant（第一级高亮的模型若正是当前模型，其 variant
                    // 就是"现在生效"的那一档）；否则第二级没有"已生效项"。
                    let current_variant = (picker.current.is_some()
                        && picker.current == picker.active_stage_index())
                    .then(|| current_variant_index_for_pane(state, pane, &selection, &variants))
                    .flatten();
                    let active = current_variant.unwrap_or(active);
                    if let Some(target) = state.pane_mut_anywhere(pane)
                        && let Some(SlashPanel::Model(current)) = target.lx.slash.as_mut()
                    {
                        current.stage = ModelPickerStage::Variants {
                            model: selection,
                            variants,
                        };
                        current.current_variant = current_variant;
                        // 换级后候选集变了：过滤视图必须按新阶段重建，
                        // 否则沿用上一级的索引会把高亮指到不存在的项。
                        current.filtered = (0..current.stage_len()).collect();
                        current.filter.clear();
                        current.window = crate::app::state::lx::slash::PanelWindow::new(active);
                    }
                }
                true
            }
            ModelPickerStage::Variants { model, variants } => {
                let mut selection = model.clone();
                // 采纳高亮等级（此前只完成默认 variant，未应用用户选择）。
                // 同样按过滤视图换算回原始索引。
                selection.variant = picker
                    .active_stage_index()
                    .and_then(|index| variants.get(index).cloned());
                // 选中思考等级同样结束搜索：整框清空。
                clear_lx_input(state, pane);
                finish_model_selection(state, pane, selection);
                true
            }
        },
        SlashPanel::History(history) => {
            // 高亮位置是过滤视图内的位置，采纳时换算回原始条目。
            if let Some(entry) = history.active_entry() {
                let session_id = entry.session_id.clone();
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.openclaw.resume_gateway_id = None;
                }
                // 选中会话即结束这次搜索：整框清空。
                clear_lx_input(state, pane);
                resume_session(state, pane, &session_id);
            }
            true
        }
        SlashPanel::Fork(panel) => {
            let Some(entry) = panel.active_entry() else {
                return true;
            };
            let before = entry.message_id.clone();
            let is_automation = state.pane_anywhere(pane).is_some_and(|target| {
                target.lx.entry == LxEntry::Automation
                    || target
                        .lx
                        .chat
                        .session_id
                        .as_deref()
                        .is_some_and(crate::app::state::is_openclaw_session)
            });
            if is_automation {
                return super::openclaw::fork_openclaw_session(state, pane, before);
            }
            let Some(session_id) = state
                .pane_anywhere(pane)
                .and_then(|target| target.lx.chat.session_id.clone())
            else {
                show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_FORK_NOTHING);
                return true;
            };
            let Some(workspace) = state.chat_session_key_for_pane(pane) else {
                show_lx_hint(
                    state,
                    pane,
                    InputHintLevel::Error,
                    text::LX_CHAT_NO_WORKSPACE,
                );
                return true;
            };
            // 二级面板是临时搜索框：选中即整框清空；源会话先保持绑定，等 DB 回执再切。
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.slash = None;
                target.lx.clear();
            }
            state
                .effects
                .push(crate::app::effects::Effect::ForkChatSession {
                    pane,
                    workspace,
                    session_id,
                    before,
                });
            true
        }
        // 撤销动作面板：第二次 Enter 才执行（第一次 Enter 只是打开面板）。
        SlashPanel::Rewind(_) => super::rewind::apply_enter(state, pane),
        // 停止面板：Enter 执行高亮动作并关闭面板。
        SlashPanel::Stop(_) => super::stop::apply_enter(state, pane),
        // 报告面板只出现在详情 composer，由 composer 路由接管。
        SlashPanel::Report(_) => false,
        // Web `/report` 目标选择面板：确认后生成纯内存报告并在完成后切目标入口。
        SlashPanel::WebReport(_) => super::web_report::apply_enter(state, pane),
        // `/mcp` 面板：Enter 原地切换当前高亮项启用/禁用或触发失败重连（保持面板打开）。
        SlashPanel::Mcp(_) => super::mcp::toggle_mcp_entry(state, pane),
        // `/hooks` 面板：第一级进入该事件列表，第二级切换启用状态。
        SlashPanel::Hooks(_) => super::hooks::apply_hooks_panel_enter(state, pane),
        // `/cd` 二级目录选择面板：有匹配切高亮项，无匹配时仅 Enter 按手敲路径提交。
        SlashPanel::Cd(_) => super::slash_cd::apply_cd_panel_enter(state, pane, from_tab),
        // `/move` 双 Tab 会话迁移面板：选中候选并校验信任与迁移。
        SlashPanel::Move(_) => super::slash_move::apply_move_panel_enter(state, pane, from_tab),
        SlashPanel::OpenClawAgent(panel) => {
            let Some(entry) = panel.active_entry().cloned() else {
                return true;
            };
            if !panel.query.is_empty() {
                clear_lx_input(state, pane);
            }
            crate::app::update::set_openclaw_target(
                state,
                pane,
                &entry.gateway_id,
                &entry.agent.id,
            );
            true
        }
        SlashPanel::OpenClawResumeHost(panel) => {
            let Some(entry) = panel.active_entry().cloned() else {
                return true;
            };
            if !state.openclaw.is_connected_for(&entry.gateway_id) {
                let status_tag = match state.openclaw.status_for(&entry.gateway_id) {
                    crate::openclaw::OpenClawConnStatus::Connected => {
                        text::OPENCLAW_HOST_STATUS_CONNECTED
                    }
                    crate::openclaw::OpenClawConnStatus::Connecting => {
                        text::OPENCLAW_HOST_STATUS_CONNECTING
                    }
                    crate::openclaw::OpenClawConnStatus::Reconnecting { .. } => {
                        text::OPENCLAW_HOST_STATUS_RECONNECTING
                    }
                    crate::openclaw::OpenClawConnStatus::Disconnected(
                        crate::openclaw::OpenClawDisconnectReason::PairingRequired { .. },
                    ) => text::OPENCLAW_HOST_STATUS_PAIRING,
                    crate::openclaw::OpenClawConnStatus::Disconnected(_) => {
                        text::OPENCLAW_HOST_STATUS_OFFLINE
                    }
                };
                super::openclaw::show_openclaw_toast(
                    state,
                    pane,
                    crate::app::toast::ToastKind::Warning,
                    text::openclaw_host_unavailable_toast(&entry.name, &entry.address, status_tag),
                );
                return true;
            }
            clear_lx_input(state, pane);
            super::openclaw::open_openclaw_history_for_gateway(state, pane, &entry.gateway_id)
        }
        SlashPanel::OpenClawQueue(panel) => {
            super::openclaw::recall_queued_at(state, pane, panel.selected)
        }
    }
}

/// 清空窗格输入框（整框清空，压一次 undo 快照）。
///
/// 二级面板（`/model`、`/resume`）打开期间输入框内容就是过滤词，属于**临时搜索输入**：
/// `Esc` 关闭、`↵` 选中模型/会话后都必须清掉，否则过滤词会残留在草稿里被一起发送。
///
/// `⇧↵` 打开会话编辑模态、`^C` 复制会话 id **不清空**：前者仍在同一面板流程内，
/// 后者要支持连续复制多条（清了输入框过滤结果会跳回全量）。
pub(crate) fn clear_lx_input(state: &mut AppState, pane: PaneId) {
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.clear();
    }
}

/// 命令采纳：`/model`、`/resume`、`/new` 的命令文本不被发送。
pub fn apply_slash_command(state: &mut AppState, pane: PaneId, command: SlashCommand) -> bool {
    // AI Web 开放 `/model`、`/new`、`/resume`、`/rewind`、`/rename`、`/report`（仅非纯 Web 模式含 `/exit`）。
    let web_blocked = state
        .pane_anywhere(pane)
        .filter(|target| target.lx.entry == crate::app::state::LxEntry::AiWeb)
        .is_some_and(|target| {
            let allowed = matches!(
                command,
                SlashCommand::Model
                    | SlashCommand::New
                    | SlashCommand::Resume
                    | SlashCommand::Rewind
                    | SlashCommand::Rename
                    | SlashCommand::Report
            ) || (!target.lx.web_only && command == SlashCommand::Exit);
            !allowed
        });
    if web_blocked {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
        }
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_WEB_ALLOWED_CMDS,
        );
        return true;
    }
    let is_automation = state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.entry == LxEntry::Automation);
    // 会话历史加载期间禁止误操作旧会话或跨主机 patch 模型。
    if is_automation
        && matches!(
            command,
            SlashCommand::Model | SlashCommand::Reset | SlashCommand::Compact | SlashCommand::Fork
        )
        && super::session::block_if_session_loading(state, pane, true)
    {
        return true;
    }
    match command {
        SlashCommand::Model => open_model_picker(state, pane),
        SlashCommand::Resume => open_history(state, pane),
        SlashCommand::Fork => super::fork::open_fork_panel(state, pane),
        SlashCommand::New => new_session(state, pane),
        SlashCommand::Rewind => super::rewind::open_from_command(state, pane),
        SlashCommand::Compact => {
            if is_automation {
                super::openclaw::compact_openclaw_session(state, pane)
            } else {
                super::compact::compact_command(state, pane)
            }
        }
        SlashCommand::Recap => super::recap::recap_command(state, pane),
        SlashCommand::Usage => super::usage::usage_command(state, pane),
        SlashCommand::Subagents => super::session::open_subagents_page(state, pane),
        SlashCommand::Connect => super::connect::open_connect_panel(state, pane),
        SlashCommand::Mcp => super::mcp::open_mcp_panel(state, pane),
        SlashCommand::Hooks => super::hooks::open_hooks_panel(state, pane),
        SlashCommand::Permission => open_permission_picker(state, pane),
        SlashCommand::Plan => super::work_mode::apply_plan_command(state, pane, None),
        SlashCommand::Build => super::work_mode::apply_build_command(state, pane),
        SlashCommand::Agent => super::openclaw::open_agent_picker(state, pane),
        SlashCommand::Reset => super::openclaw::reset_openclaw_session(state, pane),
        SlashCommand::Tasks => super::openclaw_tasks::open_tasks_panel(state, pane, None),
        SlashCommand::Stop => super::openclaw::stop_openclaw_run(state, pane),
        SlashCommand::Exit => {
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.clear_for_command();
            }
            if state.standalone_lx {
                state.should_quit = true;
            }
            true
        }
        SlashCommand::Rename => {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(prefix) = command.echo_prefix()
            {
                target.lx.replace_input(prefix);
                target.lx.slash = None;
                return true;
            }
            false
        }
        SlashCommand::Review => super::review::open_review_panel(state, pane),
        SlashCommand::Cd => super::slash_cd::open_cd_panel(state, pane),
        SlashCommand::Move => super::slash_move::open_move_panel(state, pane),
        // `/btw` 与 AI Web `/report` 采纳后回显为带参命令，参数由用户继续输入。
        SlashCommand::Btw | SlashCommand::Report => {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(prefix) = command.echo_prefix()
            {
                target.lx.replace_input(prefix);
                target.lx.slash = None;
                return true;
            }
            false
        }
    }
}

/// 尝试将当前输入框草稿作为 `/rename`（或别名 `/title`）命令提交。
///
/// 返回 `true` 表示草稿是 `/rename` 命令（无论成功改名还是因空参/无会话被拦截），
/// 调用方 `try_send` 应立即返回，绝不将其作为普通消息发给模型。
pub fn try_submit_rename_command(state: &mut AppState, pane: PaneId) -> bool {
    let Some((input, session_id)) = state.pane_anywhere(pane).and_then(|target| {
        if target.view != crate::app::state::PaneView::Lx || target.lx.shell_mode() {
            return None;
        }
        Some((target.lx.input.clone(), target.lx.chat.session_id.clone()))
    }) else {
        return false;
    };
    let Some(title) = crate::app::state::lx::slash::parse_rename_command(&input) else {
        return false;
    };
    if title.is_empty() {
        // 用户未输入参数直接回车：保持 `/rename ` 回显与 `[name]` 提示，弹 Toast 提醒。
        if let Some(target) = state.pane_mut_anywhere(pane)
            && let Some(prefix) = SlashCommand::Rename.echo_prefix()
        {
            if target.lx.input != prefix {
                target.lx.replace_input(prefix);
            } else {
                target.lx.cursor = prefix.len();
                target.lx.clear_text_selection();
            }
            target.lx.slash = None;
        }
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_RENAME_EMPTY_NAME,
        );
        return true;
    }
    let Some(session_id) = session_id else {
        clear_lx_input(state, pane);
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_RENAME_NO_SESSION,
        );
        return true;
    };
    if !rename_session(state, pane, &session_id, title) {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    }
    clear_lx_input(state, pane);
    show_lx_hint(
        state,
        pane,
        InputHintLevel::Warning,
        text::chat::session_renamed(title),
    );
    true
}

/// 判定窗格（或其共享同一会话的其他窗格）当前是否处于流式生成或压缩中，忙碌时禁止 `/cd`。
pub(super) fn is_cd_session_busy(state: &AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    let session_busy = target.lx.chat.session_id.as_deref().is_some_and(|session| {
        state.all_pane_ids().into_iter().any(|other| {
            other != pane
                && state.pane_anywhere(other).is_some_and(|pane_state| {
                    pane_state.lx.chat.session_id.as_deref() == Some(session)
                        && (pane_state.lx.compact.is_running()
                            || pane_state.lx.chat.request.is_busy())
                })
        })
    });
    !target.lx.chat.request.can_send() || target.lx.compact.is_running() || session_busy
}

/// 尝试将当前输入框草稿作为 `/cd`（或别名 `/dir`、`/cwd`）命令提交。
///
/// 返回 `true` 表示草稿是 `/cd` 命令（无论派发切换、忙碌拦截还是空参提醒），
/// 调用方 `try_send` 应立即返回，绝不将其作为普通消息发给模型。
pub(super) fn try_submit_cd_command(state: &mut AppState, pane: PaneId) -> bool {
    let Some((input, session_id, has_switched_cwd)) =
        state.pane_anywhere(pane).and_then(|target| {
            if target.view != crate::app::state::PaneView::Lx
                || target.lx.shell_mode()
                || !target.lx.entry.uses_local_chat()
            {
                return None;
            }
            Some((
                target.lx.input.clone(),
                target.lx.chat.session_id.clone(),
                target.lx.cwd_switch.active_cwd.is_some()
                    || target.lx.cwd_switch.mention_cwd.is_some(),
            ))
        })
    else {
        return false;
    };
    let busy = is_cd_session_busy(state, pane);
    let Some(raw_path) = crate::app::state::lx::slash::parse_cd_command(&input) else {
        return false;
    };
    if super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
    if super::slash_cd::block_empty_cd_execution(state, pane) {
        return true;
    }
    if busy {
        show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_CD_BUSY);
        return true;
    }
    let startup_cwd = state.cd_project_cwd_for_pane(pane);
    let target_path = if raw_path.is_empty() {
        if has_switched_cwd {
            let Some(startup) = startup_cwd.as_ref() else {
                show_lx_hint(
                    state,
                    pane,
                    InputHintLevel::Error,
                    text::LX_CHAT_NO_WORKSPACE,
                );
                return true;
            };
            startup.to_string_lossy().into_owned()
        } else {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(prefix) = SlashCommand::Cd.echo_prefix()
            {
                if target.lx.input != prefix {
                    target.lx.replace_input(prefix);
                } else {
                    target.lx.cursor = prefix.len();
                    target.lx.clear_text_selection();
                }
                target.lx.slash = None;
            }
            show_lx_hint(
                state,
                pane,
                InputHintLevel::Warning,
                text::LX_CD_EMPTY_AT_STARTUP,
            );
            return true;
        }
    } else {
        raw_path.to_string()
    };
    let workspace = state.chat_session_key_for_pane(pane);
    let Some(current_cwd) = state
        .session_cwd_for_pane(pane)
        .or_else(|| workspace.clone())
    else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let Some(draft_revision) = state.pane_mut_anywhere(pane).map(|target| {
        target.lx.slash = None;
        target.lx.revision()
    }) else {
        return false;
    };
    state
        .effects
        .push(crate::app::effects::Effect::ChangeSessionCwd {
            pane,
            session_id,
            workspace,
            startup_cwd,
            current_cwd,
            raw_path: target_path,
            draft_revision,
        });
    true
}

/// 编辑后刷新 `/` 命令候选面板：行首命令位置输入 `/` 时打开/过滤。
pub(crate) fn refresh_slash_panel(state: &mut AppState, pane: PaneId) {
    // 详情 composer（Agents / BTW）走独立命令集与 active editor。
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.agents_editing() || target.lx.btw_editing())
    {
        super::composer::refresh_slash_panel(state, pane);
        return;
    }
    // Shell 模式：`/` 是命令字面值，不打开任何内置面板。
    if state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.shell_mode())
    {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
        }
        return;
    }
    // 粘贴参照或长文本折叠面板优先级高于 `/` 面板：粘贴后触发刷新不得将其顶掉或叠加重开。
    if state.pane_anywhere(pane).is_some_and(|target| {
        target.lx.paste_panel().is_some() || target.lx.text_paste_panel().is_some()
    }) {
        if let Some(target) = state.pane_mut_anywhere(pane)
            && matches!(
                target.lx.slash,
                Some(
                    crate::app::state::SlashPanel::Commands { .. }
                        | crate::app::state::SlashPanel::Cd(_)
                        | crate::app::state::SlashPanel::Move(_)
                )
            )
        {
            if matches!(target.lx.slash, Some(crate::app::state::SlashPanel::Cd(_))) {
                target.lx.cwd_switch.bump_cd_panel_generation();
            }
            target.lx.slash = None;
        }
        return;
    }
    // 二级面板（`/model`、`/resume`、`/fork`、`/mcp`）的过滤词是**输入框全文**：任何编辑后都重算一次，
    // 且二级面板打开期间禁止 `/` 命令候选触发逻辑将其覆盖为 `SlashPanel::Commands`。
    refresh_slash_filter(state, pane);
    if super::slash_cd::sync_cd_panel_after_edit(state, pane) {
        return;
    }
    if super::slash_move::sync_move_panel_after_edit(state, pane) {
        return;
    }
    if state.pane_anywhere(pane).is_some_and(|target| {
        !matches!(
            target.lx.slash,
            None | Some(crate::app::state::SlashPanel::Commands { .. })
        )
    }) {
        return;
    }
    let query = state.pane_anywhere(pane).and_then(|target| {
        let masked = crate::app::paste::mask_pasted_text(&target.lx.input);
        crate::app::state::lx::slash::slash_trigger(&masked, target.lx.cursor)
            .map(|query| (query, target.lx.entry, target.lx.web_only))
    });
    let Some((query, entry, web_only)) = query else {
        // 离开命令位置时关闭命令候选面板（model/resume 面板不受影响）。
        if let Some(target) = state.pane_mut_anywhere(pane)
            && matches!(
                target.lx.slash,
                Some(crate::app::state::SlashPanel::Commands { .. })
            )
        {
            target.lx.slash = None;
        }
        return;
    };
    // `/` 前缀或更具体前缀：命令候选实时过滤；skill 归 `@` 面板管理。
    let matching =
        crate::app::state::lx::slash::SlashPanel::command_entries_for_mode(entry, web_only, &query);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        if matching.is_empty() {
            if matches!(
                target.lx.slash,
                Some(crate::app::state::SlashPanel::Commands { .. })
            ) {
                target.lx.slash = None;
            }
            return;
        }
        // 模糊匹配过滤词变化时，对齐 codex 重置高亮至首项 (0)；未变时保留原高亮与窗口。
        let query_changed = match &target.lx.slash {
            Some(crate::app::state::SlashPanel::Commands {
                query: prev_query, ..
            }) => prev_query != &query,
            _ => true,
        };
        let mut window = match &target.lx.slash {
            Some(crate::app::state::SlashPanel::Commands { window, .. }) if !query_changed => {
                *window
            }
            _ => crate::app::state::lx::slash::PanelWindow::default(),
        };
        window.clamp(matching.len());
        target.lx.slash = Some(crate::app::state::SlashPanel::Commands {
            items: matching,
            window,
            query,
        });
    }
}

/// 按输入框全文重算二级面板的过滤视图。
fn refresh_slash_filter(state: &mut AppState, pane: PaneId) {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return;
    };
    let query = target.lx.input.clone();
    match target.lx.slash.as_mut() {
        Some(crate::app::state::SlashPanel::History(panel)) => panel.refilter(&query),
        Some(crate::app::state::SlashPanel::Model(picker)) => picker.refilter(&query),
        Some(crate::app::state::SlashPanel::Fork(panel)) => panel.refilter(&query),
        Some(crate::app::state::SlashPanel::Mcp(panel)) => panel.refilter(&query),
        Some(crate::app::state::SlashPanel::Permission(picker)) => picker.refilter(&query),
        Some(crate::app::state::SlashPanel::OpenClawAgent(panel)) => panel.refilter(&query),
        Some(crate::app::state::SlashPanel::OpenClawResumeHost(panel)) => panel.refilter(&query),
        _ => {}
    }
}

/// 采纳 `/` 命令候选：消费整条命令文本（不写入草稿或 DB）。
pub fn accept_slash_command(state: &mut AppState, pane: PaneId) -> bool {
    // 只读取出候选与输入，避免在调用 update 函数时仍持有窗格可变借用。
    let Some((entry, input, cursor)) = state.pane_anywhere(pane).and_then(|target| {
        let Some(crate::app::state::SlashPanel::Commands { items, window, .. }) =
            target.lx.slash.clone()
        else {
            return None;
        };
        items
            .get(window.active)
            .cloned()
            .map(|entry| (entry, target.lx.input.clone(), target.lx.cursor))
    }) else {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
        }
        return false;
    };
    let command = match entry {
        crate::app::state::SlashEntry::Command(command) => command,
        // 详情命令的采纳由 composer 路由接管（见 `app/update/chat/composer.rs`）。
        crate::app::state::SlashEntry::Detail(_) => {
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.slash = None;
            }
            return false;
        }
    };
    // 带参回显命令（如 `/rename`）：必须独立占满单行，采纳后将输入替换为 `<cmd> ` 并留待输入参数。
    if let Some(prefix) = command.echo_prefix() {
        let trimmed = input.trim();
        let line_start = input[..cursor].rfind('\n').map_or(0, |offset| offset + 1);
        let line = input[line_start..].trim();
        let standalone = trimmed == line
            && input[cursor..].trim().is_empty()
            && !line.contains('\n')
            && !line.contains('\r')
            && !line.contains(char::is_whitespace)
            && line.starts_with('/');
        if !standalone {
            let hint = match command {
                crate::app::state::SlashCommand::Rename => {
                    crate::ui::text::LX_RENAME_STANDALONE_FAILED
                }
                crate::app::state::SlashCommand::Cd => crate::ui::text::LX_CD_STANDALONE_FAILED,
                _ => crate::ui::text::detail::LX_DETAIL_COMMAND_STANDALONE,
            };
            super::show_lx_hint(
                state,
                pane,
                crate::app::state::InputHintLevel::Warning,
                hint,
            );
            return true;
        }
        if command == crate::app::state::SlashCommand::Cd
            && super::slash_cd::open_cd_panel(state, pane)
        {
            return true;
        }
        if command == crate::app::state::SlashCommand::Review
            && super::review::open_review_panel(state, pane)
        {
            return true;
        }
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.replace_input(prefix);
            target.lx.slash = None;
        }
        return true;
    }
    // 撤销命令必须独立占满输入：夹带正文/多行/参数/光标前后残留时拒绝并保留草稿。
    if command == crate::app::state::SlashCommand::Rewind {
        let trimmed = input.trim();
        let line_start = input[..cursor].rfind('\n').map_or(0, |offset| offset + 1);
        let line = input[line_start..].trim();
        let standalone = trimmed == line
            && input[cursor..].trim().is_empty()
            && !line.contains('\n')
            && !line.contains('\r')
            && !line.contains(char::is_whitespace)
            && line.starts_with('/');
        if !standalone {
            super::show_lx_hint(
                state,
                pane,
                crate::app::state::InputHintLevel::Warning,
                crate::ui::text::LX_REWIND_FAILED,
            );
            return true;
        }
        // 命令文本整条消费（不进入历史/撤销栈）。
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.clear_for_command();
        }
        apply_slash_command(state, pane, command);
        return true;
    }
    let line_start = input[..cursor].rfind('\n').map_or(0, |offset| offset + 1);
    // 消费整条命令：删除该行命令文本。
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.remove_range_for_command(line_start..cursor);
    }
    apply_slash_command(state, pane, command);
    true
}

/// 草稿是「行首 `/` 开头的一行命令」但**不是**任何内置命令时，返回那段命令文本。
///
/// 判定口径与命令面板一致（复用 `slash_trigger` 与 `SlashPanel::commands_matching`），
/// 保证「面板里能选中的」永远不会被这里拦下：
/// - 只有**单行**命令算数：多行草稿可能是用户在写 markdown 引用或路径；
/// - **带空格一律不拦**：`/q a`、`/path/to/file.rs 说明` 这种是普通输入，不是命令；
/// - 围栏代码块内不拦（`slash_trigger` 已经处理）。
///
/// 返回值保留用户输入的原文（含 `/`），由 `text::lx_unknown_command` 负责截断与拼句。
pub(super) fn unknown_slash_command(draft: &str) -> Option<String> {
    use crate::app::state::lx::slash::slash_trigger;
    // 只处理「整段就是一行」的草稿。
    let line = draft.trim();
    if line.contains('\n') {
        return None;
    }
    // 与面板同口径：光标在末尾时的触发前缀。
    let query = slash_trigger(line, line.len())?;
    let trimmed = query.trim();
    // 单独一个 `/` 说明用户还没敲完；不拦（面板此时是完整列表）。
    if trimmed == "/" {
        return None;
    }
    // **带空格一律不拦**（`/q a`、`/path/to/file.rs 说明`、`/etc/hosts 是什么`）：
    // 用户在敲命令时不会带空格（面板采纳的是一条无参命令），带空格说明这是
    // 普通输入（路径、引用、`/` 开头的自然语言），按内容原样发送。
    let name = trimmed.trim_start_matches('/');
    if name.is_empty() || name.contains(char::is_whitespace) || name.contains('/') {
        return None;
    }
    // 面板能匹配到就交给面板（用户可能想选中后 Enter）。
    if !SlashPanel::commands_matching(&format!("/{name}")).is_empty() {
        return None;
    }
    // 回显整段原文（含参数），让用户确认自己敲了什么。
    Some(trimmed.to_string())
}

//! 会话完整装载到窗格：消息、模型、进程快照、撤销提示、compact 检查点、模型/权限切换与 revision。

use std::path::Path;
use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::config::ai::ModelSelection;
use crate::config::sandbox::SandboxMode;
use crate::ui::text;

use super::Persistence;

/// 一次会话加载的结果：消息、模型快照、该会话的进程记录。
///
/// 进程记录单独带出来是为了给**历史卡片校正状态**：结果 JSON 写的是结算那一刻
/// （通常是 `running`），进程之后可能早已退出（见 `reconcile_process_records`）。
type LoadedSession = (
    Option<Vec<crate::db::chat::ChatMessage>>,
    Option<crate::db::chat::ModelSnapshot>,
    Vec<crate::db::chat::ProcessRecord>,
    Vec<crate::db::chat::NoticeRecord>,
    Vec<crate::db::chat::CompactCheckpoint>,
    Vec<crate::db::chat::ModelSwitchRecord>,
    Vec<crate::db::chat::MessageRecap>,
    Vec<crate::db::chat::HookEventRecord>,
    i64,
);

impl Persistence {
    /// 装载会话到窗格：消息、模型、进程、撤销提示、compact 检查点、模型切换与 revision。
    ///
    /// `/resume` 与 `/fork` 共用；返回状态是否有变化。失败时在窗格内提示会话忙。
    pub(super) fn load_chat_session_into_pane(
        &self,
        state: &mut AppState,
        pane: crate::tiling::PaneId,
        workspace: &Path,
        session_id: &str,
    ) -> bool {
        let _ = self.with_db(|db| db.ensure_workspace(workspace));
        let is_lazy_restore = state.pane_anywhere(pane).is_some_and(|target| {
            target.lx.chat.session_id.as_deref() == Some(session_id)
                && target.lx.chat.messages.is_empty()
        });
        // 旁路会话（`source='btw'`）与子会话只能由各自的面板打开，不能当主会话恢复。
        if !self
            .with_db(|db| db.is_native_session(workspace, session_id))
            .unwrap_or(false)
        {
            tracing::warn!(session = %session_id, "refusing to resume a non-native session");
            if is_lazy_restore {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.chat.reset_session_view();
                }
                update::refresh_lx_status(state, pane);
                update::mark_pane_layout_dirty(state, pane);
                return true;
            }
            return false;
        }
        let loaded: Option<LoadedSession> = self.with_db(|db| {
            let messages = db.load_chat_session(workspace, session_id)?;
            let model = db.chat_session_model(workspace, session_id)?;
            // 进程记录用来校正卡片状态：结果 JSON 写的是「结算那一刻」，
            // 进程之后可能早已退出/被停止（见 `reconcile_process_records`）。
            let processes = db
                .load_processes_for_session(workspace, session_id)
                .unwrap_or_default();
            // 独立撤销提示、compact 检查点与 revision：三者都不进入 messages，
            // 也不作为普通消息进模型上下文（检查点只投影为摘要前缀）。
            let notices = db.load_notices(workspace, session_id).unwrap_or_default();
            let checkpoints = db
                .compact_checkpoints(workspace, session_id)
                .unwrap_or_default();
            let switches = db.model_switches(workspace, session_id).unwrap_or_default();
            let recaps = db.load_recaps(workspace, session_id).unwrap_or_default();
            let hook_events = db
                .load_hook_events(workspace, session_id)
                .unwrap_or_default();
            let revision = db.session_revision(session_id).unwrap_or(0);
            Ok((
                messages,
                model,
                processes,
                notices,
                checkpoints,
                switches,
                recaps,
                hook_events,
                revision,
            ))
        });
        let Some((
            Some(messages),
            model,
            processes,
            notices,
            checkpoints,
            switches,
            recaps,
            hook_events,
            revision,
        )) = loaded
        else {
            if is_lazy_restore {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.chat.reset_session_view();
                }
                update::refresh_lx_status(state, pane);
                update::mark_pane_layout_dirty(state, pane);
                return true;
            }
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.chat.loading_session = false;
            }
            // 加载失败发生在 lx 页：反馈落该窗格自己的槽（不占用全局覆盖层）。
            update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Danger,
                    text::LX_CHAT_SESSION_BUSY,
                    Some(pane),
                    Instant::now(),
                ),
            );
            return true;
        };
        // DB 的模型快照三列 → 窗格选择（恢复后 `/resume` 保留最后保存的选择）。
        let selection = model.map(|snapshot| ModelSelection {
            provider: snapshot.provider,
            model: snapshot.model,
            variant: snapshot.variant,
        });
        let session_title = self
            .with_db(|db| db.chat_session_title(workspace, session_id))
            .flatten();
        let entry_mode = self
            .with_db(|db| db.chat_session_entry_mode(workspace, session_id))
            .flatten();
        let target_entry = if entry_mode.as_deref() == Some("hybrid") {
            crate::app::state::LxEntry::Hybrid
        } else {
            crate::app::state::LxEntry::Native
        };
        let old_hybrid_session = state.pane_anywhere(pane).and_then(|target| {
            let old_id = target.lx.chat.session_id.as_deref()?;
            (target.lx.entry.is_hybrid() && old_id != session_id).then(|| old_id.to_string())
        });
        let entry_changed = state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.entry != target_entry);
        let changed = update::on_session_loaded_full(
            state, pane, session_id, &messages, &notices, revision, selection,
        );
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.entry = target_entry;
            if !target_entry.is_hybrid() {
                if target.lx.mention_tab() == crate::app::prompt::MentionTab::External {
                    target
                        .lx
                        .mention_force_tab(crate::app::prompt::MentionTab::Files);
                }
                if let Some(task) = target.lx.task.as_mut()
                    && task.tab == crate::app::state::TaskTab::External
                {
                    task.select_tab(crate::app::state::TaskTab::Processes);
                }
            }
        }
        if let Some(old_session) = old_hybrid_session {
            state.effects.push(Effect::CancelExternalAgents {
                pane: Some(pane),
                session_id: old_session,
                agent_id: None,
            });
        }
        if target_entry.is_hybrid() {
            state.effects.push(Effect::LoadExternalAgents {
                pane,
                session_id: session_id.to_string(),
            });
        }
        if entry_changed {
            update::refresh_lx_status(state, pane);
            update::mark_pane_layout_dirty(state, pane);
        }
        // 恢复会话的沙箱覆盖（NULL = 跟随全局默认）。
        let sandbox_mode = self
            .with_db(|db| db.session_sandbox_mode(workspace, session_id))
            .flatten()
            .and_then(|text| SandboxMode::parse(&text));
        let sandbox_rules = self
            .with_db(|db| db.sandbox_rules(workspace, session_id))
            .unwrap_or_default();
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.sandbox_mode = sandbox_mode;
        }
        let sandbox_rules_changed = update::set_sandbox_rules(state, pane, &sandbox_rules);
        // 恢复会话后立即列出子 agent：回投后填充 `pane.lx.agents.runs`，
        // 并把其中 `running` / `idle` / `blocked` 的实例同步进 `@` 面板。
        state.effects.push(Effect::ListSubagents {
            pane,
            parent_session: session_id.to_string(),
        });
        let title_changed = state
            .pane_mut_anywhere(pane)
            .is_some_and(|target| target.lx.chat.set_session_title(session_title));
        // 检查点、模型/权限切换列表随会话一起回填（渲染与撤销都依赖它）。
        let checkpoints_changed = update::set_compact_checkpoints(state, pane, &checkpoints);
        let switches_changed = update::set_model_switches(state, pane, &switches);
        let permission_switches = self
            .with_db(|db| db.permission_switches(workspace, session_id))
            .unwrap_or_default();
        let perm_switches_changed =
            update::set_permission_switches(state, pane, &permission_switches);
        let recaps_changed = update::set_message_recaps(state, pane, &recaps);
        let hook_events_changed = update::set_hook_events(state, pane, &hook_events);
        // 会话视图建好之后再按进程记录校正（需要卡片已存在）。
        let drains = update::request_report_drain_if_idle(state, pane);
        update::reconcile_process_records(state, pane, &processes)
            | changed
            | sandbox_rules_changed
            | title_changed
            | checkpoints_changed
            | switches_changed
            | perm_switches_changed
            | recaps_changed
            | hook_events_changed
            | entry_changed
            | drains
    }
}

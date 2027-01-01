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
    Vec<crate::db::chat::MessageUsageCard>,
    Vec<crate::db::chat::HookEventRecord>,
    i64,
);

impl Persistence {
    /// 独立 `lx` 启动恢复指定历史会话；会话不存在或不可用时返回 `false`（不弹阻塞错误）。
    pub(crate) fn resume_chat_session_into_pane(
        &self,
        state: &mut AppState,
        pane: crate::tiling::PaneId,
        workspace: &Path,
        session_id: &str,
    ) -> bool {
        self.load_chat_session_into_pane(state, pane, workspace, session_id)
    }

    /// 装载会话到窗格：消息、模型、进程、撤销提示、compact 检查点、模型切换与 revision。
    ///
    /// `/resume` 与 `/fork` 共用；返回状态是否有变化。失败时在窗格内提示会话忙。
    pub(crate) fn load_chat_session_into_pane(
        &self,
        state: &mut AppState,
        pane: crate::tiling::PaneId,
        workspace: &Path,
        session_id: &str,
    ) -> bool {
        self.load_chat_session_into_pane_with_intent(
            state,
            pane,
            workspace,
            session_id,
            &crate::app::effects::LoadChatIntent::Open,
        )
    }

    /// 按意图装载会话到窗格：`Open` 重置窗格；`Reconcile` 在加载前后校验绑定、代次与修订，
    /// 过期或被拒时立即返回 `false`，绝不继续覆盖工作模式、沙箱、标题或派发派生效应。
    pub(crate) fn load_chat_session_into_pane_with_intent(
        &self,
        state: &mut AppState,
        pane: crate::tiling::PaneId,
        workspace: &Path,
        session_id: &str,
        intent: &crate::app::effects::LoadChatIntent,
    ) -> bool {
        let is_reconcile = matches!(
            intent,
            crate::app::effects::LoadChatIntent::Reconcile { .. }
        );
        if let crate::app::effects::LoadChatIntent::Reconcile {
            expected_generation,
            ..
        } = intent
        {
            let still_valid = state.pane_anywhere(pane).is_some_and(|target| {
                target.lx.chat.session_id.as_deref() == Some(session_id)
                    && target.lx.chat.generation_counter == *expected_generation
                    && !target.lx.chat.request.is_busy()
            });
            if !still_valid {
                return false;
            }
        }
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
                    target.lx.pending_actions.clear();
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
            let usage_cards = db
                .load_usage_cards(workspace, session_id)
                .unwrap_or_default();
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
                usage_cards,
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
            usage_cards,
            hook_events,
            revision,
        )) = loaded
        else {
            if is_lazy_restore {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.chat.reset_session_view();
                    target.lx.pending_actions.clear();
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
        let changed = update::on_session_loaded_with_intent(
            state, pane, session_id, &messages, &notices, revision, selection, intent,
        );
        if !changed {
            // 内层拒绝（例如静默对账过期、窗格已切换或同会话忙碌）：立即终止，
            // 绝不继续覆盖入口、工作模式、沙箱、标题、费用或派发外部代理/子代理加载效应。
            return false;
        }
        state.run_stats.record_touched_session(session_id);
        let family_breakdown = self.with_db(|db| db.session_family_cost_breakdown(session_id));
        if let Some(target) = state.pane_mut_anywhere(pane) {
            if let Some(breakdown) = family_breakdown {
                target.lx.chat.set_session_cost_breakdown(breakdown);
            }
            if !is_reconcile {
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
        }
        if !is_reconcile {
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
        }
        // 恢复会话的工作模式（Build / Plan）、单调 epoch、绑定文档与待审提案；
        // 读取失败或未知枚举时保守保持 Plan，绝不默认放行 Build。
        if let Some(work_mode_state) = self.with_db(|db| db.session_work_mode(session_id)) {
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.work_mode = work_mode_state.mode;
                target.lx.work_mode_epoch = work_mode_state.epoch;
                target.lx.plan_bound_docs = work_mode_state.bound_docs;
                target.lx.pending_build_review = work_mode_state.pending_review;
                target.lx.plan_doc_review_started = work_mode_state.plan_doc_review_started;
                target.lx.pending_build_panel_open_id = None;
                target.lx.superseded_build_review_title = None;
            }
        } else if !is_reconcile && let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.work_mode = crate::chat::work_mode::WorkMode::Plan;
            target.lx.pending_build_review = None;
            target.lx.plan_doc_review_started = false;
            target.lx.pending_build_panel_open_id = None;
            target.lx.superseded_build_review_title = None;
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
        // 并把其中 `running` / `idle` / `blocked` 的实例同步进 `@` 面板（仅显式打开时派发）。
        if !is_reconcile {
            state.effects.push(Effect::ListSubagents {
                pane,
                parent_session: session_id.to_string(),
            });
        }
        let title_changed = state
            .pane_mut_anywhere(pane)
            .is_some_and(|target| target.lx.chat.set_session_title(session_title));
        // 检查点、派生轻量清理卡与模型/权限切换列表随会话一起回填（渲染与撤销都依赖它）。
        let trimmed = crate::app::state::derive_context_trimmed_views(&messages);
        let checkpoints_changed =
            update::set_compact_checkpoints_with_trims(state, pane, &checkpoints, trimmed);
        let standalone_injections = self
            .with_db(|db| db.load_standalone_context_injections(workspace, session_id))
            .unwrap_or_default();
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.chat.standalone_context_injections = standalone_injections
                .iter()
                .map(crate::app::state::lx::chat::StandaloneContextInjectionView::from)
                .collect();
        }
        let switches_changed = update::set_model_switches(state, pane, &switches);
        let permission_switches = self
            .with_db(|db| db.permission_switches(workspace, session_id))
            .unwrap_or_default();
        let perm_switches_changed =
            update::set_permission_switches(state, pane, &permission_switches);
        // D8：恢复会话工作目录覆盖与切换时间线，校验目录仍存在；缺失时清理失效列并回退启动目录。
        let persisted_cwd = self
            .with_db(|db| db.session_cwd(workspace, session_id))
            .flatten();
        let persisted_cd_project_cwd = self
            .with_db(|db| db.session_cd_project_cwd(workspace, session_id))
            .flatten();
        let cwd_switches = self
            .with_db(|db| db.cwd_switches(workspace, session_id))
            .unwrap_or_default();
        let startup_cwd = state.workspace_cwd_for_pane(pane);
        let resolved_cd_project_cwd = persisted_cd_project_cwd.or_else(|| {
            crate::app::state::LxCwdSwitch::fallback_legacy_project_cwd(
                &cwd_switches,
                startup_cwd.as_deref(),
            )
        });
        let effective_project_anchor = resolved_cd_project_cwd
            .as_deref()
            .or(startup_cwd.as_deref());
        let (effective_cwd, missing_saved_cwd) = match persisted_cwd {
            Some(saved) if saved.is_dir() => {
                let canonical = std::fs::canonicalize(&saved)
                    .map(|path| crate::platform::sandbox::roots::normalize_path(&path))
                    .unwrap_or(saved);
                let same_as_startup = effective_project_anchor
                    .is_some_and(|start| crate::chat::tools::cwd::paths_same(&canonical, start));
                if same_as_startup {
                    (None, None)
                } else {
                    (Some(canonical), None)
                }
            }
            Some(missing) => {
                // 清理失效覆盖：失败仅记日志，内存态已回退启动目录。
                let _ = self.with_db(|db| db.set_session_cwd(workspace, session_id, None));
                (None, Some(missing))
            }
            None => (None, None),
        };
        let effective_mention_cwd = crate::app::state::LxCwdSwitch::persisted_mention_cwd(
            &cwd_switches,
            effective_cwd.as_deref(),
        )
        .filter(|dir| dir.is_dir())
        .and_then(|saved| {
            let canonical = std::fs::canonicalize(&saved)
                .map(|path| crate::platform::sandbox::roots::normalize_path(&path))
                .unwrap_or(saved);
            let same_as_startup = effective_project_anchor
                .is_some_and(|start| crate::chat::tools::cwd::paths_same(&canonical, start));
            (!same_as_startup).then_some(canonical)
        });
        let (prev_active_cwd, prev_mention_cwd, prev_cd_project_cwd, prev_approved_empty) = state
            .pane_anywhere(pane)
            .map(|target| {
                (
                    target.lx.cwd_switch.active_cwd.clone(),
                    target.lx.cwd_switch.mention_cwd.clone(),
                    target.lx.cwd_switch.cd_project_cwd.clone(),
                    target.lx.cwd_switch.approved_external_dirs.is_empty(),
                )
            })
            .unwrap_or((None, None, None, true));
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.cwd_switch.cd_project_cwd = resolved_cd_project_cwd.clone();
            target.lx.cwd_switch.active_cwd = effective_cwd.clone();
            target.lx.cwd_switch.mention_cwd = effective_mention_cwd.clone();
            target.lx.cwd_switch.clear_approved_external_dirs();
            if let Some(dir) = effective_cwd.clone() {
                target.lx.cwd_switch.approve_external_dir(dir);
            }
        }
        let cwd_active_changed = prev_active_cwd != effective_cwd
            || prev_mention_cwd != effective_mention_cwd
            || prev_cd_project_cwd != resolved_cd_project_cwd
            || (effective_cwd.is_some() && prev_approved_empty);
        let cwd_switches_changed = update::set_cwd_switches(state, pane, &cwd_switches);
        let mention_changed = update::sync_lx_mention_root(state, pane);
        if cwd_active_changed || mention_changed {
            update::refresh_lx_status(state, pane);
            update::mark_pane_layout_dirty(state, pane);
        }
        let mut missing_cwd_toast = false;
        if let Some(missing) = missing_saved_cwd {
            let startup_display = startup_cwd
                .as_deref()
                .map(crate::chat::tools::cwd::abbreviate_home)
                .unwrap_or_else(|| crate::chat::tools::cwd::abbreviate_home(workspace));
            update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Warning,
                    text::cwd_missing_reverted_toast(
                        &crate::chat::tools::cwd::abbreviate_home(&missing),
                        &startup_display,
                    ),
                    Some(pane),
                    Instant::now(),
                ),
            );
            missing_cwd_toast = true;
        }
        let recaps_changed = update::set_message_recaps(state, pane, &recaps);
        let usage_cards_changed = update::set_message_usage_cards(state, pane, &usage_cards);
        let hook_events_changed = update::set_hook_events(state, pane, &hook_events);
        // 加载历史会话 / 重启恢复保持严格静默：不自动 drain 历史遗留的未投递子代理报告。
        // 会话视图建好之后再按进程记录校正（需要卡片已存在）。
        update::reconcile_process_records(state, pane, &processes)
            | changed
            | sandbox_rules_changed
            | title_changed
            | checkpoints_changed
            | switches_changed
            | perm_switches_changed
            | cwd_active_changed
            | cwd_switches_changed
            | mention_changed
            | missing_cwd_toast
            | recaps_changed
            | usage_cards_changed
            | hook_events_changed
            | entry_changed
    }
}

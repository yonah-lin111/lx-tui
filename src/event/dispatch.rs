//! 应用后台事件分派：将 `AppEvent` 路由至会话、状态更新与持久化处理器。

use std::collections::HashMap;
use std::time::Instant;

use crate::app::state::AppState;
use crate::app::update;
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use super::remote::PaneSession;
use super::{AppEvent, chat, inventory, session};

pub(crate) fn handle_app_event(
    message: AppEvent,
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    chat_streams: &mut chat::ChatStreams,
    persistence: &Persistence,
) {
    match message {
        AppEvent::PaneOutput(id, token, bytes) => {
            session::handle_pane_output(state, sessions, id, token, &bytes);
        }
        AppEvent::PaneExit(id, token) => session::handle_pane_exit(state, sessions, id, token),
        AppEvent::MentionScanned {
            prompt,
            generation,
            entries,
        } => update::apply_mention_entries(state, prompt, generation, entries),
        AppEvent::RemoteMentionScanned {
            prompt,
            generation,
            mount_prefix,
            resolved_root,
            truncated,
            result,
        } => update::apply_remote_mention_entries(
            state,
            prompt,
            generation,
            &mount_prefix,
            resolved_root,
            truncated,
            result,
        ),
        AppEvent::DocsMentionScanned {
            editor,
            generation,
            entries,
        } => {
            if state.docs.id() == editor {
                state.docs.apply_mention_entries(generation, entries);
            }
        }
        AppEvent::LxMentionScanned {
            pane,
            owner,
            generation,
            root,
            entries,
        } => update::apply_lx_mention_entries(state, pane, owner, generation, &root, entries),
        AppEvent::SkillsLoaded {
            root,
            total,
            errors,
            entries,
        } => inventory::apply_skills_loaded(state, root, total, errors, &entries),
        AppEvent::GitRefreshed {
            query_key,
            cwd,
            result,
        } => {
            update::apply_git_refresh(state, &query_key, &cwd, result);
        }
        AppEvent::TrustRootResolved {
            path,
            root,
            trigger,
        } => state.effects.push(crate::app::effects::Effect::CheckTrust {
            path,
            root: Some(root),
            trigger,
        }),
        AppEvent::ReferencedScanned { id, outcome } => {
            let _ = match outcome {
                Ok(outcome) => update::apply_referenced_scan(state, id, outcome),
                Err(()) => update::apply_referenced_scan_failure(state, id),
            };
        }
        AppEvent::ReferencedValidated { id, outcome } => {
            let _ = match outcome {
                Ok(canonical) => update::apply_referenced_validation(state, id, canonical),
                Err(error) => update::apply_referenced_validation_error(state, id, error),
            };
        }
        AppEvent::ChatNet(event) => {
            // 网络事件按 key 过滤后转 update；调用方随后统一置脏。
            chat::handle_net_event(state, chat_streams, persistence, event);
        }
        AppEvent::Btw(event) => {
            chat::btw::apply_event_to_state(state, event);
        }
        AppEvent::AgentHost(event) => {
            // 工具调用握手：DB 落库门槛 → 状态 → 回执 ticket（顺序不可交换）。
            chat::handle_agent_host_event(state, chat_streams, persistence, event);
        }
        AppEvent::SubagentFinished {
            key,
            reason,
            budget_exceeded,
            partial_reason,
            usage,
            billing,
            throughput,
        } => {
            chat::finish_subagent_with_billing(
                state,
                chat_streams,
                persistence,
                key,
                reason,
                budget_exceeded,
                partial_reason,
                usage,
                billing,
                throughput,
            );
        }
        AppEvent::SubagentAutoCompact { key, notice, reply } => {
            chat::handle_subagent_auto_compact(
                state,
                chat_streams,
                persistence,
                &key,
                &notice,
                reply,
            );
        }
        AppEvent::SubagentWaitReady {
            key,
            targets,
            timed_out,
            all,
            mode,
            timeout_ms,
            auto_continue,
            reply,
        } => {
            chat::handle_subagent_wait_ready(
                state,
                chat_streams,
                persistence,
                key,
                targets,
                timed_out,
                all,
                mode,
                timeout_ms,
                auto_continue,
                reply,
            );
        }
        AppEvent::CompactFinished {
            pane,
            session_id,
            workspace,
            operation_id,
            outcome,
        } => {
            if matches!(outcome, chat::compact::CompactOutcome::Committed) {
                chat_streams
                    .hooks
                    .mark_pending_session_start(&session_id, "compact");
            }
            chat::handle_compact_finished(
                state,
                persistence,
                pane,
                &session_id,
                &workspace,
                &operation_id,
                outcome,
            );
        }
        AppEvent::CompactReverted {
            pane,
            session_id,
            workspace,
            operation_id,
            outcome,
        } => {
            chat::handle_compact_reverted(
                state,
                persistence,
                pane,
                &session_id,
                &workspace,
                &operation_id,
                outcome,
            );
        }
        AppEvent::TitleGenerated(event) => {
            chat::handle_title_generated(state, persistence, event);
        }
        AppEvent::RecapGenerated(event) => {
            chat::recap::handle_recap_generated(state, persistence, event);
        }
        AppEvent::RewindFinished {
            pane,
            session_id,
            workspace,
            operation_id,
            outcome,
        } => {
            chat::handle_rewind_finished(
                state,
                persistence,
                pane,
                &session_id,
                &workspace,
                &operation_id,
                outcome,
            );
        }
        AppEvent::Connect(event) => {
            chat::connect::handle_event(state, event);
        }
        AppEvent::AiWeb(event) => {
            chat::web::handle_event(state, event);
        }
        AppEvent::OpenClaw(event) => {
            update::handle_openclaw_event(state, event);
        }
        AppEvent::OpenClawAutoDetected { pane, detection } => {
            chat::openclaw::apply_auto_detect(state, chat_streams, pane, detection);
        }
        AppEvent::OpenClawToast {
            pane,
            kind,
            message,
        } => {
            update::show_lx_toast(
                state,
                pane,
                crate::app::toast::Toast::new(kind, message, Some(pane), Instant::now()),
            );
        }
        AppEvent::OpenClawRemoteAttachmentRejected {
            pane,
            draft,
            reason,
        } => {
            update::on_openclaw_remote_attachment_rejected(state, pane, draft, reason);
        }
        AppEvent::OpenClawRemoteAttachmentNote { pane, message } => {
            update::on_openclaw_remote_attachment_note(state, pane, message);
        }
        AppEvent::HybridAcp(event) => {
            chat::hybrid::handle_acp_event(state, chat_streams, persistence, event);
        }
        AppEvent::AgentSessionsListed {
            request_id,
            pane,
            kind,
            sessions,
        } => {
            update::on_agent_sessions_listed(state, request_id, pane, kind, sessions);
        }
        AppEvent::AgentSessionSynced { updates, .. } => {
            super::agent_session::apply_sync_updates(state, updates);
        }
        AppEvent::ProcessesReaped {
            workspace,
            epoch,
            snapshots,
        } => {
            // 会话运行实例回收后的终态落库：只写终态，活进程快照一律跳过。
            chat::persist_terminal_snapshots(persistence, &workspace, &epoch, &snapshots);
            chat::user_shell::persist_reaped(persistence, &mut chat_streams.user_shell, &snapshots);
        }
        AppEvent::UserShellSpawned {
            pane,
            generation,
            message_id,
            process_id,
        } => {
            chat::user_shell::handle_spawned(
                state,
                chat_streams,
                persistence,
                pane,
                generation,
                &message_id,
                process_id,
            );
        }
        AppEvent::UserShellSpawnFailed {
            pane,
            generation,
            message_id,
            code,
        } => {
            chat::user_shell::handle_spawn_failed(
                state,
                chat_streams,
                persistence,
                pane,
                generation,
                &message_id,
                &code,
            );
        }
        AppEvent::HookStarted {
            pane,
            session_id,
            summary,
        } => {
            update::on_hook_started(state, pane, &session_id, &summary);
        }
        AppEvent::HookCompleted {
            pane,
            workspace,
            session_id,
            summary,
            contexts,
            persist,
        } => {
            update::on_hook_completed(state, pane, &session_id, &summary);
            let anchor = chat::hooks::active_streaming_anchor(state, pane, &session_id);
            if summary.event_name == crate::config::hooks::HookEventName::Stop
                && let Some((key, _, _)) = anchor
            {
                if persist && (summary.should_show_card() || !contexts.is_empty()) {
                    chat_streams
                        .hooks
                        .buffer_stop_hook(key, workspace, session_id, summary, contexts);
                }
            } else if persist && (summary.should_show_card() || !contexts.is_empty()) {
                let (msg_id, step_pos) = if summary.event_name
                    != crate::config::hooks::HookEventName::SessionEnd
                    && let Some((_, assistant_id, next_pos)) = anchor
                {
                    (Some(assistant_id), Some(next_pos))
                } else {
                    (None, None)
                };
                if let Some(record) = chat::hooks::persist_hook_summary_at(
                    persistence,
                    &workspace,
                    &session_id,
                    &summary,
                    &contexts,
                    msg_id.as_deref(),
                    step_pos,
                ) {
                    update::on_hook_persisted(state, pane, &session_id, &record);
                }
            }
        }
        AppEvent::AgentWorktreeCwdsSynced { .. } => {}
        AppEvent::RemoteConnected { mut session, .. } => session.kill(),
        AppEvent::RemoteConnectFailed { .. } => {}
        AppEvent::Daemon(event) => {
            update::on_daemon_client_event(state, event);
        }
        AppEvent::MoveCandidatesLoaded {
            pane,
            switched,
            workspaces,
        } => {
            update::apply_move_candidates(state, pane, switched, workspaces);
        }
        AppEvent::CdWorktreesDiscovered {
            pane,
            session_id,
            startup_cwd,
            generation,
            outcome,
        } => {
            update::apply_cd_discovery_result(
                state,
                pane,
                session_id.as_deref(),
                &startup_cwd,
                generation,
                outcome,
            );
        }
        AppEvent::MoveSessionPrepared {
            pane,
            session_id,
            target_path,
            repo_key,
            outcome,
        } => {
            chat::session_move::on_prepared(
                state,
                persistence,
                pane,
                session_id,
                target_path,
                repo_key,
                outcome,
            );
        }
        AppEvent::MoveSessionCommitReady {
            pane,
            session_id,
            target_path,
            repo_key,
            resolved_git,
            open_workspace_osc,
            outcome,
        } => {
            chat::session_move::on_commit_ready(
                state,
                chat_streams,
                persistence,
                pane,
                session_id,
                target_path,
                repo_key,
                resolved_git,
                open_workspace_osc,
                outcome,
            );
        }
        AppEvent::BackgroundWorkspaceReady { path, git } => {
            chat::session_move::on_background_workspace_ready(state, persistence, path, git);
        }
    }
}

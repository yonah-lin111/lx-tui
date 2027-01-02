//! 会话工作目录切换（`change_directory` 工具与手动 `/cd`）的事件层编排：
//! 后台路径解析、Git sibling worktree 查询、D3 授权审批、DB 落库、状态同步与沙箱计划热替换。

use std::path::PathBuf;
use std::time::Instant;

use tokio::sync::{mpsc, oneshot};

use crate::app::effects::Effect;
use crate::app::state::{AppState, PaneView, RequestKey};
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::chat::agent::render_cwd_switch_update;
use crate::chat::agent_loop::{ChangeDirectoryHostOutcome, ChangeDirectoryTrigger, HostError};
use crate::chat::sandbox::{
    SandboxApprovalDecision, SandboxApprovalKind, SandboxApprovalRequest, SandboxPlan,
};
use crate::chat::tools::cwd::{
    CwdAuthContext, CwdAuthorization, abbreviate_home, classify_cwd_target, paths_same,
    resolve_target_directory,
};
use crate::chat::tools::{ToolErrorCode, ToolFailure};
use crate::config::sandbox::EscalationPolicy;
use crate::db::chat::{CwdSwitchCommit, CwdSwitchSource};
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::tiling::PaneId;
use crate::ui::text;

use super::{AgentHostEvent, ChatStreams, active_assistant_id};

/// 路由所有 `cwd_switch` 相关的宿主事件（工具请求、异步完成回投、手动 `/cd` 回投）。
pub(crate) fn handle_host_event(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    event: AgentHostEvent,
) -> bool {
    match event {
        AgentHostEvent::ChangeDirectory {
            key,
            call_id,
            current_cwd,
            directory,
            reason,
            trigger,
            reply,
        } => handle_tool_request(
            state,
            streams,
            key,
            call_id,
            current_cwd,
            directory,
            reason,
            trigger,
            reply,
        ),
        AgentHostEvent::FinishToolChangeDirectory {
            key,
            call_id,
            current_cwd,
            resolved,
            reason,
            siblings,
            trigger,
            reply,
        } => finish_tool_request(
            state,
            streams,
            persistence,
            key,
            call_id,
            current_cwd,
            resolved,
            reason,
            siblings,
            trigger,
            reply,
        ),
        AgentHostEvent::CompleteApprovedChangeDirectory {
            key,
            current_cwd,
            target,
            approved_by_user,
            trigger,
            reply,
        } => commit_tool_move(
            state,
            streams,
            persistence,
            key,
            current_cwd,
            target,
            approved_by_user,
            trigger,
            reply,
        ),
        AgentHostEvent::FinishManualCd {
            pane,
            session_id,
            workspace,
            startup_cwd,
            current_cwd,
            raw_path,
            draft_revision,
            resolved,
        } => finish_manual_cd(
            state,
            persistence,
            pane,
            session_id,
            workspace,
            startup_cwd,
            current_cwd,
            raw_path,
            draft_revision,
            resolved,
        ),
        _ => false,
    }
}

/// 在后台阻塞线程探测指定项目起点的同仓可用工作树与嵌套独立仓库（不修改任何 UI 状态）。
pub(crate) fn discover_cd_worktrees_blocking(
    startup_cwd: &std::path::Path,
    history_paths: &[PathBuf],
) -> crate::app::state::lx::slash::CdDiscoveryOutcome {
    use crate::app::state::lx::slash::{
        CdDiscoveryOutcome, CdDiscoverySnapshot, CdWorktreeItem, path_is_within,
    };
    use crate::chat::tools::cwd::{canonical_or_self, paths_same};
    use crate::git::{self, WorktreeQuery};

    if !startup_cwd.is_dir() {
        return CdDiscoveryOutcome::Resolved(CdDiscoverySnapshot {
            startup_cwd: startup_cwd.to_path_buf(),
            is_git_repo: false,
            project_checkout_root: None,
            other_worktrees: Vec::new(),
            independent_git_roots: Vec::new(),
        });
    }

    let canonical_startup = canonical_or_self(startup_cwd);
    match git::query_worktrees(&canonical_startup) {
        WorktreeQuery::Failed => CdDiscoveryOutcome::Failed,
        WorktreeQuery::NotRepository => {
            let mut independent_git_roots: Vec<PathBuf> = Vec::new();
            for dir in history_paths {
                if !dir.is_dir() {
                    continue;
                }
                let canonical_dir = canonical_or_self(dir);
                if paths_same(&canonical_dir, &canonical_startup)
                    || !path_is_within(&canonical_dir, &canonical_startup)
                {
                    continue;
                }
                if let WorktreeQuery::Repository(list) = git::query_worktrees(&canonical_dir)
                    && let Some(co) = git::checkout(&list, &canonical_dir)
                    && path_is_within(&co.checkout_path, &canonical_startup)
                    && !paths_same(&co.checkout_path, &canonical_startup)
                    && !independent_git_roots
                        .iter()
                        .any(|r| paths_same(r, &co.checkout_path))
                {
                    independent_git_roots.push(co.checkout_path);
                }
            }
            CdDiscoveryOutcome::Resolved(CdDiscoverySnapshot {
                startup_cwd: startup_cwd.to_path_buf(),
                is_git_repo: false,
                project_checkout_root: None,
                other_worktrees: Vec::new(),
                independent_git_roots,
            })
        }
        WorktreeQuery::Repository(list) => {
            let project_checkout_root =
                git::checkout(&list, &canonical_startup).map(|co| co.checkout_path);
            let mut other_worktrees: Vec<CdWorktreeItem> = Vec::new();
            for entry in &list.entries {
                if entry.is_bare || !entry.path.is_dir() {
                    continue;
                }
                if project_checkout_root
                    .as_deref()
                    .is_some_and(|root| paths_same(&entry.path, root))
                {
                    continue;
                }
                if other_worktrees
                    .iter()
                    .any(|item| paths_same(&item.path, &entry.path))
                {
                    continue;
                }
                other_worktrees.push(CdWorktreeItem {
                    path: entry.path.clone(),
                    branch: entry.branch.clone(),
                });
            }

            let mut independent_git_roots: Vec<PathBuf> = Vec::new();
            let anchor_root = project_checkout_root
                .as_deref()
                .unwrap_or(&canonical_startup);
            for dir in history_paths {
                if !dir.is_dir() {
                    continue;
                }
                let canonical_dir = canonical_or_self(dir);
                let inside_project_or_worktree = path_is_within(&canonical_dir, anchor_root)
                    || other_worktrees
                        .iter()
                        .any(|wt| path_is_within(&canonical_dir, &wt.path));
                if !inside_project_or_worktree {
                    continue;
                }
                if let WorktreeQuery::Repository(hist_list) = git::query_worktrees(&canonical_dir)
                    && !paths_same(&hist_list.repo_root, &list.repo_root)
                    && let Some(co) = git::checkout(&hist_list, &canonical_dir)
                    && !independent_git_roots
                        .iter()
                        .any(|r| paths_same(r, &co.checkout_path))
                {
                    independent_git_roots.push(co.checkout_path);
                }
            }

            CdDiscoveryOutcome::Resolved(CdDiscoverySnapshot {
                startup_cwd: startup_cwd.to_path_buf(),
                is_git_repo: true,
                project_checkout_root,
                other_worktrees,
                independent_git_roots,
            })
        }
    }
}

/// 分派 `/cd` 面板异步工作树探测效应：在后台阻塞线程查询并回投主事件循环。
pub(crate) fn handle_discover_cd_worktrees_effect(
    sender: &mpsc::UnboundedSender<AppEvent>,
    effect: Effect,
) -> bool {
    let Effect::DiscoverCdWorktrees {
        pane,
        session_id,
        startup_cwd,
        history_paths,
        generation,
    } = effect
    else {
        return false;
    };
    let sender = sender.clone();
    let task = move || {
        let outcome = discover_cd_worktrees_blocking(&startup_cwd, &history_paths);
        let _ = sender.send(AppEvent::CdWorktreesDiscovered {
            pane,
            session_id,
            startup_cwd,
            generation,
            outcome,
        });
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(task);
    } else {
        std::thread::spawn(task);
    }
    true
}

/// 分派手动 `/cd` 效应：在后台阻塞线程池解析并校验目标目录，再回投主事件循环。
pub(crate) fn handle_manual_cd_effect(
    sender: &mpsc::UnboundedSender<AppEvent>,
    effect: Effect,
) -> bool {
    let Effect::ChangeSessionCwd {
        pane,
        session_id,
        workspace,
        startup_cwd,
        current_cwd,
        raw_path,
        draft_revision,
    } = effect
    else {
        return false;
    };
    let bg_cwd = current_cwd.clone();
    let bg_raw = raw_path.clone();
    let sender = sender.clone();
    tokio::spawn(async move {
        let resolved = match tokio::task::spawn_blocking(move || {
            resolve_target_directory(&bg_cwd, &bg_raw).map_err(|failure| failure.message)
        })
        .await
        {
            Ok(result) => result,
            Err(error) => {
                tracing::warn!(
                    target: "lx::agent::tool",
                    %error,
                    "manual /cd directory resolution task aborted"
                );
                Err("directory resolution task aborted".to_string())
            }
        };
        let _ = sender.send(AppEvent::AgentHost(AgentHostEvent::FinishManualCd {
            pane,
            session_id,
            workspace,
            startup_cwd,
            current_cwd,
            raw_path,
            draft_revision,
            resolved,
        }));
    });
    false
}

/// 校验证明 `key` 仍属于当前窗格正在运行且未取消的主流式轮次。
fn is_live_main_turn(state: &AppState, streams: &ChatStreams, key: &RequestKey) -> bool {
    active_assistant_id(state, key).is_some()
        && !streams
            .cancels
            .get(key)
            .is_some_and(|cancel| *cancel.borrow())
}

/// 阶段 ①：接收模型 `change_directory` 或写前自动衔接请求，校验归属后把磁盘/Git 阻塞操作放到 `spawn_blocking`。
#[allow(clippy::too_many_arguments)]
fn handle_tool_request(
    state: &AppState,
    streams: &ChatStreams,
    key: RequestKey,
    call_id: String,
    current_cwd: PathBuf,
    directory: String,
    reason: Option<String>,
    trigger: ChangeDirectoryTrigger,
    reply: oneshot::Sender<Result<ChangeDirectoryHostOutcome, HostError>>,
) -> bool {
    if !is_live_main_turn(state, streams, &key) {
        let _ = reply.send(Err(HostError::Cancelled));
        return false;
    }
    let Some(sender) = streams.event_sender.clone() else {
        let _ = reply.send(Err(HostError::Failed {
            code: "event channel unavailable".to_string(),
        }));
        return false;
    };
    let worktree_root = state
        .workspace_cwd_for_pane(key.pane)
        .or_else(|| streams.db_workspaces.get(&key).cloned())
        .or_else(|| state.chat_session_key_for_pane(key.pane));
    let bg_cwd = current_cwd.clone();
    tokio::spawn(async move {
        let blocking = tokio::task::spawn_blocking(move || {
            let resolved = resolve_target_directory(&bg_cwd, &directory);
            let siblings = worktree_root
                .and_then(|root| crate::git::list_worktrees(&root))
                .map(|list| list.entries.into_iter().map(|entry| entry.path).collect())
                .unwrap_or_default();
            (resolved, siblings)
        })
        .await;
        match blocking {
            Ok((resolved, siblings)) => {
                let _ = sender.send(AppEvent::AgentHost(
                    AgentHostEvent::FinishToolChangeDirectory {
                        key,
                        call_id,
                        current_cwd,
                        resolved,
                        reason,
                        siblings,
                        trigger,
                        reply,
                    },
                ));
            }
            Err(error) => {
                tracing::warn!(
                    target: "lx::agent::tool",
                    %error,
                    "change_directory resolution task aborted"
                );
                let _ = reply.send(Err(HostError::Failed {
                    code: "change_directory_aborted".to_string(),
                }));
            }
        }
    });
    false
}

/// 阶段 ②：路径与 sibling worktree 就绪后执行 D3 授权分类，直接提交或挂起交互审批。
#[allow(clippy::too_many_arguments)]
fn finish_tool_request(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    call_id: String,
    current_cwd: PathBuf,
    resolved: Result<PathBuf, ToolFailure>,
    reason: Option<String>,
    siblings: Vec<PathBuf>,
    trigger: ChangeDirectoryTrigger,
    reply: oneshot::Sender<Result<ChangeDirectoryHostOutcome, HostError>>,
) -> bool {
    if !is_live_main_turn(state, streams, &key) {
        let _ = reply.send(Err(HostError::Cancelled));
        return false;
    }
    let target = match resolved {
        Ok(target) => target,
        Err(failure) => {
            let _ = reply.send(Ok(ChangeDirectoryHostOutcome::Rejected(failure)));
            return false;
        }
    };
    let startup_cwd = state.workspace_cwd_for_pane(key.pane);
    let effective_sandbox = state.effective_sandbox_for_pane(key.pane);
    let Some(pane) = state.pane_anywhere(key.pane) else {
        let _ = reply.send(Err(HostError::Cancelled));
        return false;
    };
    let auth = classify_cwd_target(
        &target,
        &CwdAuthContext {
            current_cwd: &current_cwd,
            startup_cwd: startup_cwd.as_deref(),
            sibling_worktrees: &siblings,
            session_approved_dirs: &pane.lx.cwd_switch.approved_external_dirs,
            extra_writable_roots: &effective_sandbox.writable_roots,
            sandbox_mode: effective_sandbox.mode,
            sandbox_allow_all: pane.lx.sandbox_allow_all,
        },
    );
    match auth {
        CwdAuthorization::Unchanged => {
            let _ = reply.send(Ok(ChangeDirectoryHostOutcome::Unchanged {
                directory: target,
            }));
            false
        }
        CwdAuthorization::AutoAllowed => commit_tool_move(
            state,
            streams,
            persistence,
            key,
            current_cwd,
            target,
            false,
            trigger,
            reply,
        ),
        CwdAuthorization::RequiresApproval => {
            if effective_sandbox.escalation == EscalationPolicy::Never {
                let _ = reply.send(Ok(ChangeDirectoryHostOutcome::Rejected(ToolFailure::new(
                    ToolErrorCode::SandboxDenied,
                    "changing working directory to external path is not permitted under escalation=never",
                ))));
                return false;
            }
            let Some(sender) = streams.event_sender.clone() else {
                let _ = reply.send(Err(HostError::Failed {
                    code: "event channel unavailable".to_string(),
                }));
                return false;
            };
            let justification = reason
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| match &trigger {
                    ChangeDirectoryTrigger::ExplicitTool => String::new(),
                    ChangeDirectoryTrigger::AutoBeforeWrite { tool_name } => {
                        format!(
                            "Automatically switch working directory before running `{tool_name}`."
                        )
                    }
                });
            let request = SandboxApprovalRequest {
                kind: SandboxApprovalKind::ChangeDirectory,
                command: String::new(),
                from_cwd: Some(abbreviate_home(&current_cwd)),
                cwd: abbreviate_home(&target),
                justification,
                prefix_rule: None,
                additional: None,
                denial_excerpt: None,
                source: None,
            };
            let (approval_tx, approval_rx) = oneshot::channel();
            let ui_changed = super::approval::request(
                state,
                streams,
                key.clone(),
                call_id,
                request,
                approval_tx,
            );
            tokio::spawn(async move {
                match approval_rx.await {
                    Ok(Ok(SandboxApprovalDecision::Once | SandboxApprovalDecision::ForSession)) => {
                        let _ = sender.send(AppEvent::AgentHost(
                            AgentHostEvent::CompleteApprovedChangeDirectory {
                                key,
                                current_cwd,
                                target,
                                approved_by_user: true,
                                trigger,
                                reply,
                            },
                        ));
                    }
                    Ok(Ok(SandboxApprovalDecision::Denied)) => {
                        let _ =
                            reply.send(Ok(ChangeDirectoryHostOutcome::Rejected(ToolFailure::new(
                                ToolErrorCode::SandboxDenied,
                                "the user denied changing the working directory.",
                            ))));
                    }
                    Ok(Err(HostError::Cancelled)) | Err(_) => {
                        let _ = reply.send(Err(HostError::Cancelled));
                    }
                    Ok(Err(HostError::Failed { code })) => {
                        let _ = reply.send(Err(HostError::Failed { code }));
                    }
                }
            });
            ui_changed
        }
    }
}

/// 阶段 ③：持久化目录切换、同步状态（及同会话全部窗格）、重建沙箱计划并回执 `Moved`。
#[allow(clippy::too_many_arguments)]
fn commit_tool_move(
    state: &mut AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    current_cwd: PathBuf,
    target: PathBuf,
    approved_by_user: bool,
    _trigger: ChangeDirectoryTrigger,
    reply: oneshot::Sender<Result<ChangeDirectoryHostOutcome, HostError>>,
) -> bool {
    if !is_live_main_turn(state, streams, &key) {
        let _ = reply.send(Err(HostError::Cancelled));
        return false;
    }
    if !target.is_dir() {
        let _ = reply.send(Ok(ChangeDirectoryHostOutcome::Rejected(ToolFailure::new(
            ToolErrorCode::NotFound,
            format!("directory does not exist: {}", target.display()),
        ))));
        return false;
    }
    let Some(workspace) = streams
        .db_workspaces
        .get(&key)
        .cloned()
        .or_else(|| state.chat_session_key_for_pane(key.pane))
    else {
        let _ = reply.send(Err(HostError::Failed {
            code: "workspace unavailable".to_string(),
        }));
        return false;
    };
    let effective_sandbox = state.effective_sandbox_for_pane(key.pane);
    // 轮内工具切换（含显式 `change_directory` 与写前自动切换 `AutoBeforeWrite`）当轮已由工具结果/尾注告知模型，
    // 跨轮真实目录由 `<environment_context>` 增量反映；此处一律写空 `injected_prompt`，
    // 避免其后置 `sequence` 在下一轮被倒置重放为轮尾 `<system-update>` 并破坏前缀缓存。
    let commit = CwdSwitchCommit {
        session_id: key.session.clone(),
        from_cwd: current_cwd.to_string_lossy().into_owned(),
        to_cwd: target.to_string_lossy().into_owned(),
        source: CwdSwitchSource::Tool,
        injected_prompt: String::new(),
    };
    if let Err(error) = persistence.record_cwd_switch(&workspace, &commit) {
        tracing::warn!(
            target: "lx::agent::tool",
            pane = key.pane.raw(),
            session = %key.session,
            code = error.code(),
            "tool cwd switch persistence failed"
        );
        let _ = reply.send(Err(HostError::Failed {
            code: error.code().to_string(),
        }));
        return false;
    }
    let switches = persistence.cwd_switches(&workspace, &key.session);
    let changed = update::apply_session_cwd_switched(
        state,
        key.pane,
        Some(&key.session),
        &target,
        Some(&switches),
        approved_by_user,
        false,
    );
    // `record_cwd_switch` 已在同一 DB 事务内失效 Plan 旧待审单、清相对绑定并推进一次 epoch；
    // 这里统一重读 DB 权威快照同步所有同会话窗格、Daemon 与本轮 `ModelContext`。
    // 若持久化 DB 存在但回读失败，必须 fail-closed 终止本轮而不是带着旧根绑定权限继续执行。
    let work_mode_sync = if let Some(db) = persistence.database() {
        match db.session_work_mode(&key.session) {
            Ok(wm) => {
                let snap = crate::chat::work_mode::ModeSnapshot {
                    mode: wm.mode,
                    epoch: wm.epoch,
                };
                update::work_mode::sync_work_mode_across_panes(
                    state,
                    &key.session,
                    snap,
                    Some(wm.bound_docs.clone()),
                    wm.pending_review.clone(),
                );
                update::work_mode::sync_plan_doc_review_started_across_panes(
                    state,
                    &key.session,
                    wm.plan_doc_review_started,
                );
                if wm.mode == crate::chat::work_mode::WorkMode::Plan {
                    state
                        .effects
                        .push(crate::app::effects::Effect::NotifyDaemonWorkModeSync {
                            session_id: key.session.clone(),
                        });
                }
                Some((snap, wm.bound_docs))
            }
            Err(err) => {
                let _ = reply.send(Err(HostError::Failed {
                    code: format!("cwd_switch_work_mode_readback_failed: {err}"),
                }));
                return changed;
            }
        }
    } else {
        None
    };
    let rules = persistence
        .with_db(|db| db.sandbox_rules(&workspace, &key.session))
        .unwrap_or_default();
    let sandbox_plan = SandboxPlan::for_turn(&effective_sandbox, &target).with_rules(&rules);
    let _ = reply.send(Ok(ChangeDirectoryHostOutcome::Moved {
        from: current_cwd,
        to: target,
        sandbox_plan,
        work_mode_sync,
    }));
    changed
}

/// 手动 `/cd` 后台解析完成后回主事件循环收口：校验窗格与会话、落库 `<system-update>`、同步状态与弹窗格 Toast。
#[allow(clippy::too_many_arguments)]
fn finish_manual_cd(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: Option<String>,
    workspace: Option<PathBuf>,
    startup_cwd: Option<PathBuf>,
    current_cwd: PathBuf,
    _raw_path: String,
    draft_revision: u64,
    resolved: Result<PathBuf, String>,
) -> bool {
    let Some((is_lx, uses_local, current_session, messages_empty, can_send, compact_running)) =
        state.pane_anywhere(pane).map(|target| {
            (
                target.view == PaneView::Lx,
                target.lx.entry.uses_local_chat(),
                target.lx.chat.session_id.clone(),
                target.lx.chat.messages.is_empty(),
                target.lx.chat.request.can_send(),
                target.lx.compact.is_running(),
            )
        })
    else {
        return false;
    };
    if !is_lx || !uses_local || current_session != session_id {
        return false;
    }
    if messages_empty {
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Warning,
                text::LX_CD_EMPTY_MESSAGES,
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }
    let session_busy = session_id.as_deref().is_some_and(|sid| {
        state.all_pane_ids().into_iter().any(|other| {
            other != pane
                && state.pane_anywhere(other).is_some_and(|p| {
                    p.lx.chat.session_id.as_deref() == Some(sid)
                        && (!p.lx.chat.request.can_send() || p.lx.compact.is_running())
                })
        })
    });
    if !can_send || compact_running || session_busy {
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Warning,
                text::LX_CD_BUSY,
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }
    let target = match resolved {
        Ok(target) => target,
        Err(msg) => {
            update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Danger,
                    text::cwd_switch_failed_toast(&msg),
                    Some(pane),
                    Instant::now(),
                ),
            );
            return true;
        }
    };
    let actual_current = state.session_cwd_for_pane(pane).unwrap_or(current_cwd);
    let actual_mention =
        update::lx_mention_root_for_pane(state, pane).unwrap_or_else(|| actual_current.clone());
    let same_active = paths_same(&target, &actual_current);
    let same_mention = paths_same(&target, &actual_mention);
    if same_active && same_mention {
        if let Some(target_pane) = state.pane_mut_anywhere(pane)
            && target_pane.lx.revision() == draft_revision
        {
            target_pane.lx.clear();
        }
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Warning,
                text::cwd_already_in_toast(&abbreviate_home(&target)),
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }
    let effective_startup = startup_cwd.or_else(|| state.workspace_cwd_for_pane(pane));
    if let (Some(sid), Some(ws)) = (session_id.as_deref(), workspace.as_deref()) {
        let effective_sandbox = state.effective_sandbox_for_pane(pane);
        // 若 Agent 此前已通过工具切到 `target`（`same_active == true`），本次 `/cd` 仅将用户的
        // `@` 面板与引用根从 `actual_mention` 对齐到 `target`：
        // - `from_cwd` 取 `actual_mention`（满足 `from != to`，确保 `record_cwd_switch` 落库
        //   `CwdSwitchSource::User` 供 `/resume` 与 `/rewind` 恢复 `mention_cwd`，同时时间线
        //   展示 `actual_mention -> target` 而非冗余的 `target -> target`）；
        // - `injected_prompt` 置空，避免向模型注入无意义的 `target -> target` `<system-update>`。
        let (record_from, injected_prompt) = if same_active {
            (&actual_mention, String::new())
        } else {
            (
                &actual_current,
                render_cwd_switch_update(
                    &actual_current,
                    &target,
                    &effective_sandbox,
                    effective_startup.as_deref(),
                ),
            )
        };
        let commit = CwdSwitchCommit {
            session_id: sid.to_string(),
            from_cwd: record_from.to_string_lossy().into_owned(),
            to_cwd: target.to_string_lossy().into_owned(),
            source: CwdSwitchSource::User,
            injected_prompt,
        };
        if let Err(error) = persistence.record_cwd_switch(ws, &commit) {
            tracing::warn!(
                target: "lx::agent::tool",
                pane = pane.raw(),
                session = %sid,
                code = error.code(),
                "manual cwd switch persistence failed"
            );
            update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Danger,
                    text::cwd_switch_failed_toast(error.code()),
                    Some(pane),
                    Instant::now(),
                ),
            );
            return true;
        }
        let switches = persistence.cwd_switches(ws, sid);
        if let Some(target_pane) = state.pane_mut_anywhere(pane)
            && target_pane.lx.revision() == draft_revision
        {
            target_pane.lx.clear();
        }
        update::apply_session_cwd_switched(
            state,
            pane,
            Some(sid),
            &target,
            Some(&switches),
            true,
            true,
        );
        // 手动 `/cd` 与工具切换共用同一 DB 事务语义：回读并同步权威工作模式/绑定/pending 到所有窗格与 Daemon。
        if let Some(db) = persistence.database() {
            match db.session_work_mode(sid) {
                Ok(wm) => {
                    update::work_mode::sync_work_mode_across_panes(
                        state,
                        sid,
                        crate::chat::work_mode::ModeSnapshot {
                            mode: wm.mode,
                            epoch: wm.epoch,
                        },
                        Some(wm.bound_docs),
                        wm.pending_review,
                    );
                    update::work_mode::sync_plan_doc_review_started_across_panes(
                        state,
                        sid,
                        wm.plan_doc_review_started,
                    );
                    if wm.mode == crate::chat::work_mode::WorkMode::Plan {
                        state
                            .effects
                            .push(crate::app::effects::Effect::NotifyDaemonWorkModeSync {
                                session_id: sid.to_string(),
                            });
                    }
                }
                Err(err) => {
                    tracing::warn!(%err, session = sid, "manual /cd work_mode readback failed");
                    update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(
                            ToastKind::Danger,
                            "Directory changed, but failed to reload work mode state.",
                            Some(pane),
                            Instant::now(),
                        ),
                    );
                }
            }
        }
    } else {
        if let Some(target_pane) = state.pane_mut_anywhere(pane)
            && target_pane.lx.revision() == draft_revision
        {
            target_pane.lx.clear();
        }
        update::apply_session_cwd_switched(
            state,
            pane,
            session_id.as_deref(),
            &target,
            None,
            true,
            true,
        );
        if state.workspace_cwd_for_pane(pane).is_none()
            && effective_startup
                .as_deref()
                .is_some_and(|start| paths_same(&target, start))
        {
            if let Some(target_pane) = state.pane_mut_anywhere(pane) {
                target_pane.lx.cwd_switch.active_cwd = None;
                target_pane.lx.cwd_switch.mention_cwd = None;
            }
            update::sync_lx_mention_root(state, pane);
        }
    }
    update::show_lx_toast(
        state,
        pane,
        Toast::new(
            ToastKind::Default,
            text::cwd_switched_toast(&abbreviate_home(&target)),
            Some(pane),
            Instant::now(),
        ),
    );
    true
}

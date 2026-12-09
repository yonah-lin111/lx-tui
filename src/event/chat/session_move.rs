//! `/move` 会话迁移与外层工作区联动的事件编排：
//! - 后台加载双 Tab 候选（`Switched` 历史目录探测 git + `Workspaces` Active/History 去重）；
//! - 后台校验目录存在性与信任检查，未信任挂起 `Overlay::TrustWorkspace`；
//! - 信任通过后提交 DB 原子迁移、刷新窗格状态/清单并触发 `OSC 777;lx-open-workspace`；
//! - 外层 `lx-tui` 收到 `Effect::OpenWorkspaceInBackground` 后后台探测 git 并静默打开。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use tokio::sync::mpsc;

use crate::app::effects::Effect;
use crate::app::state::lx::slash::{
    RawMoveSwitched, RawMoveWorkspace, build_switched_candidates, build_workspace_candidates,
};
use crate::app::state::{
    AppState, PaneView, WorkspaceGit, home_dir, is_remote_workspace_key, workspace_label,
};
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::chat::tools::cwd::{canonical_or_self, paths_same};
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::git;
use crate::tiling::PaneId;
use crate::ui::text;

use super::ChatStreams;

fn spawn_bg(task: impl FnOnce() + Send + 'static) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(task);
    } else {
        std::thread::spawn(task);
    }
}

/// 在 `pump_chat_streams` 内分派 `/move` 与后台开区相关效应。
pub(super) fn handle_effect(
    state: &mut AppState,
    sender: &mpsc::UnboundedSender<AppEvent>,
    persistence: &Persistence,
    effect: Effect,
) -> bool {
    match effect {
        Effect::LoadMoveCandidates { pane } => {
            handle_load_candidates(state, persistence, sender, pane)
        }
        Effect::PrepareMoveSessionWorkspace {
            pane,
            session_id,
            target_path,
            repo_key,
        } => handle_prepare_move(sender, pane, session_id, target_path, repo_key),
        Effect::CommitMoveSessionWorkspace {
            pane,
            session_id,
            target_path,
            repo_key,
        } => handle_commit_move(sender, pane, session_id, target_path, repo_key),
        Effect::OpenWorkspaceInBackground { path } => handle_open_workspace_bg(sender, path),
        _ => false,
    }
}

fn handle_load_candidates(
    state: &AppState,
    persistence: &Persistence,
    sender: &mpsc::UnboundedSender<AppEvent>,
    pane: PaneId,
) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    let visited_paths = target.lx.cwd_switch.visited_history_newest_first();
    let current_repo_key = state.chat_session_key_for_pane(pane);
    let current_cwd = state
        .session_cwd_for_pane(pane)
        .or_else(|| current_repo_key.clone());

    let mut active_rows: Vec<(String, PathBuf, bool)> = persistence
        .with_db(|db| db.load_active_workspaces())
        .map(|snap| {
            snap.open
                .into_iter()
                .map(|ws| (ws.name, ws.path, ws.is_remote))
                .collect()
        })
        .unwrap_or_default();
    if !state.standalone_lx && active_rows.is_empty() {
        for ws in &state.workspaces {
            if let Some(path) = ws.cwd.clone() {
                active_rows.push((ws.name.clone(), path, ws.is_remote()));
            }
        }
    }
    let all_ws = persistence
        .with_db(|db| db.list_workspaces())
        .unwrap_or_default();
    let hidden: HashSet<PathBuf> = persistence
        .with_db(|db| db.hidden_workspace_paths())
        .unwrap_or_default();

    let sender = sender.clone();
    spawn_bg(move || {
        let home = home_dir();
        let mut git_cache: HashMap<PathBuf, Option<git::WorktreeList>> = HashMap::new();
        let mut db_names: Vec<(PathBuf, String)> = Vec::with_capacity(all_ws.len());
        for record in &all_ws {
            if !record.is_remote && !is_remote_workspace_key(&record.path) {
                db_names.push((canonical_or_self(&record.path), record.name.clone()));
            }
        }
        let lookup_name = |path: &Path| -> String {
            db_names
                .iter()
                .find(|(saved, _)| paths_same(saved, path))
                .map(|(_, name)| name.clone())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| workspace_label(path, home.as_deref()))
        };

        let mut raw_switched = Vec::with_capacity(visited_paths.len());
        for path in visited_paths {
            if path.as_os_str().is_empty() || is_remote_workspace_key(&path) || !path.is_dir() {
                continue;
            }
            let canon = canonical_or_self(&path);
            let probe = probe_git_cached(&canon, &mut git_cache);
            let (repo_key, git_branch) = match probe {
                Some((checkout, _)) => (checkout.repo_root, checkout.branch),
                None => (canon.clone(), None),
            };
            raw_switched.push(RawMoveSwitched {
                name: lookup_name(&canon),
                target_path: canon,
                repo_key,
                git_branch,
            });
        }
        let switched = build_switched_candidates(
            raw_switched,
            current_repo_key.as_deref(),
            current_cwd.as_deref(),
        );

        let mut raw_active = Vec::with_capacity(active_rows.len());
        for (name, path, is_remote) in active_rows {
            if is_remote || is_remote_workspace_key(&path) || !path.is_dir() {
                continue;
            }
            let canon = canonical_or_self(&path);
            let probe = probe_git_cached(&canon, &mut git_cache);
            let (git_repo_root, git_main_name, git_main_branch) = match probe {
                Some((checkout, is_exact_checkout)) if is_exact_checkout => (
                    Some(checkout.repo_root.clone()),
                    Some(lookup_name(&checkout.repo_root)),
                    checkout.main_branch.or(checkout.branch),
                ),
                Some((checkout, false)) => (None, None, checkout.branch),
                _ => (None, None, None),
            };
            let display_name = if name.trim().is_empty() {
                workspace_label(&canon, home.as_deref())
            } else {
                name
            };
            raw_active.push(RawMoveWorkspace {
                name: display_name,
                path: canon,
                is_remote: false,
                git_repo_root,
                git_main_name,
                git_main_branch,
            });
        }

        let mut raw_history = Vec::with_capacity(all_ws.len());
        for record in all_ws {
            if record.is_remote || is_remote_workspace_key(&record.path) || !record.path.is_dir() {
                continue;
            }
            let canon = canonical_or_self(&record.path);
            let is_hidden = hidden.contains(&record.path)
                || hidden.contains(&canon)
                || hidden.iter().any(|h| paths_same(h, &canon));
            if is_hidden {
                continue;
            }
            let probe = probe_git_cached(&canon, &mut git_cache);
            let (git_repo_root, git_main_name, git_main_branch) = match probe {
                Some((checkout, is_exact_checkout)) if is_exact_checkout => (
                    Some(checkout.repo_root.clone()),
                    Some(lookup_name(&checkout.repo_root)),
                    checkout.main_branch.or(checkout.branch),
                ),
                Some((checkout, false)) => (None, None, checkout.branch),
                _ => (None, None, None),
            };
            let display_name = if record.name.trim().is_empty() {
                workspace_label(&canon, home.as_deref())
            } else {
                record.name
            };
            raw_history.push(RawMoveWorkspace {
                name: display_name,
                path: canon,
                is_remote: false,
                git_repo_root,
                git_main_name,
                git_main_branch,
            });
        }
        let workspaces = build_workspace_candidates(
            raw_active,
            raw_history,
            current_repo_key.as_deref(),
            current_cwd.as_deref(),
        );
        let _ = sender.send(AppEvent::MoveCandidatesLoaded {
            pane,
            switched,
            workspaces,
        });
    });
    false
}

/// 探测并缓存 `canon` 的 git worktree 归属；返回 `(Checkout, 是否为 repo_root/worktree 根目录)`。
fn probe_git_cached(
    canon: &Path,
    cache: &mut HashMap<PathBuf, Option<git::WorktreeList>>,
) -> Option<(git::Checkout, bool)> {
    let list = if let Some(cached) = cache.get(canon) {
        cached.clone()?
    } else {
        let probed = git::list_worktrees(canon);
        if let Some(ref list) = probed {
            cache.insert(list.repo_root.clone(), Some(list.clone()));
            for entry in &list.entries {
                cache.insert(entry.path.clone(), Some(list.clone()));
            }
        }
        cache.insert(canon.to_path_buf(), probed.clone());
        probed?
    };
    let checkout = git::checkout(&list, canon)?;
    let exact = paths_same(&checkout.checkout_path, canon);
    Some((checkout, exact))
}

fn handle_prepare_move(
    sender: &mpsc::UnboundedSender<AppEvent>,
    pane: PaneId,
    session_id: String,
    target_path: PathBuf,
    repo_key: PathBuf,
) -> bool {
    let sender = sender.clone();
    spawn_bg(move || {
        let outcome = if !target_path.is_dir() {
            Err(text::TOAST_DIRECTORY_NOT_FOUND.to_string())
        } else {
            Ok(())
        };
        let (canon_target, canon_repo) = if outcome.is_ok() {
            let canon_target = canonical_or_self(&target_path);
            let canon_repo = match git::query_worktrees(&canon_target) {
                git::WorktreeQuery::Repository(list) => git::checkout(&list, &canon_target)
                    .map_or_else(
                        || {
                            if repo_key.is_dir() {
                                canonical_or_self(&repo_key)
                            } else {
                                canon_target.clone()
                            }
                        },
                        |c| c.repo_root,
                    ),
                git::WorktreeQuery::NotRepository => canon_target.clone(),
                git::WorktreeQuery::Failed => {
                    if repo_key.is_dir() {
                        canonical_or_self(&repo_key)
                    } else {
                        canon_target.clone()
                    }
                }
            };
            (canon_target, canon_repo)
        } else {
            (target_path, repo_key)
        };
        let _ = sender.send(AppEvent::MoveSessionPrepared {
            pane,
            session_id,
            target_path: canon_target,
            repo_key: canon_repo,
            outcome,
        });
    });
    false
}

fn handle_commit_move(
    sender: &mpsc::UnboundedSender<AppEvent>,
    pane: PaneId,
    session_id: String,
    target_path: PathBuf,
    repo_key: PathBuf,
) -> bool {
    let sender = sender.clone();
    spawn_bg(move || {
        if !target_path.is_dir() {
            let _ = sender.send(AppEvent::MoveSessionCommitReady {
                pane,
                session_id,
                target_path,
                repo_key,
                resolved_git: None,
                open_workspace_osc: None,
                outcome: Err(text::TOAST_DIRECTORY_NOT_FOUND.to_string()),
            });
            return;
        }
        let canon_target = canonical_or_self(&target_path);
        let canon_repo = if repo_key.is_dir() {
            canonical_or_self(&repo_key)
        } else {
            canon_target.clone()
        };
        let resolved_git = match crate::event::git::resolve_workspace_git(&canon_target) {
            update::GitRefresh::Resolved(r) => r.checkout,
            update::GitRefresh::Failed => None,
        };
        let final_repo = resolved_git
            .as_ref()
            .map_or_else(|| canon_repo.clone(), |g| g.repo_root.clone());
        let open_workspace_osc = if resolved_git
            .as_ref()
            .is_some_and(|g| g.is_linked && paths_same(&g.checkout_path, &canon_target))
        {
            Some(canon_target.clone())
        } else {
            Some(final_repo.clone())
        };
        let _ = sender.send(AppEvent::MoveSessionCommitReady {
            pane,
            session_id,
            target_path: canon_target,
            repo_key: final_repo,
            resolved_git,
            open_workspace_osc,
            outcome: Ok(()),
        });
    });
    false
}

fn handle_open_workspace_bg(sender: &mpsc::UnboundedSender<AppEvent>, path: PathBuf) -> bool {
    let sender = sender.clone();
    spawn_bg(move || {
        if !path.is_dir() {
            return;
        }
        let canon = canonical_or_self(&path);
        let git = match crate::event::git::resolve_workspace_git(&canon) {
            update::GitRefresh::Resolved(r) => r.checkout,
            update::GitRefresh::Failed => None,
        };
        let _ = sender.send(AppEvent::BackgroundWorkspaceReady { path: canon, git });
    });
    false
}

/// 准备阶段回投：目标不存在弹窗格错误，未信任弹 `Overlay::TrustWorkspace`，已信任立即派发提交。
pub(crate) fn on_prepared(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: String,
    target_path: PathBuf,
    repo_key: PathBuf,
    outcome: Result<(), String>,
) {
    if let Err(msg) = outcome {
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Danger,
                text::move_ws::move_failed_toast(&msg),
                Some(pane),
                Instant::now(),
            ),
        );
        return;
    }
    let valid = state.pane_anywhere(pane).is_some_and(|target| {
        target.view == PaneView::Lx
            && target.lx.entry.uses_local_chat()
            && target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
    });
    if !valid {
        return;
    }
    if persistence.is_trusted(&repo_key) || persistence.is_trusted(&target_path) {
        state.effects.push(Effect::CommitMoveSessionWorkspace {
            pane,
            session_id,
            target_path,
            repo_key,
        });
    } else {
        update::begin_move_session_trust_prompt(state, pane, session_id, target_path, repo_key);
    }
}

/// 提交阶段回投：执行 DB 原子迁移、刷新 `lx` 清单与状态、安排外层 `OSC 777;lx-open-workspace`。
#[allow(clippy::too_many_arguments)]
pub(crate) fn on_commit_ready(
    state: &mut AppState,
    chat_streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: String,
    target_path: PathBuf,
    repo_key: PathBuf,
    resolved_git: Option<WorkspaceGit>,
    open_workspace_osc: Option<PathBuf>,
    outcome: Result<(), String>,
) {
    if let Err(msg) = outcome {
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Danger,
                text::move_ws::move_failed_toast(&msg),
                Some(pane),
                Instant::now(),
            ),
        );
        return;
    }
    let valid = state.pane_anywhere(pane).is_some_and(|target| {
        target.view == PaneView::Lx
            && target.lx.entry.uses_local_chat()
            && target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
            && !target.lx.chat.request.is_busy()
            && !target.lx.compact.is_running()
            && !state.daemon.active_sessions.contains_key(&session_id)
    });
    if !valid {
        update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Warning,
                text::move_ws::LX_MOVE_BUSY,
                Some(pane),
                Instant::now(),
            ),
        );
        return;
    }
    let result = match persistence.move_session_workspace(&session_id, &repo_key, &target_path) {
        Ok(result) => result,
        Err(error) => {
            update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Danger,
                    text::move_ws::move_failed_toast(error.code()),
                    Some(pane),
                    Instant::now(),
                ),
            );
            return;
        }
    };
    let switches = persistence.cwd_switches(&result.new_workspace, &session_id);
    update::apply_session_moved(
        state,
        pane,
        &session_id,
        &result.new_workspace,
        &result.to_cwd,
        resolved_git,
        &switches,
        open_workspace_osc,
    );
    crate::event::inventory::refresh_agents_md(state, persistence);
    crate::event::inventory::refresh_mcp_root(state, persistence, &result.new_workspace);
    crate::event::inventory::refresh_subagent_mentions(state, persistence);
    if let Some(sender) = chat_streams.event_sender() {
        crate::event::inventory::spawn_skills_preload(state, persistence, sender);
    }
    state.sync_lx_inventory();
}

/// 外层 `lx-tui` 收到后台工作区探测结果后静默追加工作区（已信任且未打开时）。
pub(crate) fn on_background_workspace_ready(
    state: &mut AppState,
    persistence: &Persistence,
    path: PathBuf,
    git: Option<WorkspaceGit>,
) {
    let trusted = persistence.database().is_none()
        || persistence.is_trusted(&path)
        || git
            .as_ref()
            .is_some_and(|g| persistence.is_trusted(&g.repo_root));
    if !trusted {
        tracing::debug!(path = %path.display(), "ignoring lx-open-workspace for untrusted path");
        return;
    }
    update::open_workspace_in_background(state, path, git);
}

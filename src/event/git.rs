//! git 后台查询：工作区元数据与信任仓库根解析的执行与投递。

use tokio::sync::mpsc;

use crate::app::state::{AppState, WorkspaceGit};
use crate::app::update;
use crate::git;

use super::AppEvent;

/// 发起工作区元数据查询与信任仓库根解析；结果经 `AppEvent` 回投主循环。
pub fn pump_git_queries(state: &mut AppState, sender: &mpsc::UnboundedSender<AppEvent>) {
    for cwd in update::take_git_requests(state) {
        let sender = sender.clone();
        tokio::task::spawn_blocking(move || {
            let result = match git::query_worktrees(&cwd) {
                git::WorktreeQuery::Repository(list) => match git::checkout(&list, &cwd) {
                    Some(checkout) => update::GitRefresh::Resolved(update::ResolvedWorkspaceGit {
                        checkout: Some(WorkspaceGit {
                            repo_root: checkout.repo_root,
                            checkout_path: checkout.checkout_path,
                            is_linked: checkout.is_linked,
                            branch: checkout.branch,
                            main_branch: checkout.main_branch,
                        }),
                        repo_root: Some(list.repo_root),
                        worktrees: list.entries,
                    }),
                    // 列表成功但 cwd 不落在任何 checkout（符号链接/挂载差异等）：状态未知。
                    None => update::GitRefresh::Failed,
                },
                git::WorktreeQuery::NotRepository => {
                    update::GitRefresh::Resolved(update::ResolvedWorkspaceGit {
                        checkout: None,
                        repo_root: None,
                        worktrees: Vec::new(),
                    })
                }
                git::WorktreeQuery::Failed => {
                    tracing::warn!(cwd = %cwd.display(), "git workspace metadata query failed");
                    update::GitRefresh::Failed
                }
            };
            let _ = sender.send(AppEvent::GitRefreshed { cwd, result });
        });
    }

    for resolution in update::take_trust_resolutions(state) {
        let sender = sender.clone();
        tokio::task::spawn_blocking(move || {
            // 非仓库路径回退自身（此时信任目标就是该路径）。
            let root = git::list_worktrees(&resolution.path)
                .map_or_else(|| resolution.path.clone(), |list| list.repo_root);
            let _ = sender.send(AppEvent::TrustRootResolved {
                path: resolution.path,
                root,
                trigger: resolution.trigger,
            });
        });
    }
}

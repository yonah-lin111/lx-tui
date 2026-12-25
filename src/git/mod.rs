//! Git 查询：`git worktree list --porcelain` 的执行与解析，以及撤销所需的 blob 快照。
//!
//! 唯一执行 git 命令的模块；由事件层在后台线程调用，app 只接收转换后的纯数据。

pub(crate) mod review;
mod snapshot;
pub use snapshot::{WorktreeIdentity, identify, read_blob, write_blob};

use std::path::{Path, PathBuf};
use std::process::Command;

/// 一条 worktree 记录；`path` 已尽力规范化（canonicalize）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub path: PathBuf,
    /// 分支短名（`refs/heads/` 前缀已剥离）；detached 或 bare 为 None。
    pub branch: Option<String>,
    pub is_bare: bool,
}

/// 一个仓库的全部 worktree；首项为主 checkout（git 保证输出顺序）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeList {
    pub repo_root: PathBuf,
    pub entries: Vec<WorktreeEntry>,
}

/// cwd 所在 checkout 的元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    pub repo_root: PathBuf,
    pub checkout_path: PathBuf,
    pub is_linked: bool,
    pub branch: Option<String>,
    /// 仓库主 checkout（列表首项）的分支；linked worktree 的状态栏展示用。
    pub main_branch: Option<String>,
}

/// worktree 查询结果：区分“确认不是仓库”和“查询失败”。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeQuery {
    Repository(WorktreeList),
    /// git 明确报告当前路径不是仓库（正常结果，按无分支处理）。
    NotRepository,
    /// git 缺失、IO/解析错误或状态未知；调用方不应据此判定无分支。
    Failed,
}

/// 查询 cwd 所属仓库；保留“非仓库”与“查询失败”的区别。
pub fn query_worktrees(cwd: &Path) -> WorktreeQuery {
    let output = match Command::new("git")
        // 固定英文输出：下面用 stderr 区分“非仓库”与“查询失败”，不能受用户 locale 影响。
        .env("LC_ALL", "C")
        .arg("-C")
        .arg(cwd)
        .args(["worktree", "list", "--porcelain"])
        .output()
    {
        Ok(output) => output,
        Err(_) => return WorktreeQuery::Failed,
    };
    if !output.status.success() {
        // git 对非仓库固定报 "not a git repository"；其它非零退出按失败处理。
        let stderr = String::from_utf8_lossy(&output.stderr);
        return if stderr.contains("not a git repository") {
            WorktreeQuery::NotRepository
        } else {
            WorktreeQuery::Failed
        };
    }
    let Ok(text) = String::from_utf8(output.stdout) else {
        return WorktreeQuery::Failed;
    };
    let mut entries = parse_worktree_list(&text);
    for entry in &mut entries {
        entry.path = canonical_or_raw(&entry.path);
    }
    let Some(repo_root) = entries.first().map(|entry| entry.path.clone()) else {
        return WorktreeQuery::Failed;
    };
    WorktreeQuery::Repository(WorktreeList { repo_root, entries })
}

/// 查询 cwd 所属仓库的全部 worktree；非仓库、git 缺失或命令失败返回 None。
pub fn list_worktrees(cwd: &Path) -> Option<WorktreeList> {
    match query_worktrees(cwd) {
        WorktreeQuery::Repository(list) => Some(list),
        WorktreeQuery::NotRepository | WorktreeQuery::Failed => None,
    }
}

/// cwd 落在列表中的哪个 checkout；取路径前缀最长者（防御嵌套）。
pub fn checkout(list: &WorktreeList, cwd: &Path) -> Option<Checkout> {
    let mut best: Option<(usize, &WorktreeEntry)> = None;
    for (index, entry) in list.entries.iter().enumerate() {
        if !cwd.starts_with(&entry.path) {
            continue;
        }
        let longer = best.is_none_or(|(_, current)| {
            entry.path.as_os_str().len() > current.path.as_os_str().len()
        });
        if longer {
            best = Some((index, entry));
        }
    }
    let (index, entry) = best?;
    Some(Checkout {
        repo_root: list.repo_root.clone(),
        checkout_path: entry.path.clone(),
        is_linked: index > 0,
        branch: entry.branch.clone(),
        main_branch: list.entries.first().and_then(|main| main.branch.clone()),
    })
}

/// cwd 所处 linked worktree 的根；主 checkout、非仓库或 git 失败返回 None。
///
/// 开发库据此隔离：不同分支的 worktree 可能跑着 Schema 版本不兼容的构建。
pub fn linked_worktree_root(cwd: &Path) -> Option<PathBuf> {
    let cwd = canonical_or_raw(cwd);
    let list = list_worktrees(&cwd)?;
    let checkout = checkout(&list, &cwd)?;
    checkout.is_linked.then_some(checkout.checkout_path)
}

/// 解析当前进程开发期数据库隔离根：
/// 1. 优先检查编译来源目录（`CARGO_MANIFEST_DIR`）：若当前二进制是从 linked worktree 编译出来的，
///    无论在何目录启动都锁定该 worktree 的隔离库，绝不写入主 checkout 的 `~/.lx-t-dev/db/lx.db`；
/// 2. 若二进制来自主 checkout（或源码目录已不存在），再回退按运行目录 `cwd` 判定。
pub fn dev_database_worktree(cwd: &Path) -> Option<PathBuf> {
    dev_database_worktree_with(Some(Path::new(env!("CARGO_MANIFEST_DIR"))), cwd)
}

/// 可测版本：允许注入编译来源目录与运行目录。
pub(crate) fn dev_database_worktree_with(
    manifest_dir: Option<&Path>,
    cwd: &Path,
) -> Option<PathBuf> {
    if let Some(dir) = manifest_dir
        && dir.is_dir()
        && let Some(worktree) = linked_worktree_root(dir)
    {
        return Some(worktree);
    }
    linked_worktree_root(cwd)
}

/// 解析 porcelain 输出；空行分隔记录，路径保持原文。
pub fn parse_worktree_list(text: &str) -> Vec<WorktreeEntry> {
    let mut entries: Vec<WorktreeEntry> = Vec::new();
    for line in text.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            entries.push(WorktreeEntry {
                path: PathBuf::from(path),
                branch: None,
                is_bare: false,
            });
            continue;
        }
        let Some(entry) = entries.last_mut() else {
            continue;
        };
        if let Some(reference) = line.strip_prefix("branch ") {
            entry.branch = reference
                .strip_prefix("refs/heads/")
                .map(str::to_string)
                .or_else(|| (!reference.is_empty()).then(|| reference.to_string()));
        } else if line == "bare" {
            entry.is_bare = true;
        }
    }
    entries
}

/// 尽力规范化路径；失败保留原路径。
pub fn canonical_or_raw(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests;

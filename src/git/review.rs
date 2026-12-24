//! 只读 Git 探测辅助：为 `/review` 面板提供默认基线分支、本地分支列表与最近提交列表。
//!
//! 仅执行只读 `git` 子命令，绝不修改仓库或索引状态。

use std::path::Path;
use std::process::Command;

/// 探测仓库默认基线分支（优先 `origin/HEAD`，其次本地 `main` / `master`）。
pub(crate) fn detect_default_base_branch(cwd: &Path) -> Option<String> {
    if let Some(raw) = run_git_readonly(
        cwd,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    ) {
        let stripped = raw.trim().strip_prefix("origin/").unwrap_or(raw.trim());
        if !stripped.is_empty() {
            return Some(stripped.to_string());
        }
    }
    for candidate in ["main", "master"] {
        if run_git_readonly(
            cwd,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{candidate}"),
            ],
        )
        .is_some()
        {
            return Some(candidate.to_string());
        }
    }
    None
}

/// 按最近提交时间倒序列出本地分支（最多 `limit` 条）。
pub(crate) fn list_local_branches(cwd: &Path, limit: usize) -> Vec<String> {
    let Some(raw) = run_git_readonly(
        cwd,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)",
            "refs/heads/",
        ],
    ) else {
        return Vec::new();
    };
    parse_branch_lines(&raw, limit)
}

/// 列出最近 `limit` 条提交 `(short_sha, subject)`。
pub(crate) fn list_recent_commits(cwd: &Path, limit: usize) -> Vec<(String, String)> {
    let count = limit.max(1).to_string();
    let Some(raw) = run_git_readonly(cwd, &["log", "-n", &count, "--format=%h\t%s"]) else {
        return Vec::new();
    };
    parse_commit_lines(&raw, limit)
}

pub(crate) fn parse_branch_lines(raw: &str, limit: usize) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(limit)
        .map(ToOwned::to_owned)
        .collect()
}

pub(crate) fn parse_commit_lines(raw: &str, limit: usize) -> Vec<(String, String)> {
    raw.lines()
        .filter_map(|line| {
            let (sha, subject) = line.split_once('\t')?;
            let sha = sha.trim();
            if sha.is_empty() {
                return None;
            }
            Some((sha.to_string(), subject.trim().to_string()))
        })
        .take(limit)
        .collect()
}

fn run_git_readonly(cwd: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

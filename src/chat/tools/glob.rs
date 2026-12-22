//! `glob` 工具：按文件名/路径通配模式快速查找文件，尊重 `.gitignore` 规则。
//!
//! 对齐 Claude Code / OpenCode 的 `Glob` 工具：
//! - 默认从冻结的工作区 cwd 出发；可用 `path` 指定其他目录（显式绝对路径允许跨工作区）；
//! - 复用 `ignore::WalkBuilder` + `ignore::overrides::OverrideBuilder`，不依赖外部 `find`/`fd`；
//! - `.git/` 与 `.jj/` 始终排除；`.gitignore` / `.ignore` 在 git 仓库内生效；
//! - 命中文件按修改时间降序（最新修改优先，同时间戳按路径字典序）返回，超过 `limit` 或遍历上限显式标记 `truncated`。

use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

use ignore::WalkBuilder;

use super::args::Args;
use super::path;
use super::types::{ToolContext, ToolErrorCode, ToolExecutionResult, ToolFailure, ToolResult};
use super::{MAX_GLOB_FILES_SCANNED, MAX_GLOB_RESULTS, MAX_GLOB_RESULTS_CAP, SEARCH_TIMEOUT};

/// `glob` 允许的参数集合。
const ALLOWED: [&str; 3] = ["pattern", "path", "limit"];

/// 遍历深度上限（与 `search` 一致）。
const MAX_DEPTH: usize = 32;

/// VCS 目录名：始终排除。
const VCS_DIRS: [&str; 2] = [".git", ".jj"];

/// 执行 `glob` 工具。
pub(crate) fn run(ctx: &ToolContext, arguments_json: &str) -> ToolResult<ToolExecutionResult> {
    let args = Args::parse(arguments_json, &ALLOWED)?;
    let raw_pattern = args.required_str("pattern")?.trim();
    let pattern = raw_pattern.strip_prefix("./").unwrap_or(raw_pattern);
    if pattern.is_empty() {
        return Err(ToolFailure::invalid("'pattern' must not be empty"));
    }
    if pattern.starts_with('!') {
        return Err(ToolFailure::new(
            ToolErrorCode::PatternInvalid,
            format!("negation-only glob pattern '{pattern}' is not supported"),
        ));
    }
    let raw_path = args.optional_str("path")?;
    let limit = args
        .optional_positive("limit")?
        .unwrap_or(MAX_GLOB_RESULTS)
        .min(MAX_GLOB_RESULTS_CAP);

    let root = match raw_path {
        Some(raw) => path::resolve(ctx, raw)?,
        None => path::resolve(ctx, ".")?,
    };
    let meta = std::fs::metadata(&root).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ToolFailure::new(
                ToolErrorCode::NotFound,
                format!("{} does not exist", root.display()),
            )
        } else {
            ToolFailure::new(
                ToolErrorCode::Io,
                format!("cannot access {}: {error}", root.display()),
            )
        }
    })?;
    if !meta.is_dir() {
        return Err(ToolFailure::new(
            ToolErrorCode::NotADirectory,
            format!("{} is not a directory", root.display()),
        ));
    }

    let mut override_builder = ignore::overrides::OverrideBuilder::new(&root);
    override_builder.add(pattern).map_err(|error| {
        ToolFailure::new(
            ToolErrorCode::PatternInvalid,
            format!("invalid glob pattern '{pattern}': {error}"),
        )
    })?;
    let overrides = override_builder.build().map_err(|error| {
        ToolFailure::new(
            ToolErrorCode::PatternInvalid,
            format!("invalid glob pattern '{pattern}': {error}"),
        )
    })?;

    let deadline = Instant::now() + SEARCH_TIMEOUT;
    let mut walk_builder = WalkBuilder::new(&root);
    // 注意：不能将 `overrides` 传给 `WalkBuilder::overrides(...)`，否则正向白名单会
    // 覆盖 `.gitignore`/`.ignore`；改为与 `search.rs` 一致在遍历后按相对路径过滤。
    walk_builder
        .hidden(false)
        .parents(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .ignore(true)
        .require_git(true)
        .max_depth(Some(MAX_DEPTH))
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            !is_vcs_dir(entry.file_name())
        });

    let mut matched: Vec<(PathBuf, SystemTime)> = Vec::new();
    let mut files_scanned = 0usize;
    let mut truncated = false;

    for entry_res in walk_builder.build() {
        if Instant::now() >= deadline {
            truncated = true;
            break;
        }
        let Ok(entry) = entry_res else {
            continue;
        };
        if entry.depth() == 0 {
            continue;
        }
        if entry.depth() >= MAX_DEPTH && entry.file_type().is_some_and(|ft| ft.is_dir()) {
            truncated = true;
        }
        let is_candidate = entry
            .file_type()
            .is_some_and(|ft| ft.is_file() || ft.is_symlink());
        if !is_candidate {
            continue;
        }
        files_scanned += 1;
        if files_scanned > MAX_GLOB_FILES_SCANNED {
            truncated = true;
            break;
        }
        let p = entry.into_path();
        // 仅保留常规文件及指向文件的有效符号链接（跳过目录软链与悬空/循环软链）。
        let Ok(file_meta) = std::fs::metadata(&p) else {
            continue;
        };
        if !file_meta.is_file() {
            continue;
        }
        let rel = p.strip_prefix(&root).unwrap_or(&p);
        if !overrides.matched(rel, false).is_whitelist() {
            continue;
        }
        let mtime = file_meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        matched.push((p, mtime));
    }

    // 修改时间降序（最近修改的文件优先），同时间戳按路径字典序保证确定性。
    matched.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let total_matched = matched.len();
    if matched.len() > limit {
        matched.truncate(limit);
        truncated = true;
    }

    let paths: Vec<PathBuf> = matched.into_iter().map(|(p, _)| p).collect();
    // 把 glob 命中的路径登记为已知路径，避免后续写操作误报未接触文件。
    if let Some(reads) = ctx.reads.as_ref() {
        for p in &paths {
            reads.seed_known_path(&ctx.cwd, &p.to_string_lossy());
        }
    }

    Ok(ToolExecutionResult::Glob {
        root,
        pattern: pattern.to_string(),
        paths,
        total_matched,
        truncated,
        files_scanned,
    })
}

fn is_vcs_dir(name: &OsStr) -> bool {
    name.to_str().is_some_and(|text| VCS_DIRS.contains(&text))
}

#[cfg(test)]
mod tests;

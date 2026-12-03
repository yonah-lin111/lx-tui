//! 本地 Agent 历史会话只读发现（Lx / OpenCode / Codex / Claude / Antigravity）。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::db::external_agents::{
    ExternalSessionRow, is_same_or_under_normalized_path, list_agy_sessions_in_scope,
    list_lx_sessions_at, list_opencode_sessions_in_scope, normalize_fs_path, parse_utc_datetime_ms,
};
use crate::detect::AgentKind;

use super::AgentSessionSummary;

/// 单次最多返回的历史会话数量。
pub const MAX_DISCOVERED_SESSIONS: usize = 100;
/// 尾部 history.jsonl 最大读取字节数（2 MiB，避免超大文件拖慢轮询）。
const HISTORY_TAIL_BYTES: u64 = 2 * 1024 * 1024;
/// Codex sessions 目录扫描文件上限（排序前预截断，防止海量文件全扫）。
const MAX_CODEX_SCAN_FILES: usize = 1000;
/// 单文件标题探测最多读取行数（覆盖前置系统上下文与首条真实用户消息）。
const MAX_FILE_PROBE_LINES: usize = 80;

/// 按 Agent 种类与工作区路径只读发现本地会话列表（按活跃时间倒序，最多 100 条）。
pub fn discover_sessions(
    kind: AgentKind,
    workspace_cwd: &Path,
    lx_db_path: Option<&Path>,
) -> Vec<AgentSessionSummary> {
    let linked = if kind == AgentKind::Lx {
        Vec::new()
    } else {
        resolve_main_linked_worktrees(workspace_cwd)
    };
    discover_sessions_with_linked_worktrees(kind, workspace_cwd, &linked, lx_db_path)
}

/// 按预先解析好的 linked worktree 列表执行只读会话发现（供后台多分组同步复用来避免重复调用 git 并按工作区隔离过滤）。
pub fn discover_sessions_with_linked_worktrees(
    kind: AgentKind,
    workspace_cwd: &Path,
    linked_worktrees: &[PathBuf],
    lx_db_path: Option<&Path>,
) -> Vec<AgentSessionSummary> {
    let Some(home) = crate::platform::home_dir() else {
        return if kind == AgentKind::Lx {
            let Some(db_path) = lx_db_path else {
                return Vec::new();
            };
            let key = resolve_lx_workspace_key(workspace_cwd);
            discover_lx_sessions_at(db_path, &key, MAX_DISCOVERED_SESSIONS)
        } else {
            Vec::new()
        };
    };

    match kind {
        AgentKind::Lx => {
            let Some(db_path) = lx_db_path else {
                return Vec::new();
            };
            let key = resolve_lx_workspace_key(workspace_cwd);
            discover_lx_sessions_at(db_path, &key, MAX_DISCOVERED_SESSIONS)
        }
        AgentKind::OpenCode => {
            let db_path = home.join(".local/share/opencode/opencode.db");
            discover_opencode_sessions_in_scope(
                &db_path,
                workspace_cwd,
                linked_worktrees,
                MAX_DISCOVERED_SESSIONS,
            )
        }
        AgentKind::Codex => {
            let sessions_dir = home.join(".codex/sessions");
            let history_path = home.join(".codex/history.jsonl");
            discover_codex_sessions_in_scope(
                &sessions_dir,
                Some(history_path.as_path()),
                workspace_cwd,
                linked_worktrees,
                MAX_DISCOVERED_SESSIONS,
            )
        }
        AgentKind::Claude => {
            let projects_dir = home.join(".claude/projects");
            let history_path = home.join(".claude/history.jsonl");
            discover_claude_sessions_in_scope(
                &projects_dir,
                Some(history_path.as_path()),
                workspace_cwd,
                linked_worktrees,
                MAX_DISCOVERED_SESSIONS,
            )
        }
        AgentKind::Antigravity => {
            let db_path = home.join(".gemini/antigravity-cli/conversation_summaries.db");
            let history_path = home.join(".gemini/antigravity-cli/history.jsonl");
            discover_agy_sessions_in_scope(
                &db_path,
                Some(history_path.as_path()),
                workspace_cwd,
                linked_worktrees,
                MAX_DISCOVERED_SESSIONS,
            )
        }
    }
}

/// 读取 Claude Code 活跃进程的 PID 会话映射 `~/.claude/sessions/<pid>.json`。
pub fn discover_claude_pid_session(pid: u32) -> Option<String> {
    let home = crate::platform::home_dir()?;
    discover_claude_pid_session_at(&home.join(".claude/sessions"), pid)
}

/// 可注入目录版 Claude PID 会话读取（单元测试用）。
pub fn discover_claude_pid_session_at(sessions_dir: &Path, pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let path = sessions_dir.join(format!("{pid}.json"));
    let text = std::fs::read_to_string(path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&text).ok()?;
    val.get("sessionId")
        .or_else(|| val.get("session_id"))
        .and_then(|v| v.as_str())
        .and_then(super::sanitize_session_id)
}

/// 读取 Claude Code 活跃进程的实时 `cwd`（`~/.claude/sessions/<pid>.json`）。
pub fn discover_claude_pid_cwd(pid: u32) -> Option<PathBuf> {
    let home = crate::platform::home_dir()?;
    discover_claude_pid_cwd_at(&home.join(".claude/sessions"), pid)
}

/// 可注入目录版 Claude PID 工作目录读取。
pub fn discover_claude_pid_cwd_at(sessions_dir: &Path, pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    let path = sessions_dir.join(format!("{pid}.json"));
    let text = std::fs::read_to_string(path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&text).ok()?;
    val.get("cwd")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// 读取 Codex 指定会话的最新 rollout `cwd`。
pub fn discover_codex_session_cwd(session_id: &str) -> Option<PathBuf> {
    let home = crate::platform::home_dir()?;
    discover_codex_session_cwd_at(&home.join(".codex/sessions"), session_id)
}

/// 可注入目录版 Codex 会话 `cwd` 读取。
pub fn discover_codex_session_cwd_at(sessions_dir: &Path, session_id: &str) -> Option<PathBuf> {
    if !sessions_dir.is_dir() {
        return None;
    }
    let mut files: Vec<(i64, PathBuf)> = Vec::new();
    collect_jsonl_files(sessions_dir, 0, 4, &mut files);
    files.sort_by_key(|item| std::cmp::Reverse(item.0));
    files.truncate(MAX_CODEX_SCAN_FILES);
    for (_, path) in files {
        let Some((id, cwd, _)) = parse_codex_rollout_meta(&path) else {
            continue;
        };
        if id == session_id && !cwd.trim().is_empty() {
            return Some(PathBuf::from(cwd));
        }
    }
    None
}

/// Lx 会话发现：linked worktree 归位到主 checkout（与 `/resume` 列表口径一致）。
fn resolve_lx_workspace_key(workspace_cwd: &Path) -> PathBuf {
    crate::git::list_worktrees(workspace_cwd)
        .map(|list| list.repo_root)
        .unwrap_or_else(|| workspace_cwd.to_path_buf())
}

/// 解析指定目录的 Git worktree 角色：返回 `(is_linked, main_linked_worktrees)`。
///
/// 仅当处于非 bare 主 checkout 时返回同仓库所有存活的 linked worktree 路径；
/// 子 worktree、bare 仓库或非 Git 目录不展开（子 worktree 保持独立隔离）。
pub fn resolve_git_worktree_scope(workspace_cwd: &Path) -> (bool, Vec<PathBuf>) {
    let cwd = crate::git::canonical_or_raw(workspace_cwd);
    let Some(list) = crate::git::list_worktrees(&cwd) else {
        return (false, Vec::new());
    };
    let Some(checkout) = crate::git::checkout(&list, &cwd) else {
        return (false, Vec::new());
    };
    if checkout.is_linked {
        return (true, Vec::new());
    }
    if list.entries.first().is_some_and(|entry| entry.is_bare) {
        return (false, Vec::new());
    }
    let repo_dir_exists = list.repo_root.is_dir();
    let root_norm = normalize_fs_path(&list.repo_root);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in list.entries {
        if entry.is_bare || (repo_dir_exists && !entry.path.is_dir()) {
            continue;
        }
        let norm = normalize_fs_path(&entry.path);
        if norm.is_empty() || norm == root_norm || !seen.insert(norm) {
            continue;
        }
        out.push(entry.path);
    }
    (false, out)
}

/// 当 `workspace_cwd` 处于 Git 仓库非 bare 主 checkout 时，返回同仓库所有存活 linked worktree 路径；
/// 若本身是 linked worktree 工作区、bare 仓库或非 Git 仓库则返回空（子 worktree 保持独立隔离）。
pub fn resolve_main_linked_worktrees(workspace_cwd: &Path) -> Vec<PathBuf> {
    resolve_git_worktree_scope(workspace_cwd).1
}

/// 外部 CLI 会话发现的目录范围：主目录精确匹配，附加 linked worktree 匹配自身及子目录。
struct SessionDirScope {
    primary: String,
    linked_worktrees: Vec<String>,
}

impl SessionDirScope {
    fn new(workspace_cwd: &Path, linked_worktrees: &[PathBuf]) -> Self {
        let primary = normalize_fs_path(workspace_cwd);
        let mut seen = HashSet::new();
        if !primary.is_empty() {
            seen.insert(primary.clone());
        }
        let mut linked = Vec::new();
        for path in linked_worktrees {
            let norm = normalize_fs_path(path);
            if !norm.is_empty() && seen.insert(norm.clone()) {
                linked.push(norm);
            }
        }
        Self {
            primary,
            linked_worktrees: linked,
        }
    }

    fn matches(&self, candidate: &Path) -> bool {
        let norm = normalize_fs_path(candidate);
        if norm.is_empty() {
            return false;
        }
        norm == self.primary
            || self
                .linked_worktrees
                .iter()
                .any(|wt| is_same_or_under_normalized_path(&norm, wt))
    }

    fn all_roots(&self) -> impl Iterator<Item = &str> {
        (!self.primary.is_empty())
            .then_some(self.primary.as_str())
            .into_iter()
            .chain(self.linked_worktrees.iter().map(String::as_str))
    }
}

fn from_db_rows(rows: Vec<ExternalSessionRow>) -> Vec<AgentSessionSummary> {
    rows.into_iter()
        .map(|row| AgentSessionSummary {
            id: row.id,
            title: row.title,
            updated_at_ms: row.updated_at_ms,
            viewed_at_ms: row.viewed_at_ms,
        })
        .collect()
}

pub fn discover_lx_sessions_at(
    db_path: &Path,
    workspace_key: &Path,
    limit: usize,
) -> Vec<AgentSessionSummary> {
    from_db_rows(list_lx_sessions_at(db_path, workspace_key, limit))
}

pub fn discover_opencode_sessions_at(
    db_path: &Path,
    workspace_cwd: &Path,
    limit: usize,
) -> Vec<AgentSessionSummary> {
    discover_opencode_sessions_in_scope(db_path, workspace_cwd, &[], limit)
}

/// OpenCode 会话发现：支持主仓库同时纳入同仓库 linked worktree 会话。
pub fn discover_opencode_sessions_in_scope(
    db_path: &Path,
    workspace_cwd: &Path,
    linked_worktrees: &[PathBuf],
    limit: usize,
) -> Vec<AgentSessionSummary> {
    let mut by_id = HashMap::new();
    for item in from_db_rows(list_opencode_sessions_in_scope(
        db_path,
        workspace_cwd,
        linked_worktrees,
        limit,
    )) {
        upsert_summary(&mut by_id, item);
    }
    finalize_summaries(by_id, limit)
}

/// Codex 会话发现：`sessions/YYYY/MM/DD/rollout-*.jsonl` + `history.jsonl` 标题补充。
pub fn discover_codex_sessions_at(
    sessions_dir: &Path,
    history_path: Option<&Path>,
    workspace_cwd: &Path,
    limit: usize,
) -> Vec<AgentSessionSummary> {
    discover_codex_sessions_in_scope(sessions_dir, history_path, workspace_cwd, &[], limit)
}

/// Codex 会话发现：支持主仓库同时纳入同仓库 linked worktree 会话。
pub fn discover_codex_sessions_in_scope(
    sessions_dir: &Path,
    history_path: Option<&Path>,
    workspace_cwd: &Path,
    linked_worktrees: &[PathBuf],
    limit: usize,
) -> Vec<AgentSessionSummary> {
    if !sessions_dir.is_dir() {
        return Vec::new();
    }
    let scope = SessionDirScope::new(workspace_cwd, linked_worktrees);
    let history_titles = history_path
        .map(load_codex_history_titles)
        .unwrap_or_default();

    let mut files: Vec<(i64, PathBuf)> = Vec::new();
    collect_jsonl_files(sessions_dir, 0, 4, &mut files);
    files.sort_by_key(|item| std::cmp::Reverse(item.0));
    files.truncate(MAX_CODEX_SCAN_FILES);

    let mut by_id: HashMap<String, AgentSessionSummary> = HashMap::new();
    for (mtime_ms, path) in files {
        let Some((id, cwd, mut title)) = parse_codex_rollout_meta(&path) else {
            continue;
        };
        if !scope.matches(Path::new(&cwd)) {
            continue;
        }
        let hist = history_titles.get(&id);
        let hist_ts_ms = hist.map(|(ts, _)| *ts).unwrap_or(0);
        if title.is_none() {
            title = hist.and_then(|(_, text)| non_empty_single_line(text));
        }
        let updated_at_ms = mtime_ms.max(hist_ts_ms);
        upsert_summary(
            &mut by_id,
            AgentSessionSummary {
                id,
                title,
                updated_at_ms,
                viewed_at_ms: None,
            },
        );
    }
    finalize_summaries(by_id, limit)
}

/// Claude 会话发现：`projects/<encoded-cwd>/*.jsonl` + `history.jsonl` 归并。
pub fn discover_claude_sessions_at(
    projects_dir: &Path,
    history_path: Option<&Path>,
    workspace_cwd: &Path,
    limit: usize,
) -> Vec<AgentSessionSummary> {
    discover_claude_sessions_in_scope(projects_dir, history_path, workspace_cwd, &[], limit)
}

/// Claude 会话发现：支持主仓库同时纳入同仓库 linked worktree 会话。
pub fn discover_claude_sessions_in_scope(
    projects_dir: &Path,
    history_path: Option<&Path>,
    workspace_cwd: &Path,
    linked_worktrees: &[PathBuf],
    limit: usize,
) -> Vec<AgentSessionSummary> {
    let scope = SessionDirScope::new(workspace_cwd, linked_worktrees);
    let mut by_id: HashMap<String, AgentSessionSummary> = HashMap::new();

    if let Some(hist) = history_path {
        for (id, title, ts_ms) in load_claude_history(hist, &scope) {
            upsert_summary(
                &mut by_id,
                AgentSessionSummary {
                    id,
                    title,
                    updated_at_ms: ts_ms,
                    viewed_at_ms: None,
                },
            );
        }
    }

    let mut exact_dir_names: HashSet<String> = HashSet::new();
    let mut files: Vec<(i64, PathBuf, bool)> = Vec::new();
    for root in scope.all_roots() {
        let encoded = encode_claude_project_dir(Path::new(root));
        exact_dir_names.insert(encoded.clone());
        collect_claude_project_jsonl(&projects_dir.join(encoded), false, &mut files);
    }
    // 同步扫描 linked worktree 子目录对应的编码项目目录，并按 `.jsonl` 内 `cwd` 精确校验归属。
    if !scope.linked_worktrees.is_empty()
        && let Ok(entries) = std::fs::read_dir(projects_dir)
    {
        let wt_prefixes: Vec<String> = scope
            .linked_worktrees
            .iter()
            .map(|wt| format!("{}-", encode_claude_project_dir(Path::new(wt))))
            .collect();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if exact_dir_names.contains(name)
                || !wt_prefixes.iter().any(|prefix| name.starts_with(prefix))
            {
                continue;
            }
            collect_claude_project_jsonl(&path, true, &mut files);
        }
    }
    files.sort_by_key(|item| std::cmp::Reverse(item.0));
    files.truncate(limit * 2);

    for (mtime_ms, path, verify_cwd) in files {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(id) = super::sanitize_session_id(stem) else {
            continue;
        };
        let (file_cwd, title) = parse_claude_jsonl_meta(&path);
        if verify_cwd
            && !file_cwd
                .as_deref()
                .is_some_and(|c| scope.matches(Path::new(c)))
        {
            continue;
        }
        upsert_summary(
            &mut by_id,
            AgentSessionSummary {
                id,
                title,
                updated_at_ms: mtime_ms,
                viewed_at_ms: None,
            },
        );
    }

    finalize_summaries(by_id, limit)
}

fn collect_claude_project_jsonl(
    project_dir: &Path,
    verify_cwd: bool,
    out: &mut Vec<(i64, PathBuf, bool)>,
) {
    if !project_dir.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(project_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with("agent-") {
            continue;
        }
        out.push((file_mtime_ms(&path), path, verify_cwd));
    }
}

/// Antigravity (`agy`) 会话发现：`conversation_summaries.db` + `history.jsonl` 增量补充。
pub fn discover_agy_sessions_at(
    db_path: &Path,
    history_path: Option<&Path>,
    workspace_cwd: &Path,
    limit: usize,
) -> Vec<AgentSessionSummary> {
    discover_agy_sessions_in_scope(db_path, history_path, workspace_cwd, &[], limit)
}

/// Antigravity (`agy`) 会话发现：支持主仓库同时纳入同仓库 linked worktree 会话。
pub fn discover_agy_sessions_in_scope(
    db_path: &Path,
    history_path: Option<&Path>,
    workspace_cwd: &Path,
    linked_worktrees: &[PathBuf],
    limit: usize,
) -> Vec<AgentSessionSummary> {
    let scope = SessionDirScope::new(workspace_cwd, linked_worktrees);
    let mut by_id: HashMap<String, AgentSessionSummary> = HashMap::new();
    for item in from_db_rows(list_agy_sessions_in_scope(
        db_path,
        workspace_cwd,
        linked_worktrees,
        limit * 2,
    )) {
        upsert_summary(&mut by_id, item);
    }
    if let Some(hist) = history_path {
        for (id, title, ts_ms) in load_agy_history(hist, &scope) {
            upsert_summary(
                &mut by_id,
                AgentSessionSummary {
                    id,
                    title,
                    updated_at_ms: ts_ms,
                    viewed_at_ms: None,
                },
            );
        }
    }
    finalize_summaries(by_id, limit)
}

/// Claude Code 项目目录名编码规则：非 ASCII 字母数字（除 `-` 外）统一替换为 `-`。
pub fn encode_claude_project_dir(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' {
                ch
            } else {
                '-'
            }
        })
        .collect()
}

fn upsert_summary(map: &mut HashMap<String, AgentSessionSummary>, next: AgentSessionSummary) {
    match map.get_mut(&next.id) {
        Some(existing) => {
            if existing.title.is_none() && next.title.is_some() {
                existing.title = next.title;
            }
            existing.updated_at_ms = existing.updated_at_ms.max(next.updated_at_ms);
            existing.viewed_at_ms = match (existing.viewed_at_ms, next.viewed_at_ms) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
        }
        None => {
            map.insert(next.id.clone(), next);
        }
    }
}

fn finalize_summaries(
    by_id: HashMap<String, AgentSessionSummary>,
    limit: usize,
) -> Vec<AgentSessionSummary> {
    let mut items: Vec<AgentSessionSummary> = by_id.into_values().collect();
    items.sort_by(|a, b| {
        b.activity_ts_ms()
            .cmp(&a.activity_ts_ms())
            .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    items.truncate(limit);
    items
}

fn collect_jsonl_files(dir: &Path, depth: usize, max_depth: usize, out: &mut Vec<(i64, PathBuf)>) {
    if depth > max_depth {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl_files(&path, depth + 1, max_depth, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            out.push((file_mtime_ms(&path), path));
        }
    }
}

fn file_mtime_ms(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn read_tail_lines(path: &Path) -> Vec<String> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let Ok(meta) = file.metadata() else {
        return Vec::new();
    };
    let len = meta.len();
    let offset = len.saturating_sub(HISTORY_TAIL_BYTES);
    if offset > 0 && file.seek(SeekFrom::Start(offset)).is_err() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    if offset > 0 && !lines.is_empty() {
        // 丢弃可能被截断的第一行。
        lines.remove(0);
    }
    lines.into_iter().map(str::to_string).collect()
}

fn parse_codex_rollout_meta(path: &Path) -> Option<(String, String, Option<String>)> {
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);
    let mut id: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut title: Option<String> = None;

    for (idx, line) in reader.lines().take(MAX_FILE_PROBE_LINES).enumerate() {
        let Ok(line) = line else {
            break;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let kind = val.get("type").and_then(|v| v.as_str());
        if idx == 0 || kind == Some("session_meta") {
            let payload = val.get("payload").unwrap_or(&val);
            if id.is_none() {
                id = payload
                    .get("session_id")
                    .or_else(|| payload.get("id"))
                    .and_then(|v| v.as_str())
                    .and_then(super::sanitize_session_id);
            }
            if cwd.is_none() {
                cwd = payload
                    .get("cwd")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
            }
        }
        if title.is_none() && kind == Some("event_msg") {
            let payload = val.get("payload");
            let msg_type = payload.and_then(|p| p.get("type")).and_then(|v| v.as_str());
            if msg_type == Some("user_message") {
                title = payload
                    .and_then(|p| p.get("message"))
                    .and_then(|v| v.as_str())
                    .and_then(clean_codex_user_text);
            } else if msg_type == Some("item_completed")
                && payload
                    .and_then(|p| p.get("item"))
                    .and_then(|item| item.get("type"))
                    .and_then(|v| v.as_str())
                    == Some("UserMessage")
            {
                title = payload
                    .and_then(|p| p.get("item"))
                    .and_then(|item| item.get("content"))
                    .and_then(extract_codex_content_text);
            }
        } else if title.is_none() && kind == Some("response_item") {
            let payload = val.get("payload");
            if payload.and_then(|p| p.get("type")).and_then(|v| v.as_str()) == Some("message")
                && payload.and_then(|p| p.get("role")).and_then(|v| v.as_str()) == Some("user")
            {
                title = payload
                    .and_then(|p| p.get("content"))
                    .and_then(extract_codex_content_text);
            }
        }
        if id.is_some() && cwd.is_some() && title.is_some() {
            break;
        }
    }

    Some((id?, cwd?, title))
}

fn extract_codex_content_text(val: &serde_json::Value) -> Option<String> {
    if let Some(text) = val.as_str() {
        return clean_codex_user_text(text);
    }
    let arr = val.as_array()?;
    for item in arr {
        let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if matches!(item_type, "text" | "input_text" | "")
            && let Some(raw) = item.get("text").and_then(|v| v.as_str())
            && let Some(clean) = clean_codex_user_text(raw)
        {
            return Some(clean);
        }
    }
    None
}

fn clean_codex_user_text(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('<') || trimmed.starts_with("# AGENTS.md") {
        return None;
    }
    non_empty_single_line(trimmed)
}

fn load_codex_history_titles(path: &Path) -> HashMap<String, (i64, String)> {
    let mut map: HashMap<String, (i64, String)> = HashMap::new();
    for line in read_tail_lines(path) {
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let Some(id) = val
            .get("session_id")
            .and_then(|v| v.as_str())
            .and_then(super::sanitize_session_id)
        else {
            continue;
        };
        let ts_ms = val
            .get("ts")
            .and_then(|v| v.as_i64())
            .map(normalize_epoch_ms)
            .unwrap_or(0);
        let Some(text) = val
            .get("text")
            .and_then(|v| v.as_str())
            .and_then(non_empty_single_line)
        else {
            continue;
        };
        if text.starts_with('/') {
            map.entry(id)
                .and_modify(|entry| entry.0 = entry.0.max(ts_ms))
                .or_insert((ts_ms, text));
        } else {
            map.entry(id)
                .and_modify(|entry| {
                    entry.0 = entry.0.max(ts_ms);
                    if entry.1.starts_with('/') {
                        entry.1 = text.clone();
                    }
                })
                .or_insert((ts_ms, text));
        }
    }
    map
}

fn load_claude_history(path: &Path, scope: &SessionDirScope) -> Vec<(String, Option<String>, i64)> {
    let mut out = Vec::new();
    for line in read_tail_lines(path) {
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let Some(project) = val.get("project").and_then(|v| v.as_str()) else {
            continue;
        };
        if !scope.matches(Path::new(project)) {
            continue;
        }
        let Some(id) = val
            .get("sessionId")
            .or_else(|| val.get("session_id"))
            .and_then(|v| v.as_str())
            .and_then(super::sanitize_session_id)
        else {
            continue;
        };
        let ts_ms = val
            .get("timestamp")
            .and_then(parse_json_timestamp_ms)
            .unwrap_or(0);
        let display = val
            .get("display")
            .and_then(|v| v.as_str())
            .and_then(non_empty_single_line)
            .filter(|s| !s.starts_with('/'));
        out.push((id, display, ts_ms));
    }
    out
}

fn parse_claude_jsonl_meta(path: &Path) -> (Option<String>, Option<String>) {
    let Ok(file) = File::open(path) else {
        return (None, None);
    };
    let reader = BufReader::new(file);
    let mut cwd: Option<String> = None;
    let mut summary_title: Option<String> = None;
    let mut fallback_user: Option<String> = None;

    for line in reader.lines().take(MAX_FILE_PROBE_LINES) {
        let Ok(line) = line else {
            break;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if cwd.is_none()
            && let Some(raw_cwd) = val.get("cwd").and_then(|v| v.as_str())
        {
            let trimmed = raw_cwd.trim();
            if !trimmed.is_empty() {
                cwd = Some(trimmed.to_string());
            }
        }
        let kind = val.get("type").and_then(|v| v.as_str());
        if summary_title.is_none()
            && kind == Some("summary")
            && let Some(summary) = val
                .get("summary")
                .and_then(|v| v.as_str())
                .and_then(non_empty_single_line)
        {
            summary_title = Some(summary);
        }
        if fallback_user.is_none()
            && kind == Some("user")
            && !val.get("isMeta").and_then(|v| v.as_bool()).unwrap_or(false)
            && let Some(content) = val.get("message").and_then(|m| m.get("content"))
        {
            fallback_user = extract_claude_content_text(content);
        }
        if cwd.is_some() && summary_title.is_some() {
            break;
        }
    }
    (cwd, summary_title.or(fallback_user))
}

fn extract_claude_content_text(val: &serde_json::Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        return non_empty_single_line(s).filter(|t| !t.starts_with('<'));
    }
    let arr = val.as_array()?;
    for item in arr {
        if item.get("type").and_then(|v| v.as_str()) == Some("text")
            && let Some(text) = item.get("text").and_then(|v| v.as_str())
            && let Some(clean) = non_empty_single_line(text).filter(|t| !t.starts_with('<'))
        {
            return Some(clean);
        }
    }
    None
}

fn load_agy_history(path: &Path, scope: &SessionDirScope) -> Vec<(String, Option<String>, i64)> {
    let mut out = Vec::new();
    for line in read_tail_lines(path) {
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let Some(ws) = val.get("workspace").and_then(|v| v.as_str()) else {
            continue;
        };
        if !scope.matches(Path::new(ws)) {
            continue;
        }
        let Some(id) = val
            .get("conversationId")
            .or_else(|| val.get("conversation_id"))
            .and_then(|v| v.as_str())
            .and_then(super::sanitize_session_id)
        else {
            continue;
        };
        let ts_ms = val
            .get("timestamp")
            .and_then(parse_json_timestamp_ms)
            .unwrap_or(0);
        let display = val
            .get("display")
            .and_then(|v| v.as_str())
            .and_then(non_empty_single_line)
            .filter(|s| !s.starts_with('/'));
        out.push((id, display, ts_ms));
    }
    out
}

fn parse_json_timestamp_ms(val: &serde_json::Value) -> Option<i64> {
    if let Some(n) = val.as_i64() {
        return Some(normalize_epoch_ms(n));
    }
    val.as_str().and_then(parse_utc_datetime_ms)
}

fn normalize_epoch_ms(ts: i64) -> i64 {
    if ts > 0 && ts < 10_000_000_000 {
        ts * 1_000
    } else {
        ts
    }
}

fn non_empty_single_line(raw: &str) -> Option<String> {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::new();
    for ch in trimmed.chars().take(120) {
        out.push(ch);
    }
    Some(out)
}

#[cfg(test)]
mod tests;

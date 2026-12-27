//! Claude Code 本地会话日志扫描器（对齐 `cc-switch/src-tauri/src/services/session_usage.rs`）。
//!
//! 扫描路径（3 层，不做无限递归）：
//! - `~/.claude/projects/<dir>/*.jsonl`
//! - `~/.claude/projects/<dir>/<SESSION_ID>/subagents/*.jsonl`
//! - `~/.claude/projects/<dir>/<SESSION_ID>/subagents/workflows/wf_*/*.jsonl`

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::db::{
    ExternalSyncCursor, ExternalUsageRow, UsageAgent, UsageLogInsert, UsagePurpose, UsageStatus,
    UsageTokens,
};

use super::{
    ScanOutput, WorkspaceMatcher, file_mtime_and_size, parse_rfc3339_or_epoch_ms, pricing,
};

#[derive(Debug, Clone)]
struct ParsedClaudeMessage {
    message_id: String,
    session_id: Option<String>,
    cwd: Option<String>,
    model: String,
    is_subagent: bool,
    has_stop_reason: bool,
    fresh_input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    cache_write_1h: i64,
    created_at_ms: i64,
}

/// 扫描 `~/.claude/projects`（支持测试覆写根目录）。
pub(crate) fn scan_from_root(
    claude_dir: &Path,
    existing_cursors: &HashMap<String, ExternalSyncCursor>,
    workspaces: &WorkspaceMatcher,
) -> ScanOutput {
    let mut out = ScanOutput::default();
    let projects_dir = claude_dir.join("projects");
    if !projects_dir.is_dir() {
        return out;
    }

    let mut files = Vec::new();
    collect_claude_jsonl_files(&projects_dir, &mut files);

    let mut dedup: HashMap<String, ParsedClaudeMessage> = HashMap::new();
    for path in files {
        let Some((mtime_ms, file_size)) = file_mtime_and_size(&path) else {
            continue;
        };
        let path_key = path.to_string_lossy().into_owned();
        let start_offset = if let Some(prev) = existing_cursors.get(&path_key) {
            if prev.mtime_ms == mtime_ms && prev.file_size == file_size {
                continue;
            }
            // 文件仅追加增长时直接从上次字节偏移续读；若被截断/重写则从 0 重扫。
            parse_byte_offset(&prev.cursor_text)
                .filter(|&off| file_size >= prev.file_size && off <= file_size as u64)
                .unwrap_or(0)
        } else {
            0
        };
        if let Some(end_offset) = parse_claude_file(&path, start_offset, mtime_ms, &mut dedup) {
            out.cursors.push(ExternalSyncCursor {
                agent: UsageAgent::ClaudeCode,
                source_path: path_key,
                mtime_ms,
                file_size,
                cursor_text: format!("offset:{end_offset}"),
            });
        }
    }

    for msg in dedup.into_values() {
        // 统一口径换算：usage_log.input_tokens = fresh + cache_read + cache_write。
        let stored_input = msg
            .fresh_input
            .saturating_add(msg.cache_read)
            .saturating_add(msg.cache_write);
        let rates = pricing::calculate_claude_cost(
            &msg.model,
            msg.fresh_input,
            msg.output,
            msg.cache_read,
            msg.cache_write,
            msg.cache_write_1h,
        );
        let workspace_id = msg
            .cwd
            .as_deref()
            .and_then(|cwd| workspaces.match_workspace(cwd));
        out.rows.push(ExternalUsageRow {
            agent: UsageAgent::ClaudeCode,
            insert: UsageLogInsert {
                external_id: format!("ext:claude:{}", msg.message_id),
                session_id: msg.session_id,
                workspace_id,
                purpose: if msg.is_subagent {
                    UsagePurpose::Subagent
                } else {
                    UsagePurpose::Chat
                },
                provider: "anthropic".to_string(),
                model: msg.model,
                tokens: UsageTokens {
                    input: stored_input,
                    output: msg.output,
                    cache_read: msg.cache_read,
                    cache_write: msg.cache_write,
                },
                rates,
                duration_ms: None,
                status: UsageStatus::Success,
                error_message: None,
                created_at_ms: msg.created_at_ms,
            },
        });
    }

    out
}

/// 扫描默认目录 `~/.claude`。
pub(crate) fn scan(
    home: &Path,
    existing_cursors: &HashMap<String, ExternalSyncCursor>,
    workspaces: &WorkspaceMatcher,
) -> ScanOutput {
    let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"));
    scan_from_root(&claude_dir, existing_cursors, workspaces)
}

fn collect_claude_jsonl_files(projects_dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(project_entries) = fs::read_dir(projects_dir) else {
        return;
    };
    for proj_entry in project_entries.flatten() {
        let proj_path = proj_entry.path();
        if !proj_path.is_dir() {
            continue;
        }
        let Ok(children) = fs::read_dir(&proj_path) else {
            continue;
        };
        for child in children.flatten() {
            let child_path = child.path();
            if child_path.is_file() && is_jsonl(&child_path) {
                out.push(child_path);
            } else if child_path.is_dir() {
                // `<SESSION_ID>/subagents/*.jsonl` 与 `subagents/workflows/wf_*/*.jsonl`
                let subagents = child_path.join("subagents");
                if subagents.is_dir() {
                    collect_direct_jsonl(&subagents, out);
                    let workflows = subagents.join("workflows");
                    if let Ok(wf_dirs) = fs::read_dir(&workflows) {
                        for wf in wf_dirs.flatten() {
                            let wf_path = wf.path();
                            if wf_path.is_dir()
                                && wf_path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .is_some_and(|n| n.starts_with("wf_"))
                            {
                                collect_direct_jsonl(&wf_path, out);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn collect_direct_jsonl(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && is_jsonl(&path) {
            out.push(path);
        }
    }
}

fn is_jsonl(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
}

fn parse_byte_offset(cursor_text: &str) -> Option<u64> {
    cursor_text
        .trim()
        .strip_prefix("offset:")?
        .parse::<u64>()
        .ok()
}

fn parse_claude_file(
    path: &Path,
    start_offset: u64,
    fallback_mtime_ms: i64,
    dedup: &mut HashMap<String, ParsedClaudeMessage>,
) -> Option<u64> {
    let mut file = File::open(path).ok()?;
    let mut effective_start = start_offset;
    if start_offset > 0 && file.seek(SeekFrom::Start(start_offset)).is_err() {
        let _ = file.seek(SeekFrom::Start(0));
        effective_start = 0;
    }
    let is_subagent = path
        .components()
        .any(|c| c.as_os_str().to_str() == Some("subagents"));
    let fallback_session = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(ToString::to_string);

    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut last_complete_offset = effective_start;
    loop {
        line.clear();
        let n = match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        let has_newline = line.ends_with('\n');
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            if has_newline {
                last_complete_offset = last_complete_offset.saturating_add(n as u64);
            }
            continue;
        }
        let val = match serde_json::from_str::<Value>(trimmed) {
            Ok(v) => {
                // 完整 JSON 行（即使 EOF 未带换行）可安全推进偏移。
                last_complete_offset = last_complete_offset.saturating_add(n as u64);
                v
            }
            Err(_) => {
                if has_newline {
                    // 带换行的损坏行跳过并推进偏移，避免死循环。
                    last_complete_offset = last_complete_offset.saturating_add(n as u64);
                    continue;
                }
                // 无换行且 JSON 不完整（半截流式写入）：不推进偏移，留待下次续读。
                break;
            }
        };
        if val.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(message) = val.get("message") else {
            continue;
        };
        let Some(message_id) = message
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(usage) = message.get("usage") else {
            continue;
        };
        let fresh_input = usage
            .get("input_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let output = usage
            .get("output_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let cache_read = usage
            .get("cache_read_input_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let cache_write = usage
            .get("cache_creation_input_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let cache_write_1h = usage
            .pointer("/cache_creation/ephemeral_1h_input_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);

        // 对齐 cc-switch：任意计费 token > 0 即入库（避免 subagent 漏记）。
        if fresh_input == 0 && output == 0 && cache_read == 0 && cache_write == 0 {
            continue;
        }

        let has_stop_reason = message
            .get("stop_reason")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        let model = message
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_string();
        let session_id = val
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| fallback_session.clone());
        let cwd = val
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let created_at_ms = val
            .get("timestamp")
            .and_then(parse_rfc3339_or_epoch_ms)
            .filter(|&ts| ts > 0)
            .unwrap_or(fallback_mtime_ms);

        let candidate = ParsedClaudeMessage {
            message_id: message_id.to_string(),
            session_id,
            cwd,
            model,
            is_subagent,
            has_stop_reason,
            fresh_input,
            output,
            cache_read,
            cache_write,
            cache_write_1h,
            created_at_ms,
        };

        // 按 message.id 去重：有 stop_reason 优先，其次取 output_tokens 更大者。
        match dedup.get_mut(message_id) {
            Some(existing) => {
                let replace = (candidate.has_stop_reason && !existing.has_stop_reason)
                    || (candidate.has_stop_reason == existing.has_stop_reason
                        && candidate.output > existing.output);
                if replace {
                    *existing = candidate;
                }
            }
            None => {
                dedup.insert(message_id.to_string(), candidate);
            }
        }
    }
    Some(last_complete_offset)
}

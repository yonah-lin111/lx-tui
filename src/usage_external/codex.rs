//! OpenAI Codex CLI 本地会话日志扫描器（对齐 `cc-switch/src-tauri/src/services/session_usage_codex.rs`）。
//!
//! 扫描路径：
//! - `~/.codex/sessions/YYYY/MM/DD/*.jsonl`（递归扫描 `sessions/`）
//! - `~/.codex/archived_sessions/*.jsonl`

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::db::{
    ExternalSyncCursor, ExternalUsageRow, UsageAgent, UsageLogInsert, UsagePurpose, UsageStatus,
    UsageTokens,
};

use super::{
    ScanOutput, WorkspaceMatcher, file_mtime_and_size, parse_rfc3339_or_epoch_ms, pricing,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TokenSnapshot {
    input: i64,
    cached_input: i64,
    cache_write_input: i64,
    output: i64,
    reasoning_output: i64,
    total: i64,
}

impl TokenSnapshot {
    fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let input = obj
            .get("input_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let cached_input = obj
            .get("cached_input_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let cache_write_input = obj
            .get("cache_write_input_tokens")
            .or_else(|| obj.get("cache_creation_input_tokens"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let output = obj
            .get("output_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let reasoning_output = obj
            .get("reasoning_output_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let total = obj
            .get("total_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(input.saturating_add(output))
            .max(0);
        Some(Self {
            input,
            cached_input,
            cache_write_input,
            output,
            reasoning_output,
            total,
        })
    }

    fn is_zero(&self) -> bool {
        self.input == 0 && self.output == 0 && self.cached_input == 0 && self.cache_write_input == 0
    }

    fn signature(&self) -> (i64, i64, i64, i64, i64, i64) {
        (
            self.input,
            self.cached_input,
            self.cache_write_input,
            self.output,
            self.reasoning_output,
            self.total,
        )
    }
}

/// 扫描 `~/.codex`（支持测试覆写根目录）。
pub(crate) fn scan_from_root(
    codex_dir: &Path,
    existing_cursors: &HashMap<String, ExternalSyncCursor>,
    workspaces: &WorkspaceMatcher,
) -> ScanOutput {
    let mut out = ScanOutput::default();
    let mut files = Vec::new();
    collect_jsonl_recursive(&codex_dir.join("sessions"), &mut files);
    collect_jsonl_recursive(&codex_dir.join("archived_sessions"), &mut files);

    for path in files {
        let Some((mtime_ms, file_size)) = file_mtime_and_size(&path) else {
            continue;
        };
        let path_key = path.to_string_lossy().into_owned();
        if let Some(prev) = existing_cursors.get(&path_key)
            && prev.mtime_ms == mtime_ms
            && prev.file_size == file_size
        {
            continue;
        }
        if parse_codex_file(&path, mtime_ms, workspaces, &mut out.rows) {
            out.cursors.push(ExternalSyncCursor {
                agent: UsageAgent::Codex,
                source_path: path_key,
                mtime_ms,
                file_size,
                cursor_text: String::new(),
            });
        }
    }
    out
}

/// 扫描默认目录 `~/.codex`（支持 `CODEX_HOME` 覆写）。
pub(crate) fn scan(
    home: &Path,
    existing_cursors: &HashMap<String, ExternalSyncCursor>,
    workspaces: &WorkspaceMatcher,
) -> ScanOutput {
    let codex_dir = std::env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    scan_from_root(&codex_dir, existing_cursors, workspaces)
}

fn collect_jsonl_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    if !dir.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl_recursive(&path, out);
        } else if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
        {
            out.push(path);
        }
    }
}

fn parse_codex_file(
    path: &Path,
    fallback_mtime_ms: i64,
    workspaces: &WorkspaceMatcher,
    rows: &mut Vec<ExternalUsageRow>,
) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let fallback_thread = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string();

    let mut thread_id = fallback_thread;
    let mut cwd: Option<String> = None;
    let mut current_model = "unknown".to_string();
    let mut current_service_tier: Option<String> = None;
    let mut total_high_water: Option<TokenSnapshot> = None;
    let mut prev_total_sig: Option<(i64, i64, i64, i64, i64, i64)> = None;
    let mut event_index: usize = 0;

    let reader = BufReader::new(file);
    for line_res in reader.lines() {
        let Ok(line) = line_res else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let top_type = val.get("type").and_then(Value::as_str).unwrap_or("");
        let payload = val.get("payload").unwrap_or(&val);

        match top_type {
            "session_meta" => {
                if let Some(id) = payload
                    .get("id")
                    .or_else(|| payload.get("thread_id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    thread_id = id.to_string();
                }
                if let Some(c) = payload
                    .get("cwd")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    cwd = Some(c.to_string());
                }
            }
            "turn_context" => {
                if let Some(m) = payload
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    current_model = m.to_string();
                }
                if let Some(tier) = payload
                    .get("service_tier")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    current_service_tier = Some(tier.to_string());
                }
            }
            "event_msg" => {
                let ptype = payload.get("type").and_then(Value::as_str).unwrap_or("");
                if ptype == "thread_settings_applied" {
                    if let Some(tier) = payload
                        .get("service_tier")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        current_service_tier = Some(tier.to_string());
                    }
                    continue;
                }
                if ptype != "token_count" {
                    continue;
                }
                let Some(info) = payload.get("info") else {
                    continue;
                };
                if info.is_null() {
                    continue;
                }
                let total_snap = info
                    .get("total_token_usage")
                    .and_then(TokenSnapshot::from_value);
                let last_snap = info
                    .get("last_token_usage")
                    .and_then(TokenSnapshot::from_value);

                // 重复 total 快照去重（对齐 cc-switch duplicate_snapshot 规则）。
                if let Some(total) = total_snap {
                    let sig = total.signature();
                    if prev_total_sig == Some(sig) {
                        continue;
                    }
                    prev_total_sig = Some(sig);
                }

                // 优先取 last_token_usage，缺失时按 total_token_usage 相对高水位做差。
                let delta = if let Some(last) = last_snap {
                    if let Some(total) = total_snap {
                        total_high_water = Some(total);
                    }
                    last
                } else if let Some(total) = total_snap {
                    let computed = match total_high_water {
                        Some(base) if total.input < base.input => total,
                        Some(base) => TokenSnapshot {
                            input: total.input.saturating_sub(base.input),
                            cached_input: total.cached_input.saturating_sub(base.cached_input),
                            cache_write_input: total
                                .cache_write_input
                                .saturating_sub(base.cache_write_input),
                            output: total.output.saturating_sub(base.output),
                            reasoning_output: total
                                .reasoning_output
                                .saturating_sub(base.reasoning_output),
                            total: total.total.saturating_sub(base.total),
                        },
                        None => total,
                    };
                    total_high_water = Some(total);
                    computed
                } else {
                    continue;
                };

                if delta.is_zero() {
                    continue;
                }

                // 钳制缓存不超过总输入（Codex 为 cache-inclusive 语义）。
                let cached = delta.cached_input.min(delta.input);
                let cache_write = delta
                    .cache_write_input
                    .min(delta.input.saturating_sub(cached));
                let created_at_ms = val
                    .get("timestamp")
                    .or_else(|| payload.get("timestamp"))
                    .and_then(parse_rfc3339_or_epoch_ms)
                    .filter(|&ts| ts > 0)
                    .unwrap_or(fallback_mtime_ms);
                let normalized_model = pricing::normalize_model_id(&current_model);
                let rates = pricing::calculate_codex_cost(
                    &normalized_model,
                    delta.input,
                    delta.output,
                    cached,
                    cache_write,
                    current_service_tier.as_deref(),
                    created_at_ms / 1000,
                );
                let workspace_id = cwd.as_deref().and_then(|c| workspaces.match_workspace(c));

                rows.push(ExternalUsageRow {
                    agent: UsageAgent::Codex,
                    insert: UsageLogInsert {
                        external_id: format!("ext:codex:{thread_id}:{event_index}"),
                        session_id: Some(thread_id.clone()),
                        workspace_id,
                        purpose: UsagePurpose::Chat,
                        provider: "openai".to_string(),
                        model: normalized_model,
                        tokens: UsageTokens {
                            input: delta.input,
                            output: delta.output,
                            cache_read: cached,
                            cache_write,
                        },
                        rates,
                        duration_ms: None,
                        status: UsageStatus::Success,
                        error_message: None,
                        created_at_ms,
                    },
                });
                event_index += 1;
            }
            _ => {}
        }
    }
    true
}

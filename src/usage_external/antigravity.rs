//! Antigravity (`agy`) 本地会话日志与原生库扫描器（对齐 `cc-switch/src-tauri/src/services/session_usage_agy.rs`）。
//!
//! 关键规则：
//! - 多根目录按优先级扫描（first-root-wins `session_id` 去重）：
//!   `~/.gemini/antigravity-cli/brain` -> `~/.gemini/antigravity/brain` ->
//!   `~/.gemini/antigravity-ide/brain` -> `~/.gemini/antigravity-acp/brain`；
//! - 解析 `brain/<id>/.system_generated/logs/transcript_full.jsonl`：
//!   按 `step_index` 后写覆盖前写，仅提取 `type == "PLANNER_RESPONSE" && status == "DONE"`；
//! - 若步内缺少模型名，回退继承 `USER_INPUT` 的 `<USER_SETTINGS_CHANGE>` 模型选择，
//!   或只读打开伴生 `conversations/<id>.db` 通过轻量 protobuf wire 解码读取 `gen_metadata` 模型名
//!   （同时过滤 `GenerationReference.source_session != session_id` 的 fork 外来步）；
//! - `input_tokens` 为 fresh，`output_tokens` 已含 thinking；入库换算 `input_tokens = fresh + cache_read + cache_write`；
//! - 模型名按 `cc-switch` 别名表回退，无法解析记 `unknown` 且费用 `$0`。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::db::{
    ExternalSyncCursor, ExternalUsageRow, UsageAgent, UsageLogInsert, UsagePurpose, UsageStatus,
    UsageTokens,
};

use super::{ScanOutput, file_mtime_and_size, parse_rfc3339_or_epoch_ms, pricing};

/// 按优先级扫描默认 Antigravity 根目录列表。
pub(crate) fn scan(
    home: &Path,
    existing_cursors: &HashMap<String, ExternalSyncCursor>,
) -> ScanOutput {
    let gemini_dir = home.join(".gemini");
    let roots = [
        gemini_dir.join("antigravity-cli").join("brain"),
        gemini_dir.join("antigravity").join("brain"),
        gemini_dir.join("antigravity-ide").join("brain"),
        gemini_dir.join("antigravity-acp").join("brain"),
    ];
    scan_from_roots(&roots, existing_cursors)
}

/// 扫描指定 `brain` 根目录列表（按顺序 first-root-wins 去重 `session_id`，供测试调用）。
pub(crate) fn scan_from_roots(
    brain_roots: &[PathBuf],
    existing_cursors: &HashMap<String, ExternalSyncCursor>,
) -> ScanOutput {
    let mut out = ScanOutput::default();
    let mut seen_sessions: HashSet<String> = HashSet::new();

    for brain_root in brain_roots {
        if !brain_root.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(brain_root) else {
            continue;
        };
        let parent_root = brain_root.parent();

        for entry in entries.flatten() {
            let session_dir = entry.path();
            if !session_dir.is_dir() {
                continue;
            }
            let Some(session_id) = session_dir
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
            else {
                continue;
            };
            let transcript_path = session_dir
                .join(".system_generated")
                .join("logs")
                .join("transcript_full.jsonl");
            if !transcript_path.is_file() {
                continue;
            }
            // 同 session_id 跨多个根目录只计首次命中（first-root-wins）。
            if !seen_sessions.insert(session_id.clone()) {
                continue;
            }

            let Some((mtime_ms, file_size)) = file_mtime_and_size(&transcript_path) else {
                continue;
            };
            let native_db_path = parent_root
                .map(|r| r.join("conversations").join(format!("{session_id}.db")))
                .filter(|p| p.is_file());
            // 将伴生原生库的 mtime/size 合并进游标，原生库后续更新时自动重试模型恢复。
            let (db_mtime, db_size) = native_db_path
                .as_deref()
                .and_then(file_mtime_and_size)
                .unwrap_or((0, 0));
            let effective_mtime = mtime_ms.max(db_mtime);
            let effective_size = file_size.saturating_add(db_size);

            let path_key = transcript_path.to_string_lossy().into_owned();
            if let Some(prev) = existing_cursors.get(&path_key)
                && prev.mtime_ms == effective_mtime
                && prev.file_size == effective_size
            {
                continue;
            }

            if parse_transcript_file(
                &session_id,
                &transcript_path,
                mtime_ms,
                native_db_path.as_deref(),
                &mut out.rows,
            ) {
                out.cursors.push(ExternalSyncCursor {
                    agent: UsageAgent::Antigravity,
                    source_path: path_key,
                    mtime_ms: effective_mtime,
                    file_size: effective_size,
                    cursor_text: String::new(),
                });
            }
        }
    }

    out
}

#[derive(Debug, Clone)]
struct AgyStep {
    step_index: u64,
    step_type: String,
    status: String,
    fresh_input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    model: Option<String>,
    user_model_change: Option<String>,
    created_at_ms: i64,
}

fn parse_transcript_file(
    session_id: &str,
    path: &Path,
    fallback_mtime_ms: i64,
    native_db_path: Option<&Path>,
    out_rows: &mut Vec<ExternalUsageRow>,
) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut steps: BTreeMap<u64, AgyStep> = BTreeMap::new();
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
        let Some(step_index) = val.get("step_index").and_then(Value::as_u64) else {
            continue;
        };
        let step_type = val
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let status = val
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let model = val
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown"))
            .map(ToString::to_string);
        let user_model_change = if step_type == "USER_INPUT" {
            val.get("content")
                .and_then(Value::as_str)
                .and_then(extract_user_model_setting)
        } else {
            None
        };
        let fresh_input = val
            .get("input_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let output = val
            .get("output_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let cache_read = val
            .get("cache_read_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let cache_write = val
            .get("cache_write_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let created_at_ms = val
            .get("timestamp")
            .or_else(|| val.get("created_at"))
            .and_then(parse_rfc3339_or_epoch_ms)
            .filter(|&ts| ts > 0)
            .unwrap_or(fallback_mtime_ms);

        // 同一 step_index 后行覆盖前行（last-wins）。
        steps.insert(
            step_index,
            AgyStep {
                step_index,
                step_type,
                status,
                fresh_input,
                output,
                cache_read,
                cache_write,
                model,
                user_model_change,
                created_at_ms,
            },
        );
    }

    let native_index = native_db_path.and_then(load_native_step_index);
    let mut inherited_model: Option<String> = None;

    for step in steps.values() {
        if let Some(changed) = &step.user_model_change {
            inherited_model = Some(changed.clone());
        }
        if step.step_type != "PLANNER_RESPONSE" || step.status != "DONE" {
            continue;
        }
        if step.fresh_input == 0
            && step.output == 0
            && step.cache_read == 0
            && step.cache_write == 0
        {
            continue;
        }

        // 若存在原生库预取索引：校验是否为 fork 外来步，并在缺少模型名时从 gen_metadata 恢复（O(1) 内存查找）。
        let mut recovered_model: Option<String> = None;
        if let Some(index) = native_index.as_ref()
            && let Some(info) = index.get(&step.step_index)
        {
            if info
                .source_session
                .as_deref()
                .is_some_and(|src| !src.is_empty() && src != session_id)
            {
                // fork 外来步，跳过避免重复计费。
                continue;
            }
            recovered_model = info.model.clone();
        }

        let raw_model = step
            .model
            .as_deref()
            .or(recovered_model.as_deref())
            .or(inherited_model.as_deref())
            .unwrap_or("unknown");
        let resolved_model = pricing::resolve_antigravity_model(raw_model);
        let rates = pricing::calculate_fresh_cost(
            &resolved_model,
            step.fresh_input,
            step.output,
            step.cache_read,
            step.cache_write,
            true,
        );
        // 统一口径换算：usage_log.input_tokens = fresh + cache_read + cache_write。
        let stored_input = step
            .fresh_input
            .saturating_add(step.cache_read)
            .saturating_add(step.cache_write);

        out_rows.push(ExternalUsageRow {
            agent: UsageAgent::Antigravity,
            insert: UsageLogInsert {
                external_id: format!("ext:agy:{session_id}:{}", step.step_index),
                session_id: Some(session_id.to_string()),
                workspace_id: None,
                purpose: UsagePurpose::Chat,
                provider: "google".to_string(),
                model: resolved_model,
                tokens: UsageTokens {
                    input: stored_input,
                    output: step.output,
                    cache_read: step.cache_read,
                    cache_write: step.cache_write,
                },
                rates,
                duration_ms: None,
                status: UsageStatus::Success,
                error_message: None,
                created_at_ms: step.created_at_ms,
            },
        });
    }

    true
}

/// 从 `USER_INPUT` 内容提取 `<USER_SETTINGS_CHANGE>` 中的模型切换目标。
fn extract_user_model_setting(content: &str) -> Option<String> {
    if !content.contains("Model Selection") {
        return None;
    }
    let marker = " to ";
    let idx = content.rfind(marker)?;
    let tail = content[idx + marker.len()..].trim();
    let end = tail.find(['\n', '<', '.', ';']).unwrap_or(tail.len());
    let candidate = tail[..end].trim().trim_matches('`').trim();
    (!candidate.is_empty() && !candidate.eq_ignore_ascii_case("unknown"))
        .then(|| candidate.to_string())
}

fn open_native_db_readonly(path: &Path) -> Option<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(200));
    conn.execute_batch("PRAGMA query_only = ON;").ok()?;
    Some(conn)
}

#[derive(Debug, Default)]
struct NativeStepInfo {
    source_session: Option<String>,
    model: Option<String>,
}

/// 单次批量预取原生库全部 `steps (step_type=15)` 与 `gen_metadata` 到内存 Map，彻底消除 N+1 查询。
fn load_native_step_index(path: &Path) -> Option<HashMap<u64, NativeStepInfo>> {
    let conn = open_native_db_readonly(path)?;
    let mut gen_models: HashMap<u64, String> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare("SELECT idx, data FROM gen_metadata")
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
        })
    {
        for (idx, data) in rows.flatten() {
            if let Ok(gidx) = u64::try_from(idx)
                && let Some(model) = decode_gen_metadata_model(&data)
            {
                gen_models.insert(gidx, model);
            }
        }
    }

    let mut index: HashMap<u64, NativeStepInfo> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare("SELECT idx, metadata FROM steps WHERE step_type = 15")
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
        })
    {
        for (idx, metadata) in rows.flatten() {
            let Ok(step_idx) = u64::try_from(idx) else {
                continue;
            };
            let (gen_idx, source_session) = decode_step_generation_ref(&metadata);
            let model = gen_idx.and_then(|g| gen_models.get(&g).cloned());
            index.insert(
                step_idx,
                NativeStepInfo {
                    source_session,
                    model,
                },
            );
        }
    }
    Some(index)
}

/// 轻量 protobuf wire 解码：`StepMetadata` 中 tag 20 (`GenerationReference`) 的 tag 3 (`index`) 与 tag 4 (`source_session`)。
pub(crate) fn decode_step_generation_ref(bytes: &[u8]) -> (Option<u64>, Option<String>) {
    let mut gen_index: Option<u64> = None;
    let mut source_session: Option<String> = None;
    for (field, wire) in ProtoWireIter::new(bytes) {
        if field == 20
            && let WireVal::Bytes(sub) = wire
        {
            // proto3 中 index == 0 会被省略，只要 tag 20 存在即默认 index = 0。
            gen_index = Some(0);
            for (sf, sw) in ProtoWireIter::new(sub) {
                match (sf, sw) {
                    (3, WireVal::Varint(v)) => gen_index = Some(v),
                    (4, WireVal::Bytes(b)) => {
                        if let Ok(s) = std::str::from_utf8(b) {
                            let t = s.trim();
                            if !t.is_empty() {
                                source_session = Some(t.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    (gen_index, source_session)
}

/// 轻量 protobuf wire 解码：`gen_metadata.data` 中 tag 1 -> tag 21 (tiered model_id，优先) 或 tag 19 (base model)。
pub(crate) fn decode_gen_metadata_model(bytes: &[u8]) -> Option<String> {
    let mut base_model: Option<String> = None;
    let mut tiered_model: Option<String> = None;
    for (field, wire) in ProtoWireIter::new(bytes) {
        if field == 1
            && let WireVal::Bytes(sub) = wire
        {
            for (sf, sw) in ProtoWireIter::new(sub) {
                match (sf, sw) {
                    (19, WireVal::Bytes(b)) => {
                        if let Ok(s) = std::str::from_utf8(b) {
                            let t = s.trim();
                            if !t.is_empty() && !t.eq_ignore_ascii_case("unknown") {
                                base_model = Some(t.to_string());
                            }
                        }
                    }
                    (21, WireVal::Bytes(b)) => {
                        if let Ok(s) = std::str::from_utf8(b) {
                            let t = s.trim();
                            if !t.is_empty() && !t.eq_ignore_ascii_case("unknown") {
                                tiered_model = Some(t.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    tiered_model.or(base_model)
}

enum WireVal<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Other,
}

struct ProtoWireIter<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ProtoWireIter<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn read_varint(&mut self) -> Option<u64> {
        let mut out = 0u64;
        let mut shift = 0u32;
        while self.pos < self.buf.len() && shift < 64 {
            let byte = self.buf[self.pos];
            self.pos += 1;
            out |= u64::from(byte & 0x7f) << shift;
            if (byte & 0x80) == 0 {
                return Some(out);
            }
            shift += 7;
        }
        None
    }
}

impl<'a> Iterator for ProtoWireIter<'a> {
    type Item = (u32, WireVal<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.buf.len() {
            return None;
        }
        let key = self.read_varint()?;
        let field = u32::try_from(key >> 3).ok()?;
        let wire_type = key & 0x07;
        match wire_type {
            0 => Some((field, WireVal::Varint(self.read_varint()?))),
            1 => {
                if self.pos + 8 > self.buf.len() {
                    self.pos = self.buf.len();
                    return None;
                }
                self.pos += 8;
                Some((field, WireVal::Other))
            }
            2 => {
                let len = usize::try_from(self.read_varint()?).ok()?;
                if self.pos.saturating_add(len) > self.buf.len() {
                    self.pos = self.buf.len();
                    return None;
                }
                let slice = &self.buf[self.pos..self.pos + len];
                self.pos += len;
                Some((field, WireVal::Bytes(slice)))
            }
            5 => {
                if self.pos + 4 > self.buf.len() {
                    self.pos = self.buf.len();
                    return None;
                }
                self.pos += 4;
                Some((field, WireVal::Other))
            }
            _ => {
                self.pos = self.buf.len();
                None
            }
        }
    }
}

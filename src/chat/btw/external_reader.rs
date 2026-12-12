//! 外部 Agent（Claude / Codex / OpenCode / Antigravity）原生会话只读读取与三级降级链。
//!
//! 降级顺序：`Native`（原生持久化文件/SQLite）→ `Terminal`（去 ANSI 终端尾部快照）→ `Workspace`（工作区只读降级）。
//! 本模块所有磁盘读取均为严格只读且受字节上限约束，必须由调用方放入 `spawn_blocking`。

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::db::external_agents::{read_antigravity_summary_at, read_opencode_messages_at};
use crate::detect::AgentKind;

/// 单个 JSONL 文件最多从尾部读取的字节数（2 MiB）。
const MAX_TAIL_BYTES: u64 = 2 * 1024 * 1024;
/// Codex 会话目录递归扫描文件上限。
const MAX_CODEX_SCAN_FILES: usize = 1000;
/// 单次最多保留的外部消息条数。
const MAX_EXTERNAL_MESSAGES: usize = 80;
/// 终端快照兜底最大字符数。
const MAX_TERMINAL_TAIL_CHARS: usize = 24 * 1024;

/// 外部 BTW 上下文来源质量。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContextOrigin {
    Native,
    Terminal,
    #[default]
    Workspace,
}

impl ContextOrigin {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Terminal => "terminal",
            Self::Workspace => "workspace",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "native" => Self::Native,
            "terminal" => Self::Terminal,
            _ => Self::Workspace,
        }
    }
}

/// 外部 Agent 单条只读消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalMessageEntry {
    pub role: String,
    pub text: String,
    pub timestamp_ms: Option<i64>,
}

/// 加载完成的外部 Agent 只读上下文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalAgentContext {
    pub kind: AgentKind,
    pub session_id: Option<String>,
    pub origin: ContextOrigin,
    pub source_label: String,
    pub messages: Vec<ExternalMessageEntry>,
    pub terminal_tail: Option<String>,
}

impl ExternalAgentContext {
    /// 生成右侧 BTW 底部状态行摘要（英文）。
    pub fn summary_line(&self) -> String {
        match self.origin {
            ContextOrigin::Native => format!(
                "Context synced: {} msgs ({})",
                self.messages.len(),
                self.source_label
            ),
            ContextOrigin::Terminal => {
                let lines = self
                    .terminal_tail
                    .as_deref()
                    .map_or(0, |t| t.lines().count());
                format!("Context synced: {lines} lines (terminal buffer)")
            }
            ContextOrigin::Workspace => "Context: workspace read-only (no active session)".into(),
        }
    }
}

/// 使用系统 HOME 加载指定外部 Agent 的只读上下文（带 `Native → Terminal → Workspace` 降级）。
pub fn load_external_context(
    kind: AgentKind,
    session_id: Option<&str>,
    terminal_tail: Option<&str>,
) -> ExternalAgentContext {
    let home = crate::platform::home_dir();
    load_external_context_with_home(kind, session_id, terminal_tail, home.as_deref())
}

/// 可测试入口：显式注入 `home_dir` 进行只读解析。
pub fn load_external_context_with_home(
    kind: AgentKind,
    session_id: Option<&str>,
    terminal_tail: Option<&str>,
    home_dir: Option<&Path>,
) -> ExternalAgentContext {
    let clean_sid = session_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let clean_tail = terminal_tail
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| clip_tail_chars(s, MAX_TERMINAL_TAIL_CHARS));

    if let (Some(home), Some(sid)) = (home_dir, clean_sid.as_deref()) {
        let (messages, label) = match kind {
            AgentKind::Claude => (read_claude_messages(home, sid), "claude JSONL"),
            AgentKind::Codex => (read_codex_messages(home, sid), "codex JSONL"),
            AgentKind::OpenCode => (read_opencode_messages(home, sid), "opencode SQLite"),
            AgentKind::Antigravity => (
                read_antigravity_messages(home, sid),
                "antigravity summaries",
            ),
            AgentKind::Lx => (Vec::new(), "lx"),
        };
        if !messages.is_empty() {
            return ExternalAgentContext {
                kind,
                session_id: clean_sid,
                origin: ContextOrigin::Native,
                source_label: label.to_string(),
                messages,
                terminal_tail: if kind == AgentKind::Antigravity {
                    clean_tail
                } else {
                    None
                },
            };
        }
    }

    if let Some(tail) = clean_tail {
        return ExternalAgentContext {
            kind,
            session_id: clean_sid,
            origin: ContextOrigin::Terminal,
            source_label: "terminal buffer".to_string(),
            messages: Vec::new(),
            terminal_tail: Some(tail),
        };
    }

    ExternalAgentContext {
        kind,
        session_id: clean_sid,
        origin: ContextOrigin::Workspace,
        source_label: "workspace".to_string(),
        messages: Vec::new(),
        terminal_tail: None,
    }
}

fn read_claude_messages(home: &Path, session_id: &str) -> Vec<ExternalMessageEntry> {
    let projects_dir = home.join(".claude/projects");
    let Some(path) = find_claude_session_file(&projects_dir, session_id) else {
        return Vec::new();
    };
    let lines = read_tail_lines(&path, MAX_TAIL_BYTES);
    let mut out = Vec::new();
    for line in lines {
        let Ok(val) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
        if kind != "user" && kind != "assistant" {
            continue;
        }
        let Some(msg) = val.get("message") else {
            continue;
        };
        let text = extract_anthropic_content(msg.get("content"));
        if text.is_empty() {
            continue;
        }
        out.push(ExternalMessageEntry {
            role: kind.to_string(),
            text,
            timestamp_ms: None,
        });
    }
    keep_last(out, MAX_EXTERNAL_MESSAGES)
}

fn find_claude_session_file(projects_dir: &Path, session_id: &str) -> Option<PathBuf> {
    let target_name = format!("{session_id}.jsonl");
    let entries = fs::read_dir(projects_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let candidate = path.join(&target_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn extract_anthropic_content(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    if let Some(s) = content.as_str() {
        return s.trim().to_string();
    }
    let Some(arr) = content.as_array() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in arr {
        let block_type = item.get("type").and_then(Value::as_str).unwrap_or("");
        match block_type {
            "text" => {
                if let Some(t) = item.get("text").and_then(Value::as_str)
                    && !t.trim().is_empty()
                {
                    parts.push(t.trim().to_string());
                }
            }
            "tool_use" => {
                if let Some(name) = item.get("name").and_then(Value::as_str) {
                    parts.push(format!("[tool: {name}]"));
                }
            }
            _ => {}
        }
    }
    parts.join("\n")
}

fn read_codex_messages(home: &Path, session_id: &str) -> Vec<ExternalMessageEntry> {
    let sessions_dir = home.join(".codex/sessions");
    let Some(path) = find_codex_session_file(&sessions_dir, session_id) else {
        return Vec::new();
    };
    let lines = read_tail_lines(&path, MAX_TAIL_BYTES);
    let mut out = Vec::new();
    for line in lines {
        let Ok(val) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let entry_type = val.get("type").and_then(Value::as_str).unwrap_or("");
        if entry_type == "response_item"
            && let Some(payload) = val.get("payload")
        {
            let ptype = payload.get("type").and_then(Value::as_str).unwrap_or("");
            if ptype == "message" {
                let role = payload
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("assistant");
                if role != "user" && role != "assistant" {
                    continue;
                }
                let text = extract_codex_message_content(payload.get("content"));
                if !text.is_empty() {
                    out.push(ExternalMessageEntry {
                        role: role.to_string(),
                        text,
                        timestamp_ms: None,
                    });
                }
            } else if ptype == "function_call"
                && let Some(name) = payload.get("name").and_then(Value::as_str)
            {
                out.push(ExternalMessageEntry {
                    role: "assistant".to_string(),
                    text: format!("[tool: {name}]"),
                    timestamp_ms: None,
                });
            }
        } else if entry_type == "event_msg"
            && let Some(payload) = val.get("payload")
        {
            let ptype = payload.get("type").and_then(Value::as_str).unwrap_or("");
            if ptype == "user_message"
                && let Some(msg) = payload.get("message").and_then(Value::as_str)
                && !msg.trim().is_empty()
            {
                out.push(ExternalMessageEntry {
                    role: "user".to_string(),
                    text: msg.trim().to_string(),
                    timestamp_ms: None,
                });
            }
        }
    }
    keep_last(out, MAX_EXTERNAL_MESSAGES)
}

fn find_codex_session_file(sessions_dir: &Path, session_id: &str) -> Option<PathBuf> {
    let mut stack = vec![sessions_dir.to_path_buf()];
    let mut scanned = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            scanned += 1;
            if scanned > MAX_CODEX_SCAN_FILES {
                return None;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && name.ends_with(".jsonl")
                && name.contains(session_id)
            {
                return Some(path);
            }
        }
    }
    None
}

fn extract_codex_message_content(content: Option<&Value>) -> String {
    let Some(arr) = content.and_then(Value::as_array) else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in arr {
        if let Some(t) = item.get("text").and_then(Value::as_str)
            && !t.trim().is_empty()
        {
            parts.push(t.trim().to_string());
        }
    }
    parts.join("\n")
}

fn read_opencode_messages(home: &Path, session_id: &str) -> Vec<ExternalMessageEntry> {
    let db_path = home.join(".local/share/opencode/opencode.db");
    read_opencode_messages_at(&db_path, session_id, MAX_EXTERNAL_MESSAGES)
        .into_iter()
        .map(|row| ExternalMessageEntry {
            role: row.role,
            text: row.text,
            timestamp_ms: row.timestamp_ms,
        })
        .collect()
}

fn read_antigravity_messages(home: &Path, session_id: &str) -> Vec<ExternalMessageEntry> {
    let db_path = home.join(".gemini/antigravity-cli/conversation_summaries.db");
    let mut out = Vec::new();
    if let Some((title, preview, ts)) = read_antigravity_summary_at(&db_path, session_id) {
        let header = title
            .map(|t| format!("Title: {t}\n"))
            .unwrap_or_default();
        out.push(ExternalMessageEntry {
            role: "assistant".to_string(),
            text: format!("{header}{preview}").trim().to_string(),
            timestamp_ms: ts,
        });
    }
    let history_path = home.join(".gemini/antigravity-cli/history.jsonl");
    if history_path.is_file() {
        for line in read_tail_lines(&history_path, MAX_TAIL_BYTES) {
            let Ok(val) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let matched = val
                .get("conversation_id")
                .or_else(|| val.get("session_id"))
                .and_then(Value::as_str)
                .is_some_and(|id| id == session_id);
            if !matched {
                continue;
            }
            if let Some(prompt) = val
                .get("prompt")
                .or_else(|| val.get("text"))
                .and_then(Value::as_str)
                && !prompt.trim().is_empty()
            {
                out.push(ExternalMessageEntry {
                    role: "user".to_string(),
                    text: prompt.trim().to_string(),
                    timestamp_ms: None,
                });
            }
        }
    }
    keep_last(out, MAX_EXTERNAL_MESSAGES)
}

fn read_tail_lines(path: &Path, max_bytes: u64) -> Vec<String> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let skipped = len > max_bytes;
    if skipped && file.seek(SeekFrom::End(-(max_bytes as i64))).is_err() {
        return Vec::new();
    }
    let mut raw = Vec::new();
    if file.read_to_end(&mut raw).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&raw);
    let mut reader = BufReader::new(text.as_bytes());
    let mut lines = Vec::new();
    let mut buf = String::new();
    let mut first = true;
    while reader.read_line(&mut buf).unwrap_or(0) > 0 {
        if !(first && skipped) {
            let trimmed = buf.trim();
            if !trimmed.is_empty() {
                lines.push(trimmed.to_string());
            }
        }
        first = false;
        buf.clear();
    }
    lines
}

fn keep_last(mut items: Vec<ExternalMessageEntry>, limit: usize) -> Vec<ExternalMessageEntry> {
    if items.len() > limit {
        let drop_n = items.len() - limit;
        items.drain(0..drop_n);
    }
    items
}

fn clip_tail_chars(input: &str, max_chars: usize) -> String {
    let count = input.chars().count();
    if count <= max_chars {
        return input.to_string();
    }
    input.chars().skip(count - max_chars).collect()
}

#[cfg(test)]
mod tests;

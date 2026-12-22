//! 全局 prompt 历史：跨窗格、跨工作区、跨会话共享的已发送 prompt 列表。
//!
//! 对齐 `opencode-v2` 规则：
//! - 上限 [`PROMPT_HISTORY_LIMIT`]（50 条），超出时丢弃最旧条目；
//! - 仅相邻去重（仅当新条目与当前最新一条 `(text, spans)` 完全相同时跳过；非相邻重复保留）；
//! - 每条保存规范化后的序列化原文（含 `!` shell 前缀与 `<pasted-...>` 芯片）及对应 [`TrackedSpans`]；
//! - 持久化由 `db` 负责，本模块保持纯数据、无 IO。

use crate::app::markdown::TrackedSpans;

/// 全局保留的历史条数上限（对齐 opencode-v2 `MAX_HISTORY_ENTRIES = 50`）。
pub const PROMPT_HISTORY_LIMIT: usize = 50;

/// 单条历史文本字节上限；超限的 prompt 不写入历史（仍正常发送）。
pub const PROMPT_HISTORY_MAX_BYTES: usize = 32 * 1024;

/// `Ctrl+C` 清空草稿时自动写入历史的最小字符数（对齐 opencode-v2 `DRAFT_RETENTION_MIN_CHARS = 20`）。
pub const DRAFT_RETENTION_MIN_CHARS: usize = 20;

/// 单条历史记录：序列化原文（含 `!` shell 前缀与 `<pasted-...>` 芯片）及对应追踪高亮区间。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PromptHistoryEntry {
    pub text: String,
    pub spans: TrackedSpans,
}

impl PromptHistoryEntry {
    /// 仅文本构造（无追踪区间；供纯文本调用方与测试使用）。
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            spans: TrackedSpans::default(),
        }
    }

    /// 按首尾 `trim` 规范化文本并同步平移校验 `spans`；空白或超长返回 `None`。
    pub fn normalized(text: &str, spans: &TrackedSpans) -> Option<Self> {
        let trimmed_start = text.trim_start();
        let leading_bytes = text.len() - trimmed_start.len();
        let trimmed = trimmed_start.trim_end();
        if trimmed.is_empty() || trimmed.len() > PROMPT_HISTORY_MAX_BYTES {
            return None;
        }
        let mut normalized_spans = TrackedSpans::default();
        for span in spans.as_slice() {
            if span.range.start >= leading_bytes {
                let start = span.range.start - leading_bytes;
                let end = span.range.end.saturating_sub(leading_bytes);
                if end <= trimmed.len() {
                    normalized_spans.insert(start..end, span.kind, trimmed);
                }
            }
        }
        Some(Self {
            text: trimmed.to_string(),
            spans: normalized_spans,
        })
    }
}

/// 全局 prompt 历史；末尾为最近使用的一条。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PromptHistory {
    /// 条目列表，最多 [`PROMPT_HISTORY_LIMIT`] 条，末尾最新。
    entries: Vec<PromptHistoryEntry>,
}

/// 判断文本是否为合成唤醒/汇报/系统审批/异步问答注入消息（`<preview-result>` / `<background-result>` / `<build_approved>` / `<user_answer>`），
/// 此类合成文本禁止进入或回放至用户输入历史。
pub fn is_synthetic_report_history_text(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("<preview-result")
        || trimmed.starts_with("<background-result")
        || trimmed.starts_with("<build_approved ")
        || trimmed.starts_with("<build_approved>")
        || trimmed.starts_with("<user_answer ")
}

impl PromptHistory {
    /// 空历史。
    pub fn new() -> Self {
        Self::default()
    }

    /// 全部条目（旧 → 新，末尾为最近使用）。
    pub fn entries(&self) -> &[PromptHistoryEntry] {
        &self.entries
    }

    /// 是否没有任何条目。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 条目数量。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 取第 `index` 条（0 为最旧）；越界返回 `None`。
    pub fn get(&self, index: usize) -> Option<&PromptHistoryEntry> {
        self.entries.get(index)
    }

    /// 记录一条结构化历史：仅相邻完全相同时跳过，非相邻重复保留，超出上限裁剪最旧。
    ///
    /// 空白内容或超 [`PROMPT_HISTORY_MAX_BYTES`] 直接忽略并返回 `None`；写入成功返回规范化后的条目。
    pub fn record_entry(&mut self, text: &str, spans: &TrackedSpans) -> Option<PromptHistoryEntry> {
        if is_synthetic_report_history_text(text) {
            return None;
        }
        let entry = PromptHistoryEntry::normalized(text, spans)?;
        if self.entries.last() == Some(&entry) {
            return None;
        }
        self.entries.push(entry.clone());
        if self.entries.len() > PROMPT_HISTORY_LIMIT {
            let excess = self.entries.len() - PROMPT_HISTORY_LIMIT;
            self.entries.drain(..excess);
        }
        Some(entry)
    }

    /// 记录一条纯文本历史（无追踪区间）；返回历史是否发生变化。
    pub fn record(&mut self, text: &str) -> bool {
        self.record_entry(text, &TrackedSpans::default()).is_some()
    }

    /// 用启动时载入的条目整体替换（保持传入顺序，末尾为最新）。
    ///
    /// 逐条按 [`Self::record_entry`] 口径过滤并执行仅相邻去重。
    pub fn replace_all(&mut self, entries: Vec<PromptHistoryEntry>) {
        self.entries.clear();
        for entry in entries {
            let _ = self.record_entry(&entry.text, &entry.spans);
        }
    }
}

#[cfg(test)]
mod tests;

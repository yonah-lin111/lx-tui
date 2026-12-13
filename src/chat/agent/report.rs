//! 子 agent 汇报视图与 `<subagent_report>` XML 信封序列化。

use serde_json::{Value, json};

use super::{AgentRole, MAX_REPORT_BYTES};

/// 单份报告最多附带的变更文件路径条数。
pub const MAX_REPORT_CHANGED_PATHS: usize = 32;

/// 新版面板 `/report` 请求消息的固定首行：报告只填入主输入框，不自动投递。
pub const PANEL_REPORT_MARKER: &str = "[Report for main agent]";

/// 旧版自动汇报标记；仅用于识别历史报告轮。
pub const REPORT_REQUEST_MARKER: &str = "[Report to parent agent]";

/// 面板 `/report` 的来源头：`[Subagent report] 名字 · 角色 [· 标题]`。
pub fn subagent_report_header(
    nickname: Option<&str>,
    role: crate::chat::agent::AgentRole,
    title: &str,
) -> String {
    let name = nickname
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("agent");
    let mut header = format!("[Subagent report] {name} · {}", role.as_str());
    let title = title.trim();
    if !title.is_empty() {
        header.push_str(" · ");
        header.push_str(title);
    }
    header
}

/// BTW 报告来源头。
pub fn btw_report_header(title: &str) -> String {
    format!("[BTW report] {}", title.trim())
}

/// Web `/report` 来源头：`[Web report] <site>[ · <title>]`。
pub fn web_report_header(site_label: &str, title: Option<&str>) -> String {
    let site = site_label.trim();
    let mut header = format!("[Web report] {site}");
    if let Some(title) = title.map(str::trim).filter(|t| !t.is_empty()) {
        header.push_str(" · ");
        header.push_str(title);
    }
    header
}

/// 人类在详情面板显式要求汇报时注入的用户消息。
///
/// 指令只约束“写什么”，不把闲聊原文转发；报告正文仍由本轮 assistant 输出生成。
pub fn report_request_message(note: &str) -> String {
    let note = note.trim();
    let mut out = String::from(
        "[Report for main agent]\n\
Write a report for the main agent. Include only what it needs to act: the user's request, \
what you did or found, evidence (files, commands, results), current status, blockers, and \
next steps. Do not include greetings, small talk, or casual conversation. Be concise and factual.",
    );
    if !note.is_empty() {
        out.push_str("\nUser note: ");
        out.push_str(note);
    }
    out
}

/// 该用户消息是否是 `/report` 请求（新旧标记都识别）。
pub fn is_report_request(text: &str) -> bool {
    text.lines()
        .next()
        .map(str::trim)
        .is_some_and(|line| line == PANEL_REPORT_MARKER || line == REPORT_REQUEST_MARKER)
}

/// 汇报块数据源（父消息 `subagent_report_json` 反序列化）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentReportView {
    /// 稳定 agent id。
    pub agent_id: String,
    /// 可选唯一昵称（如 `"Turing"`；旧记录为 None）。
    pub nickname: Option<String>,
    /// 面向用户的短标题；旧记录为空。
    pub title: String,
    /// 角色。
    pub role: AgentRole,
    /// `completed` / `failed` / `cancelled`。
    pub status: String,
    /// 去重后的改动文件数。
    pub files_changed: usize,
    /// 改动文件相对路径（最多 [`MAX_REPORT_CHANGED_PATHS`] 条；旧报告为空）。
    pub changed_paths: Vec<String>,
    /// 子 turn 耗时（毫秒）。
    pub duration_ms: Option<i64>,
    /// 报告正文（已按上限截断）。
    pub body: String,
    /// 报告生成时刻（UTC 毫秒）。
    pub delivered_at_ms: i64,
}

impl SubagentReportView {
    /// 判断该汇报属于 subagent / external / shell 中的哪一类（基于稳定 ID 前缀，向后兼容旧记录）。
    pub fn background_kind(&self) -> crate::chat::background_result::BackgroundResultKind {
        if self.agent_id.starts_with("preview_") {
            crate::chat::background_result::BackgroundResultKind::Preview
        } else if self.agent_id.starts_with("sh_") {
            crate::chat::background_result::BackgroundResultKind::Shell
        } else if self.agent_id.starts_with("ext-") || self.agent_id.starts_with("hybrid_") {
            crate::chat::background_result::BackgroundResultKind::External
        } else {
            crate::chat::background_result::BackgroundResultKind::Subagent
        }
    }

    /// 若为右侧 Preview 提交汇报，解析其对应的轮次号（`preview_r<N>` → `Some(N)`）。
    pub fn preview_round_index(&self) -> Option<u32> {
        self.agent_id
            .strip_prefix("preview_r")
            .and_then(|s| s.parse::<u32>().ok())
    }

    /// 构造一条右侧 Preview 提交作答汇报视图（复用 `subagent_report_json` 持久化与折叠卡片渲染）。
    pub fn preview_report(
        round_index: u32,
        round_title: &str,
        answer_count: usize,
        body: String,
        delivered_at_ms: i64,
    ) -> Self {
        let clean_title = round_title.trim();
        let title = if clean_title.is_empty() {
            format!("Round {round_index} · {answer_count} answered")
        } else {
            format!("Round {round_index} · {clean_title} · {answer_count} answered")
        };
        Self {
            agent_id: format!("preview_r{round_index}"),
            nickname: Some("preview".to_string()),
            title,
            role: AgentRole::Executor,
            status: "submitted".to_string(),
            files_changed: 0,
            changed_paths: Vec::new(),
            duration_ms: None,
            body,
            delivered_at_ms,
        }
    }

    /// 构造一条后台 Shell 完成汇报视图（复用 `subagent_report_json` 持久化，无表结构变更）。
    pub fn shell_report(
        process_id: u64,
        command: String,
        status: String,
        duration_ms: Option<i64>,
        body: String,
        delivered_at_ms: i64,
    ) -> Self {
        Self {
            agent_id: format!("sh_{process_id}"),
            nickname: Some("shell".to_string()),
            title: command,
            role: AgentRole::Executor,
            status,
            files_changed: 0,
            changed_paths: Vec::new(),
            duration_ms,
            body,
            delivered_at_ms,
        }
    }

    /// 落库 JSON（`agent_subagent.report_json` 共用；消息侧批量存数组）。
    pub fn to_json(&self) -> String {
        self.to_value().to_string()
    }

    fn to_value(&self) -> Value {
        let mut obj = json!({
            "agent_id": self.agent_id,
            "title": self.title,
            "role": self.role.as_str(),
            "status": self.status,
            "files_changed": self.files_changed,
            "changed_paths": self.changed_paths,
            "duration_ms": self.duration_ms,
            "body": self.body,
            "delivered_at_ms": self.delivered_at_ms,
        });
        if let Some(nickname) = self.nickname.as_deref().filter(|s| !s.is_empty())
            && let Some(map) = obj.as_object_mut()
        {
            map.insert("nickname".to_string(), Value::String(nickname.to_string()));
        }
        obj
    }

    /// 从落库 JSON 还原单条报告；损坏返回 None。
    pub fn from_json(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        Self::from_value(&value)
    }

    fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            agent_id: value.get("agent_id")?.as_str()?.to_string(),
            nickname: value
                .get("nickname")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            title: value
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            role: AgentRole::parse(value.get("role")?.as_str()?)?,
            status: value.get("status")?.as_str()?.to_string(),
            files_changed: value
                .get("files_changed")
                .and_then(Value::as_u64)
                .unwrap_or_default() as usize,
            changed_paths: value
                .get("changed_paths")
                .and_then(Value::as_array)
                .map(|paths| {
                    paths
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|path| !path.is_empty())
                        .take(MAX_REPORT_CHANGED_PATHS)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            duration_ms: value.get("duration_ms").and_then(Value::as_i64),
            body: value.get("body")?.as_str()?.to_string(),
            delivered_at_ms: value
                .get("delivered_at_ms")
                .and_then(Value::as_i64)
                .unwrap_or_default(),
        })
    }

    /// 供 `wait_agent` 回放给父模型的报告文本：有变更文件时在末尾附加 `Changed files:`。
    pub fn body_with_changed_paths(&self) -> String {
        if self.changed_paths.is_empty() {
            return self.body.clone();
        }
        let shown: Vec<&str> = self
            .changed_paths
            .iter()
            .take(MAX_REPORT_CHANGED_PATHS)
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .collect();
        if shown.is_empty() {
            return self.body.clone();
        }
        let total = self.files_changed.max(self.changed_paths.len());
        let hidden = total.saturating_sub(shown.len());
        let suffix = if hidden > 0 {
            format!(" (+{hidden} more)")
        } else {
            String::new()
        };
        format!("{}\nChanged files: {}{suffix}", self.body, shown.join(", "))
    }
}

/// 消息 `subagent_report_json` 反序列化：新格式为数组，旧格式为单对象。
pub fn reports_from_json(text: &str) -> Vec<SubagentReportView> {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    match value {
        Value::Array(items) => items
            .iter()
            .filter_map(SubagentReportView::from_value)
            .collect(),
        Value::Object(_) => SubagentReportView::from_value(&value).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// 批量报告落库 JSON：统一存数组，单条也走数组。
pub fn reports_to_json(reports: &[SubagentReportView]) -> String {
    Value::Array(reports.iter().map(SubagentReportView::to_value).collect()).to_string()
}

/// 注入父会话的报告文本：纯文本 + XML 包裹 + 元字符转义。
pub fn format_report_envelope(report: &SubagentReportView) -> String {
    let mut body = escape_text(&truncate_report_body(&sanitize_control(&report.body)));
    if !report.changed_paths.is_empty() {
        let shown: Vec<String> = report
            .changed_paths
            .iter()
            .take(MAX_REPORT_CHANGED_PATHS)
            .map(|path| escape_text(&sanitize_control(path.trim())))
            .filter(|path| !path.is_empty())
            .collect();
        if !shown.is_empty() {
            body.push_str(&format!("\nChanged files: {}", shown.join(", ")));
            let total = report.files_changed.max(report.changed_paths.len());
            let hidden = total.saturating_sub(shown.len());
            if hidden > 0 {
                body.push_str(&format!(" (+{hidden} more)"));
            }
        }
    }
    let duration = report
        .duration_ms
        .map(|value| format!("{value}"))
        .unwrap_or_else(|| "unknown".to_string());
    let nickname_attr = report
        .nickname
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|nick| format!(" nickname=\"{}\"", escape_attribute(nick.trim())))
        .unwrap_or_default();
    format!(
        "<subagent_report agent_id=\"{}\"{} title=\"{}\" role=\"{}\" status=\"{}\" files_changed=\"{}\" duration_ms=\"{}\">\n{}\n</subagent_report>",
        escape_attribute(&report.agent_id),
        nickname_attr,
        escape_attribute(&report.title),
        report.role.as_str(),
        escape_attribute(&report.status),
        report.files_changed,
        duration,
        body,
    )
}

/// 生成半程汇报正文：优先保留已生成的最后文本，否则汇总工具进展与变更文件。
pub fn synthesize_partial_report_body(
    last_text: &str,
    completed_tools: usize,
    changed_paths: &[String],
    reason_label: &str,
) -> String {
    if !last_text.trim().is_empty() {
        return format!("[Partial report ({reason_label})]\n{}", last_text.trim());
    }
    let files_note = if changed_paths.is_empty() {
        "no files modified".to_string()
    } else {
        format!(
            "modified {} file(s): {}",
            changed_paths.len(),
            changed_paths.join(", ")
        )
    };
    format!(
        "[Partial report ({reason_label})] Completed {completed_tools} tool step(s); {files_note}."
    )
}

/// 报告正文截断（按字节上限，且不切断 UTF-8 字符）。
pub fn truncate_report_body(body: &str) -> String {
    if body.len() <= MAX_REPORT_BYTES {
        return body.to_string();
    }
    let mut end = MAX_REPORT_BYTES;
    while end > 0 && !body.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[truncated]", &body[..end])
}

/// 剥离 ANSI/控制字符（保留换行与制表符）。
fn sanitize_control(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            } else {
                let _ = chars.next();
            }
            continue;
        }
        if ch == '\n' || ch == '\t' || !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

/// 报告正文净化：一次性 `/report` 的模型输出在写入输入框前走同一套规则。
pub fn sanitize_report_text(text: &str) -> String {
    sanitize_control(text)
}

/// 正文 XML 元字符转义（防止伪造信封边界）。
fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 属性值转义（含引号）。
fn escape_attribute(text: &str) -> String {
    escape_text(text).replace('"', "&quot;")
}

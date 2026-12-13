//! 后台任务（subagent / external / shell）统一 `<background-result>` XML 汇报渲染。
//!
//! 参照 `opencode-v2` 的 `BackgroundResult.render`：
//! - 每条完成的后台任务渲染为独立的 `<background-result kind="..." ...>...</background-result>`；
//! - 单批可包含 1 条或多条混合类型的汇报；
//! - 若仍有其他后台任务在运行，末尾附带英文 `Background work still running:` 清单；
//! - 严禁在本模块输出任何要求调用 `wait_agent` 或轮询的提示。

/// 后台汇报来源类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundResultKind {
    #[default]
    Subagent,
    External,
    Shell,
    Preview,
}

impl BackgroundResultKind {
    /// `<background-result kind="...">` 属性值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Subagent => "subagent",
            Self::External => "external",
            Self::Shell => "shell",
            Self::Preview => "preview",
        }
    }
}

/// 单条后台完成汇报条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundResultEntry {
    pub kind: BackgroundResultKind,
    /// subagent: `agent_id`; external: `agent_id`; shell: `sh_<session_id>`。
    pub id: String,
    /// `completed` / `running` / `failed` / `error` / `interrupted` / `cancelled` / `timed_out`。
    pub state: String,
    /// subagent/external: 短标题；shell: 命令原文。
    pub description: String,
    /// 可选附加属性（如 `role` / `provider` / `nickname` / `exit_code` / `duration`）。
    pub meta: Vec<(String, String)>,
    /// 汇报正文（调用方已做截断）。
    pub body: String,
}

/// 仍在后台运行中的任务摘要条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StillRunningItem {
    pub kind: BackgroundResultKind,
    pub summary: String,
}

/// 转义 XML 属性值中的特殊字符。
fn escape_xml_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\n' => out.push(' '),
            '\r' => {}
            _ => out.push(ch),
        }
    }
    out
}

/// 渲染单条 `<background-result ...>...</background-result>` XML 块。
pub fn render_single_background_result(entry: &BackgroundResultEntry) -> String {
    let mut header = format!(
        "<background-result kind=\"{}\" id=\"{}\" state=\"{}\"",
        entry.kind.as_str(),
        escape_xml_attr(&entry.id),
        escape_xml_attr(&entry.state),
    );
    for (key, value) in &entry.meta {
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() || value.is_empty() {
            continue;
        }
        header.push(' ');
        header.push_str(key);
        header.push_str("=\"");
        header.push_str(&escape_xml_attr(value));
        header.push('"');
    }
    let desc_attr = match entry.kind {
        BackgroundResultKind::Shell => "command",
        BackgroundResultKind::Subagent
        | BackgroundResultKind::External
        | BackgroundResultKind::Preview => "description",
    };
    let desc = entry.description.trim();
    if !desc.is_empty() {
        header.push(' ');
        header.push_str(desc_attr);
        header.push_str("=\"");
        header.push_str(&escape_xml_attr(desc));
        header.push('"');
    }
    header.push('>');

    let body = entry.body.trim();
    let content = if body.is_empty() {
        match entry.kind {
            BackgroundResultKind::Subagent => "Subagent completed without a text response.",
            BackgroundResultKind::External => "External agent completed without a text response.",
            BackgroundResultKind::Shell => "(no output)",
            BackgroundResultKind::Preview => "Preview submitted without answers.",
        }
    } else {
        body
    };
    format!("{header}\n{content}\n</background-result>")
}

/// 渲染整批后台汇报（1 条或多条），并在存在未完成后台任务时附带运行中清单。
pub fn render_background_results(
    entries: &[BackgroundResultEntry],
    still_running: &[StillRunningItem],
) -> String {
    let mut out = entries
        .iter()
        .map(render_single_background_result)
        .collect::<Vec<_>>()
        .join("\n\n");

    if !still_running.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str("Background work still running:\n");
        for (idx, item) in still_running.iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            out.push_str("- ");
            out.push_str(item.kind.as_str());
            out.push_str(": ");
            out.push_str(item.summary.trim());
        }
        out.push_str(
            "\n\nNote: Remaining background work will report back automatically via \
             <background-result>. Continue non-overlapping work, or briefly update the user \
             and end your response.",
        );
    }

    out
}

/// 格式化耗时为简洁英文标签（如 `1.2s` / `450ms`）。
pub fn format_duration_attr(duration_ms: i64) -> String {
    let ms = duration_ms.max(0);
    if ms < 1_000 {
        format!("{ms}ms")
    } else {
        format!("{:.1}s", ms as f64 / 1_000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_single_subagent_report_with_escaped_attributes() {
        let xml = render_single_background_result(&BackgroundResultEntry {
            kind: BackgroundResultKind::Subagent,
            id: "sub-1".into(),
            state: "completed".into(),
            description: "Inspect \"A & B\" <module>\nline2".into(),
            meta: vec![("role".into(), "explorer".into())],
            body: "Found 3 callers.".into(),
        });
        assert_eq!(
            xml,
            "<background-result kind=\"subagent\" id=\"sub-1\" state=\"completed\" role=\"explorer\" description=\"Inspect &quot;A &amp; B&quot; &lt;module&gt; line2\">\nFound 3 callers.\n</background-result>"
        );
    }

    #[test]
    fn renders_mixed_batch_with_still_running_summary() {
        let batch = render_background_results(
            &[
                BackgroundResultEntry {
                    kind: BackgroundResultKind::Subagent,
                    id: "sub-1".into(),
                    state: "completed".into(),
                    description: "Explore code".into(),
                    meta: vec![("role".into(), "explorer".into())],
                    body: "Done.".into(),
                },
                BackgroundResultEntry {
                    kind: BackgroundResultKind::Shell,
                    id: "sh_7".into(),
                    state: "completed".into(),
                    description: "cargo test".into(),
                    meta: vec![
                        ("exit_code".into(), "0".into()),
                        ("duration".into(), format_duration_attr(14_200)),
                    ],
                    body: "test result: ok.".into(),
                },
            ],
            &[StillRunningItem {
                kind: BackgroundResultKind::External,
                summary: "ext-2 (codex): Audit migrations".into(),
            }],
        );
        assert!(batch.contains("<background-result kind=\"subagent\" id=\"sub-1\""));
        assert!(batch.contains(
            "<background-result kind=\"shell\" id=\"sh_7\" state=\"completed\" exit_code=\"0\" duration=\"14.2s\" command=\"cargo test\">"
        ));
        assert!(batch.contains(
            "Background work still running:\n- external: ext-2 (codex): Audit migrations"
        ));
        assert!(!batch.contains("wait_agent"));
    }

    #[test]
    fn empty_body_falls_back_by_kind() {
        let sub = render_single_background_result(&BackgroundResultEntry {
            kind: BackgroundResultKind::Subagent,
            id: "sub-2".into(),
            state: "completed".into(),
            description: "Quick check".into(),
            meta: Vec::new(),
            body: "   ".into(),
        });
        assert!(sub.contains("Subagent completed without a text response."));

        let shell = render_single_background_result(&BackgroundResultEntry {
            kind: BackgroundResultKind::Shell,
            id: "sh_9".into(),
            state: "completed".into(),
            description: "true".into(),
            meta: Vec::new(),
            body: String::new(),
        });
        assert!(shell.contains("(no output)"));
    }
}

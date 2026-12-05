//! `/btw` 参考上下文的动态预算计算、结构化渲染与两级渐进降级。
//!
//! 设计目标：
//! - 按模型 `context_limit` 动态分配 `<btw-context>` 预算（大窗口最高 512 KiB，缺失兜底 128 KiB）；
//! - 预算内全保真保留所有对话与终态工具输出（优先 `model_output`，回退剥离 UI diff 后的 `result_json`）；
//! - 超预算时采用两级结构化降级，绝不按字符从头部切碎 XML 或丢弃当前 QA 锚点：
//!   1. **Level 1（保正文、压旧工具）**：从最老轮次起将工具结果折叠为单行 `[tool <name> <status>]`，
//!      优先保全全部对话正文；
//!   2. **Level 2（整条消息边界裁剪）**：折叠工具后仍超限时，按完整消息边界丢弃最老非锚点条目，
//!      并在段首插入 `<btw-context-truncated omitted-messages="N"/>`。

use std::collections::HashMap;

use crate::db::chat::ChatMessage;

use super::BtwAgentReference;

/// 大窗口模型下参考预算下限（当可用上下文充足时至少保留 48 KiB 字符）。
const MIN_REFERENCE_CHARS: usize = 48 * 1024;
/// 模型未声明 `context_limit` 时的兜底参考字符预算（约 32K tokens）。
const DEFAULT_REFERENCE_CHARS: usize = 128 * 1024;
/// 大窗口模型的参考字符预算封顶（512 KiB 字符 ≈ 128K tokens），防止单次 `/btw` 无限膨胀。
const MAX_REFERENCE_CHARS: usize = 512 * 1024;
/// 极端小窗口下仍保留的最低参考字符数（防止锚点 QA 被彻底清空）。
const FLOOR_REFERENCE_CHARS: usize = 4 * 1024;
/// 为 `/btw` 的输出与多步只读工具调用（`read`/`search`）预留的 token 空间。
const OUTPUT_AND_TOOL_RESERVE_TOKENS: u64 = 16 * 1024;
/// 参考上下文最多占用剩余可用上下文的比例（60%）。
const REFERENCE_BUDGET_NUMERATOR: u64 = 60;
const REFERENCE_BUDGET_DENOMINATOR: u64 = 100;
/// 与 `chat::context` 一致的保守估算口径：每 token 约 4 字符。
const CHARS_PER_TOKEN: usize = 4;
/// 单条消息正文上限。
const MAX_MESSAGE_CHARS: usize = 8 * 1024;
/// 单条工具结果完整模式上限。
const MAX_TOOL_RESULT_CHARS: usize = 2 * 1024;

/// 生效的 compact 摘要段（父会话或 BTW 子会话）。
pub(super) struct CompactSummaryRef<'a> {
    pub model_label: &'a str,
    pub summary_text: &'a str,
}

/// 构建 `<btw-context>` 所需的全部结构化输入。
pub(super) struct ReferenceInput<'a> {
    pub parent_session_id: &'a str,
    pub qa_anchor_id: &'a str,
    pub anchor_turn_index: i64,
    pub answerer_label: &'a str,
    pub main_messages: &'a [&'a ChatMessage],
    pub main_compact: Option<CompactSummaryRef<'a>>,
    pub references: &'a [BtwAgentReference],
    pub btw_messages: &'a [&'a ChatMessage],
    pub btw_labels: &'a HashMap<String, String>,
    pub btw_compact: Option<CompactSummaryRef<'a>>,
    pub context_limit: Option<u64>,
    pub fixed_prompt_chars: usize,
}

struct RenderedTool {
    compact_line: String,
    compact_chars: usize,
    full_block: String,
    full_chars: usize,
}

struct RenderedEntry {
    /// 是否为当前 QA 锚点消息（受保护：第 2 级裁剪永不丢弃）。
    is_anchor: bool,
    /// 是否属于当前 QA 锚点所在轮次（第 1 级工具折叠时最后降级）。
    is_anchor_turn: bool,
    /// 头部与对话正文（`[role]\n...` + 可选失败/中断状态行）。
    header_and_text: String,
    header_and_text_chars: usize,
    /// 该消息内已终态工具（`completed`/`failed`）。
    tools: Vec<RenderedTool>,
    /// 当前是否已降级为单行工具摘要。
    tools_compacted: bool,
}

impl RenderedEntry {
    fn char_len(&self) -> usize {
        let tools_len: usize = self
            .tools
            .iter()
            .map(|tool| {
                if self.tools_compacted {
                    tool.compact_chars
                } else {
                    tool.full_chars
                }
            })
            .sum();
        // 末尾补一个 '\n' 分隔条目。
        self.header_and_text_chars + tools_len + 1
    }

    fn savings_if_compact_tools(&self) -> usize {
        if self.tools_compacted || self.tools.is_empty() {
            return 0;
        }
        self.tools
            .iter()
            .map(|tool| tool.full_chars.saturating_sub(tool.compact_chars))
            .sum()
    }

    fn write_to(&self, out: &mut String) {
        out.push_str(&self.header_and_text);
        for tool in &self.tools {
            if self.tools_compacted {
                out.push_str(&tool.compact_line);
            } else {
                out.push_str(&tool.full_block);
            }
        }
        out.push('\n');
    }
}

/// 按模型 `context_limit` 与固定请求开销动态计算 `<btw-context>` 字符预算。
pub(super) fn compute_reference_budget_chars(
    context_limit: Option<u64>,
    fixed_prompt_chars: usize,
) -> usize {
    let Some(limit) = context_limit else {
        return DEFAULT_REFERENCE_CHARS;
    };
    let fixed_tokens = fixed_prompt_chars.div_ceil(CHARS_PER_TOKEN) as u64;
    // 小模型（如 8K/16K）按上限的 25% 封顶输出/工具预留，避免直接扣成 0。
    let reserve = OUTPUT_AND_TOOL_RESERVE_TOKENS.min(limit / 4);
    let available_tokens = limit.saturating_sub(reserve).saturating_sub(fixed_tokens);
    let target_tokens =
        available_tokens.saturating_mul(REFERENCE_BUDGET_NUMERATOR) / REFERENCE_BUDGET_DENOMINATOR;
    let target_chars = usize::try_from(target_tokens.saturating_mul(CHARS_PER_TOKEN as u64))
        .unwrap_or(MAX_REFERENCE_CHARS);
    if target_chars < MIN_REFERENCE_CHARS {
        target_chars.max(FLOOR_REFERENCE_CHARS)
    } else {
        target_chars.min(MAX_REFERENCE_CHARS)
    }
}

/// 组装带预算控制与两级结构化降级的 `<btw-context>` 文本。
#[allow(dead_code)]
pub(super) fn build_reference(input: ReferenceInput<'_>) -> String {
    let budget = compute_reference_budget_chars(input.context_limit, input.fixed_prompt_chars);
    let empty_labels = HashMap::new();
    let mut main_entries = build_entries(
        input.main_messages,
        &empty_labels,
        Some((input.qa_anchor_id, input.anchor_turn_index)),
    );
    let mut btw_entries = build_entries(input.btw_messages, input.btw_labels, None);

    let header = format!(
        "<btw-context parent-session=\"{}\" qa-anchor=\"{}\" answerer=\"{}\">\n",
        escape_xml(input.parent_session_id),
        escape_xml(input.qa_anchor_id),
        escape_xml(input.answerer_label),
    );
    let main_compact_xml = input.main_compact.as_ref().map(render_compact_summary);
    let btw_compact_xml = input.btw_compact.as_ref().map(render_compact_summary);
    let mut agent_refs_xml = String::new();
    for agent in input.references {
        agent_refs_xml.push_str(&format!(
            "<agent-reference agent-id=\"{}\" role=\"{}\" status=\"{}\">\n{}\n</agent-reference>\n",
            escape_xml(&agent.agent_id),
            escape_xml(&agent.role),
            escape_xml(&agent.status),
            escape_xml(&agent.summary),
        ));
    }

    let has_btw_section = btw_compact_xml.is_some() || !btw_entries.is_empty();
    let envelope_chars = header.chars().count()
        + "<main-reference>\n</main-reference>\n".chars().count()
        + main_compact_xml
            .as_deref()
            .map_or(0, |text| text.chars().count())
        + agent_refs_xml.chars().count()
        + if has_btw_section {
            "<btw-history>\n</btw-history>\n".chars().count()
                + btw_compact_xml
                    .as_deref()
                    .map_or(0, |text| text.chars().count())
        } else {
            0
        }
        + "</btw-context>".chars().count();

    let mut total_chars = envelope_chars
        + main_entries
            .iter()
            .map(RenderedEntry::char_len)
            .sum::<usize>()
        + btw_entries
            .iter()
            .map(RenderedEntry::char_len)
            .sum::<usize>();

    // ── Level 1：保正文、压旧工具（先非锚点主轮 → 再锚点主轮 → 再 BTW 历史） ──
    if total_chars > budget {
        for entry in main_entries.iter_mut().filter(|e| !e.is_anchor_turn) {
            if total_chars <= budget {
                break;
            }
            let saved = entry.savings_if_compact_tools();
            if saved > 0 {
                entry.tools_compacted = true;
                total_chars = total_chars.saturating_sub(saved);
            }
        }
        for entry in main_entries.iter_mut().filter(|e| e.is_anchor_turn) {
            if total_chars <= budget {
                break;
            }
            let saved = entry.savings_if_compact_tools();
            if saved > 0 {
                entry.tools_compacted = true;
                total_chars = total_chars.saturating_sub(saved);
            }
        }
        for entry in &mut btw_entries {
            if total_chars <= budget {
                break;
            }
            let saved = entry.savings_if_compact_tools();
            if saved > 0 {
                entry.tools_compacted = true;
                total_chars = total_chars.saturating_sub(saved);
            }
        }
    }

    // ── Level 2：整条消息边界裁剪（永不切碎 XML，永不丢弃当前 QA 锚点） ──
    let mut omitted_main = 0usize;
    while total_chars > budget {
        let Some(pos) = main_entries.iter().position(|entry| !entry.is_anchor) else {
            break;
        };
        let removed = main_entries.remove(pos);
        total_chars = total_chars.saturating_sub(removed.char_len());
        if omitted_main == 0 {
            // 首次引入截断标注时计入其长度（约 52 字符）。
            total_chars = total_chars.saturating_add(52);
        }
        omitted_main += 1;
    }
    let mut omitted_btw = 0usize;
    while total_chars > budget && !btw_entries.is_empty() {
        let removed = btw_entries.remove(0);
        total_chars = total_chars.saturating_sub(removed.char_len());
        if omitted_btw == 0 {
            total_chars = total_chars.saturating_add(52);
        }
        omitted_btw += 1;
    }

    // ── XML 组装（保证所有开闭标签完整） ──
    let mut out = String::with_capacity(total_chars.min(MAX_REFERENCE_CHARS) + 256);
    out.push_str(&header);
    out.push_str("<main-reference>\n");
    if omitted_main > 0 {
        out.push_str(&format!(
            "<btw-context-truncated omitted-messages=\"{omitted_main}\"/>\n"
        ));
    }
    if let Some(summary) = main_compact_xml.as_deref() {
        out.push_str(summary);
    }
    for entry in &main_entries {
        entry.write_to(&mut out);
    }
    out.push_str("</main-reference>\n");
    out.push_str(&agent_refs_xml);
    if btw_compact_xml.is_some() || !btw_entries.is_empty() || omitted_btw > 0 {
        out.push_str("<btw-history>\n");
        if omitted_btw > 0 {
            out.push_str(&format!(
                "<btw-context-truncated omitted-messages=\"{omitted_btw}\"/>\n"
            ));
        }
        if let Some(summary) = btw_compact_xml.as_deref() {
            out.push_str(summary);
        }
        for entry in &btw_entries {
            entry.write_to(&mut out);
        }
        out.push_str("</btw-history>\n");
    }
    out.push_str("</btw-context>");
    out
}

fn render_compact_summary(summary: &CompactSummaryRef<'_>) -> String {
    format!(
        "<compact-summary model=\"{}\">\n{}\n</compact-summary>\n",
        escape_xml(summary.model_label),
        summary.summary_text.trim()
    )
}

fn build_entries(
    messages: &[&ChatMessage],
    labels: &HashMap<String, String>,
    anchor_info: Option<(&str, i64)>,
) -> Vec<RenderedEntry> {
    let mut entries = Vec::new();
    for message in messages {
        if message.status == "streaming" || message.kind != "chat" {
            continue;
        }
        let role = if message.role == "user" {
            "user".to_string()
        } else {
            labels
                .get(&message.external_id)
                .cloned()
                .unwrap_or_else(|| "assistant".to_string())
        };
        let mut header_and_text = format!("[{role}]\n");
        for part in &message.parts {
            if part.kind != "text" {
                continue;
            }
            header_and_text.push_str(&clip(&part.content, MAX_MESSAGE_CHARS));
            header_and_text.push('\n');
        }
        if message.role == "assistant" && message.status != "complete" {
            if message.status == "failed"
                && let Some(code) = message
                    .error_code
                    .as_deref()
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
            {
                header_and_text.push_str(&format!("[status: failed ({code})]\n"));
            } else {
                header_and_text.push_str(&format!("[status: {}]\n", message.status));
            }
        }
        let mut tools = Vec::new();
        if message.role == "assistant" {
            for tool in &message.tools {
                if tool.status != "completed" && tool.status != "failed" {
                    continue;
                }
                if crate::chat::tools::cwd::auto_switch_parent_call_id(&tool.call_id).is_some() {
                    continue;
                }
                let body = tool
                    .model_output
                    .as_deref()
                    .filter(|text| !text.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        (tool.status == "failed")
                            .then_some(tool.error_text.as_deref())
                            .flatten()
                            .filter(|text| !text.is_empty())
                            .map(str::to_string)
                    })
                    .or_else(|| {
                        tool.result_json
                            .as_deref()
                            .filter(|text| !text.is_empty())
                            .map(crate::chat::context::strip_ui_diff_json)
                    })
                    .unwrap_or_else(|| "(no result)".to_string());
                let compact_line = format!("[tool {} {}]\n", tool.name, tool.status);
                let full_block = format!(
                    "[tool {} {}]\n{}\n",
                    tool.name,
                    tool.status,
                    clip(&body, MAX_TOOL_RESULT_CHARS)
                );
                let compact_chars = compact_line.chars().count();
                let full_chars = full_block.chars().count();
                tools.push(RenderedTool {
                    compact_line,
                    compact_chars,
                    full_block,
                    full_chars,
                });
            }
        }
        let header_and_text_chars = header_and_text.chars().count();
        let (is_anchor, is_anchor_turn) = match anchor_info {
            Some((anchor_id, anchor_turn)) => (
                message.external_id == anchor_id,
                message.turn_index == anchor_turn,
            ),
            None => (false, false),
        };
        entries.push(RenderedEntry {
            is_anchor,
            is_anchor_turn,
            header_and_text,
            header_and_text_chars,
            tools,
            tools_compacted: false,
        });
    }
    entries
}

fn clip(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str(" …[truncated]");
    out
}

pub(super) fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            ch if ch.is_control() && ch != '\n' && ch != '\t' => out.push(' '),
            ch => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::chat::{ChatPart, ToolCallRecord};

    fn msg(
        id: &str,
        seq: i64,
        turn: i64,
        role: &str,
        status: &str,
        text: &str,
        tools: Vec<ToolCallRecord>,
    ) -> ChatMessage {
        ChatMessage {
            external_id: id.into(),
            sequence: seq,
            turn_index: turn,
            kind: "chat".into(),
            role: role.into(),
            status: status.into(),
            model_provider: None,
            model_id: None,
            variant: None,
            stop_reason: None,
            error_code: (status == "failed").then(|| "timeout".into()),
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            created_at_ms: 0,
            completed_at_ms: None,
            user_shell: None,
            subagent_reports: None,
            attachments: Vec::new(),
            parts: vec![ChatPart {
                position: 0,
                kind: "text".into(),
                content: text.into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            }],
            tools,
            turn_stats: Default::default(),
            turn_context: None,
        }
    }

    fn heavy_tool(idx: usize) -> ToolCallRecord {
        ToolCallRecord {
            call_id: format!("call-{idx}"),
            message_id: "a".into(),
            name: "read".into(),
            arguments_json: r#"{"path":"src/lib.rs"}"#.into(),
            position: idx as i64,
            status: "completed".into(),
            result_json: Some("R".repeat(2000)),
            error_text: None,
            started_at_ms: 0,
            completed_at_ms: Some(1),
            duration_ms: Some(1),
            model_output: Some(format!("TOOL_OUT_{idx}_") + &"X".repeat(1900)),
        }
    }

    #[test]
    fn compute_reference_budget_scales_with_context_limit() {
        assert_eq!(
            compute_reference_budget_chars(None, 2_000),
            DEFAULT_REFERENCE_CHARS
        );
        assert_eq!(
            compute_reference_budget_chars(Some(1_048_576), 4_000),
            MAX_REFERENCE_CHARS
        );
        let mid = compute_reference_budget_chars(Some(32_768), 4_000);
        assert!(
            (MIN_REFERENCE_CHARS..MAX_REFERENCE_CHARS).contains(&mid),
            "32K budget should be ~55K chars: {mid}"
        );
        let small = compute_reference_budget_chars(Some(4_096), 4_000);
        assert!(
            (FLOOR_REFERENCE_CHARS..MIN_REFERENCE_CHARS).contains(&small),
            "4K budget should scale proportionally above floor: {small}"
        );
        let tiny = compute_reference_budget_chars(Some(2_048), 4_000);
        assert_eq!(tiny, FLOOR_REFERENCE_CHARS);
    }

    #[test]
    fn build_reference_applies_level1_tool_compaction_before_dropping_dialogue() {
        let m0 = msg("u0", 0, 0, "user", "complete", "QUESTION_ONE", Vec::new());
        let m1 = msg(
            "a0",
            1,
            0,
            "assistant",
            "complete",
            "ANSWER_ONE",
            (0..30).map(heavy_tool).collect(),
        );
        let m2 = msg("u1", 2, 1, "user", "complete", "QUESTION_TWO", Vec::new());
        let m3 = msg(
            "a1",
            3,
            1,
            "assistant",
            "failed",
            "PARTIAL_TWO",
            (30..80).map(heavy_tool).collect(),
        );
        let m4 = msg("u2", 4, 2, "user", "complete", "继续执行", Vec::new());
        let refs = [&m0, &m1, &m2, &m3, &m4];
        let empty = HashMap::new();

        // 1M 窗口：预算 512 KiB → 100% 无损保留全部对话与工具输出。
        let full = build_reference(ReferenceInput {
            parent_session_id: "sess-1",
            qa_anchor_id: "u2",
            anchor_turn_index: 2,
            answerer_label: "lx",
            main_messages: &refs,
            main_compact: None,
            references: &[],
            btw_messages: &[],
            btw_labels: &empty,
            btw_compact: None,
            context_limit: Some(1_048_576),
            fixed_prompt_chars: 4_000,
        });
        assert!(full.starts_with("<btw-context "));
        assert!(full.ends_with("</btw-context>"));
        assert!(!full.contains("<btw-context-truncated"));
        assert!(full.contains("QUESTION_ONE"));
        assert!(full.contains("TOOL_OUT_0_"));
        assert!(full.contains("[status: failed (timeout)]"));
        assert!(full.contains("继续执行"));

        // 32K 小窗口：预算 ~55K < 总长 ~160K → Level 1 折叠工具，0 条消息丢失，全部正文 100% 保留。
        let compacted = build_reference(ReferenceInput {
            parent_session_id: "sess-1",
            qa_anchor_id: "u2",
            anchor_turn_index: 2,
            answerer_label: "lx",
            main_messages: &refs,
            main_compact: None,
            references: &[],
            btw_messages: &[],
            btw_labels: &empty,
            btw_compact: None,
            context_limit: Some(32_768),
            fixed_prompt_chars: 4_000,
        });
        assert!(compacted.starts_with("<btw-context "));
        assert!(compacted.ends_with("</btw-context>"));
        assert!(
            !compacted.contains("<btw-context-truncated"),
            "Level 1 折叠工具后足够装下，不应丢弃任何对话消息"
        );
        for needle in [
            "QUESTION_ONE",
            "ANSWER_ONE",
            "QUESTION_TWO",
            "PARTIAL_TWO",
            "继续执行",
            "[tool read completed]",
        ] {
            assert!(compacted.contains(needle), "missing {needle}");
        }
        assert!(
            !compacted.contains("TOOL_OUT_0_"),
            "最老轮次工具输出应被折叠为单行摘要"
        );
    }

    #[test]
    fn build_reference_level2_drops_whole_non_anchor_messages_and_keeps_valid_xml() {
        let long_a = format!("OLD_MSG_A_{}", "A".repeat(3_500));
        let long_b = format!("OLD_MSG_B_{}", "B".repeat(3_500));
        let m0 = msg("u0", 0, 0, "user", "complete", &long_a, Vec::new());
        let m1 = msg("a0", 1, 0, "assistant", "complete", &long_b, Vec::new());
        let m2 = msg(
            "u1",
            2,
            1,
            "user",
            "complete",
            "ANCHOR_QUESTION",
            Vec::new(),
        );
        let refs = [&m0, &m1, &m2];
        let empty = HashMap::new();

        let trimmed = build_reference(ReferenceInput {
            parent_session_id: "sess-1",
            qa_anchor_id: "u1",
            anchor_turn_index: 1,
            answerer_label: "lx",
            main_messages: &refs,
            main_compact: None,
            references: &[],
            btw_messages: &[],
            btw_labels: &empty,
            btw_compact: None,
            context_limit: Some(4_096),
            fixed_prompt_chars: 4_000,
        });
        assert!(trimmed.starts_with("<btw-context "));
        assert!(trimmed.contains("<main-reference>\n<btw-context-truncated omitted-messages=\""));
        assert!(trimmed.contains("</main-reference>\n"));
        assert!(trimmed.ends_with("</btw-context>"));
        assert!(trimmed.contains("ANCHOR_QUESTION"), "锚点 QA 绝不可被裁剪");
        assert!(!trimmed.contains("OLD_MSG_A_"), "最老消息应被整条丢弃");
    }
}

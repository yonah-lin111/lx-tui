//! Plan 批准切 Build 的系统事件卡片（`◆ Build approved`）：
//!
//! ```text
//! ◆ Build approved · v:57be78a1 · 16:05
//!   ├─ plan → build · Demo plan
//!   ├─ docs: docs/feature/demo/design.md
//!   └─ Approved. Proceed with implementing the reviewed plan in Build mode.
//!      … 4 more lines
//! ```
//!
//! - 与 `◆ Working directory` / `◆ Permission switched` / `◆ Model switched` 共用 [`SystemCard`]；
//! - 使用菱形系统事件标记 `◆`（`StepKind::System`）与 `style::chat_system_event()`，绝不渲染成
//!   `> ` 用户消息，也不被置顶行当成用户输入钉住；
//! - 元信息行默认可见（`plan → build`、审定标题、文档路径、可选用户附言）；
//! - 完整注入给模型的英文交接提示词默认折叠（超过阈值时点击展开/收起）。

use std::hash::{Hash, Hasher};

use crate::app::state::ChatMessageView;
use crate::chat::work_mode::{BuildApprovedPromptInfo, parse_build_approved_prompt};
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};

/// 为 `◆ Build approved` 卡片计算稳定内容指纹（供二级块缓存失效判定）。
pub(super) fn block_signature(
    message: &ChatMessageView,
    created_at_ms: Option<i64>,
    expanded: bool,
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    "build_approved_card".hash(&mut hasher);
    message.id.hash(&mut hasher);
    created_at_ms.hash(&mut hasher);
    message.text().hash(&mut hasher);
    expanded.hash(&mut hasher);
    hasher.finish()
}

/// 构造 `◆ Build approved` 系统事件卡片（折叠 / 展开同一构造器）。
pub(super) fn build(
    message: &ChatMessageView,
    created_at_ms: Option<i64>,
    width: u16,
    expanded: bool,
) -> SystemCard {
    let raw = message.text();
    let parsed = parse_build_approved_prompt(&raw);
    let mark = StepMark::Done.segment(StepKind::System, 0, false);

    let mut header = vec![Segment::new(
        format!("{mark}{}", text::work_mode::LX_BUILD_APPROVED_NOTICE_TITLE),
        style::chat_system_event(),
    )];
    if let Some(ref info) = parsed {
        if info.compacted {
            header.push(Segment::new(" · compacted", style::muted()));
        }
        if let Some(ref ver) = info.version
            && !ver.is_empty()
        {
            header.push(Segment::new(format!(" · v:{ver}"), style::muted()));
        }
    }
    if let Some(ts) = created_at_ms
        && ts > 0
    {
        let time_label = crate::platform::local_time_label(ts);
        header.push(Segment::new(format!(" · {time_label}"), style::muted()));
    }

    let meta = parsed
        .as_ref()
        .map(build_meta_nodes)
        .unwrap_or_else(|| vec![transition_node(None)]);

    let prompt_text = parsed
        .as_ref()
        .map(|info| info.prompt_body.as_str())
        .unwrap_or_else(|| raw.trim());
    let prompt_lines = super::tool::muted_markdown_lines(prompt_text, body_width(width));

    SystemCard::new(width, header, meta, prompt_lines, expanded)
}

fn transition_node(title: Option<&str>) -> Node {
    let mut segs = vec![
        Segment::new("plan", style::muted()),
        Segment::new(text::agent::FILE_DIFF_MOVE_SEP, style::chat_system_event()),
        Segment::new("build", style::muted()),
    ];
    if let Some(title) = title.map(str::trim).filter(|t| !t.is_empty()) {
        segs.push(Segment::new(" · ", style::muted()));
        segs.push(Segment::new(title, style::text()));
    }
    Node::new(segs)
}

fn build_meta_nodes(info: &BuildApprovedPromptInfo) -> Vec<Node> {
    let mut nodes = vec![transition_node(info.title.as_deref())];
    if !info.docs.is_empty() {
        nodes.push(Node::new(vec![
            Segment::new(
                format!("{}: ", text::work_mode::LX_BUILD_REVIEW_CTX_DOCS),
                style::muted(),
            ),
            Segment::new(info.docs.join(", "), style::chat_tool_param()),
        ]));
    }
    if let Some(note) = info
        .user_note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let single_line = note.lines().next().unwrap_or(note).trim();
        nodes.push(Node::new(vec![
            Segment::new("note: ", style::muted()),
            Segment::new(single_line, style::text()),
        ]));
    }
    nodes
}

#[cfg(test)]
mod tests;

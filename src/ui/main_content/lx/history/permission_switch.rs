//! 沙箱权限切换提示（permission switch notice）的物理行布局与绘制。
//!
//! 系统事件步骤卡片（与 [`super::compact`] / [`super::model_switch`] / [`super::rewind`] 共用
//! [`super::system_event::SystemCard`]）：
//! - 标题行：菱形标记 `◆`（`StepKind::System`）+ `Permission switched · HH:MM`（标题 `chat_system_event`，时间 `muted`）；
//! - 元信息默认可见：去重合并为单行 `<from> → <to>`（如 `Read Only → Full Access`）；
//! - 正文为注入的 `<system-update>` 文本（折叠 / 展开同工具输出与模型切换卡片）。

use crate::app::state::PermissionSwitchNoticeView;
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};

/// 单行跃迁摘要节点（不随正文折叠）：`<from> → <to>`，箭头单独强调着色。
fn transition_node(slice: &[PermissionSwitchNoticeView]) -> Option<Node> {
    let (Some(first), Some(last)) = (slice.first(), slice.last()) else {
        return None;
    };
    let from = first.from_short_label().trim();
    let to = last.to_short_label().trim();
    if from.is_empty() {
        Some(Node::new(vec![
            Segment::new("→ ", style::chat_system_event()),
            Segment::new(to, style::muted()),
        ]))
    } else {
        Some(Node::new(vec![
            Segment::new(from, style::muted()),
            Segment::new(text::agent::FILE_DIFF_MOVE_SEP, style::chat_system_event()),
            Segment::new(to, style::muted()),
        ]))
    }
}

/// 最后一次注入的权限切换提示词（正文折叠项）。
fn injected_prompt(slice: &[PermissionSwitchNoticeView]) -> &str {
    slice
        .last()
        .map(|notice| notice.injected_prompt.trim())
        .unwrap_or("")
}

/// 卡片（折叠 / 展开同一构造器）。
pub(super) fn build(
    slice: &[PermissionSwitchNoticeView],
    width: u16,
    expanded: bool,
) -> SystemCard {
    let mark = StepMark::Done.segment(StepKind::System, 0, false);
    let mut header = vec![Segment::new(
        format!("{mark}{}", title(slice.len())),
        style::chat_system_event(),
    )];
    if let Some(last) = slice.last() {
        let time_label = crate::platform::local_time_label(last.created_at_ms);
        header.push(Segment::new(format!(" · {time_label}"), style::muted()));
    }
    let meta: Vec<Node> = transition_node(slice).into_iter().collect();
    let prompt = super::tool::muted_markdown_lines(injected_prompt(slice), body_width(width));
    SystemCard::new(width, header, meta, prompt, expanded)
}

/// 标题（连续多条合并也只显示 `Permission switched`）。
pub(super) fn title(_count: usize) -> String {
    text::LX_PERMISSION_SWITCH_NOTICE_TITLE.to_string()
}

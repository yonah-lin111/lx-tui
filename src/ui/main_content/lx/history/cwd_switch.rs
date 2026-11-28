//! 工作目录切换提示（cwd switch notice）的物理行布局与绘制。
//!
//! 系统事件步骤卡片（与 [`super::compact`] / [`super::model_switch`] /
//! [`super::permission_switch`] 共用 [`super::system_event::SystemCard`]）：
//! - 标题行：菱形标记 `◆`（`StepKind::System`）+ `Working directory`（accent）；
//! - 元信息默认可见：目标路径/时间、完整跃迁链（`switched ~/a -> ~/b -> ~/c`）；
//! - 正文为注入的 `<system-update>` 文本（折叠 / 展开同工具输出与权限切换卡片）。

use crate::app::state::CwdSwitchNoticeView;
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};

/// 完整跃迁链（元信息，不随正文折叠）：`switched A -> B -> C`。
fn transition_line(slice: &[CwdSwitchNoticeView]) -> String {
    let Some(first) = slice.first() else {
        return String::new();
    };
    if slice.len() <= 1 {
        return first.transition_line();
    }
    let mut chain = format!("switched {}", first.abbreviated_from());
    for notice in slice {
        chain.push_str(" -> ");
        chain.push_str(&notice.abbreviated_to());
    }
    chain
}

/// 最后一次注入的工作目录切换提示词（正文折叠项）。
fn injected_prompt(slice: &[CwdSwitchNoticeView]) -> &str {
    slice
        .last()
        .map(|notice| notice.injected_prompt.trim())
        .unwrap_or("")
}

/// 卡片（折叠 / 展开同一构造器）。
pub(super) fn build(slice: &[CwdSwitchNoticeView], width: u16, expanded: bool) -> SystemCard {
    let mark = StepMark::Done.segment(StepKind::System, 0, false);
    let header = vec![Segment::new(
        format!("{mark}{}", title(slice.len())),
        style::accent(),
    )];
    let meta = vec![
        Node::text(head_line(slice), style::muted()),
        Node::text(transition_line(slice), style::muted()),
    ];
    let prompt = super::tool::muted_markdown_lines(injected_prompt(slice), body_width(width));
    SystemCard::new(width, header, meta, prompt, expanded)
}

/// 标题（连续多条合并为 `Working directory xN`）。
pub(super) fn title(count: usize) -> String {
    text::cwd_switch_notice_title(count)
}

/// 目标工作目录与时间。
pub(super) fn head_line(slice: &[CwdSwitchNoticeView]) -> String {
    let Some(last) = slice.last() else {
        return String::new();
    };
    text::cwd_switch_notice_head(
        &last.abbreviated_to(),
        &crate::platform::local_time_label(last.created_at_ms),
    )
}

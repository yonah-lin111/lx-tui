//! 工作目录切换提示（cwd switch notice）的物理行布局与绘制。
//!
//! 系统事件步骤卡片（与 [`super::compact`] / [`super::model_switch`] /
//! [`super::permission_switch`] 共用 [`super::system_event::SystemCard`]）：
//! - 标题行：菱形标记 `◆`（`StepKind::System`）+ `Working directory · HH:MM`（标题 `chat_system_event`，时间 `muted`）；
//! - 元信息默认可见：去重合并为单行 `<from> → <to>`（如 `~/projects/lx-tui → ~/projects/opencode-v2`）；
//! - 正文为注入的 `<system-update>` 文本（折叠 / 展开同工具输出与权限切换卡片）。

use crate::app::state::CwdSwitchNoticeView;
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};

/// 单行跃迁摘要节点（元信息，不随正文折叠）：`<from> → <to>`，箭头单独强调着色。
fn transition_node(slice: &[CwdSwitchNoticeView]) -> Option<Node> {
    let (Some(first), Some(last)) = (slice.first(), slice.last()) else {
        return None;
    };
    let from = first.abbreviated_from();
    let to = last.abbreviated_to();
    if from.trim().is_empty() {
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

/// 最后一次注入的工作目录切换提示词（正文折叠项）。
fn injected_prompt(slice: &[CwdSwitchNoticeView]) -> &str {
    slice
        .last()
        .map(|notice| notice.injected_prompt.trim())
        .unwrap_or("")
}

/// 卡片（折叠 / 展开同一构造器）：
/// - `/move` 保持独立 `Session moved` 系统卡；
/// - 手动 `/cd`（`User`）采用统一 `Context update` 卡片（`Directory · User` + 可点击 `Prompt`）。
pub(super) fn build(slice: &[CwdSwitchNoticeView], width: u16, expanded: bool) -> SystemCard {
    if let Some(last) = slice.last()
        && last.source == crate::db::chat::CwdSwitchSource::User
    {
        let from = last.abbreviated_from();
        let to = last.abbreviated_to();
        let raw_prompt = last.injected_prompt.trim();
        let wrapped = if raw_prompt.is_empty() {
            None
        } else if raw_prompt.starts_with("<system-update>") {
            Some(raw_prompt.to_string())
        } else {
            Some(crate::chat::agent::wrap_system_update(raw_prompt))
        };
        let changes = [super::system_event::ChangeLine {
            label: text::CONTEXT_UPDATE_DIR_USER,
            from: (!from.trim().is_empty()).then_some(from.as_str()),
            to: to.as_str(),
        }];
        return super::system_event::context_update_card(
            width,
            &changes,
            wrapped.as_deref(),
            expanded,
        );
    }
    let mark = StepMark::Done.segment(StepKind::System, 0, false);
    let mut header = vec![Segment::new(
        format!("{mark}{}", title_for(slice)),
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

/// 按来源生成系统卡片标题：`/move` 显示 `Session moved`，手动 `/cd` 显示 `Working directory`。
pub(super) fn title_for(slice: &[CwdSwitchNoticeView]) -> String {
    if slice
        .last()
        .is_some_and(|item| item.source == crate::db::chat::CwdSwitchSource::Move)
    {
        text::move_ws::LX_MOVE_NOTICE_TITLE.to_string()
    } else {
        text::LX_CWD_SWITCH_NOTICE_TITLE.to_string()
    }
}

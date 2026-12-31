//! lx 聊天历史的命中与视口入口：置顶行、可折叠卡片内容，以及滚动条/行数与
//! 置顶跳转的几何口径。
//!
//! 从 `lx.rs` 拆出（原文件超出 1000 行上限）；行为与导出保持不变。命中只读状态，
//! **不修改任何东西**，也不做 IO。

use ratatui::layout::Rect;

use crate::app::state::{CardTarget, Lx};
use crate::ui::widgets::scrollbar;

use super::chat_bar;
use super::history;
use super::history::CardCols;
use super::history_rect;
use super::task;
use crate::ui::PaneCache;

pub use crate::app::state::StickyTargetSurface;

/// lx 页聊天命中结果。
///
/// 代码块复制按钮携带正文（自有 `String`），因此不是 `Copy`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LxChatHit {
    /// 点击置顶用户消息行（跳到该 prompt）。
    PromptHeader {
        surface: StickyTargetSurface,
        target_row: usize,
    },
    /// 点击置顶已展开大折叠头（收起该组并精准锚定回折叠后的 `» ...` 行）。
    SummaryHeader {
        surface: StickyTargetSurface,
        message_id: String,
        anchor_call_id: String,
        header_start: usize,
    },
    /// 点击置顶代码块吸附栏的非按钮区域（跳回该代码块 `TopBorder` 起始行）。
    CodeBlockHeader {
        surface: StickyTargetSurface,
        target_row: usize,
    },
    /// 点击落在置顶行非触发区：阻断穿透到下方卡片与选区。
    StickyBlocked,
    /// 点击「回到底部」按钮。
    JumpBottom,
    /// 点击助手正文代码块右上角 `[❐]` 复制按钮（携带该块未折行原始代码文本）。
    CopyCode(String),
}

/// 聊天历史视图（滚动偏移 / body / 置顶行结论）；无历史区时为 None。
///
/// 渲染、滚轮钳制、滚动条与命中**统一**走它，保证"可见行数"只有一个口径。
pub(crate) fn history_view(
    area: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
) -> Option<history::HistoryView> {
    // 后台任务页打开时主历史没有绘制（输出区被 Agents/BTW 详情替换），
    // 不能让主历史的滚动条/滚动几何抢走点击。
    if lx.task.is_some() {
        return None;
    }
    let history_rect = history_rect(area, lx)?;
    Some(history::view(history_rect, lx, cache))
}

/// 高频鼠标交互用的视图：只读已就绪快照，不在事件回调里同步重排。
pub(super) fn history_view_ready(
    area: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
) -> Option<history::HistoryView> {
    if lx.task.is_some() {
        return None;
    }
    let history_rect = history_rect(area, lx)?;
    Some(history::view_ready(history_rect, lx, cache))
}

/// 变化前的阅读锚点：只读上一帧同宽度快照，**不触发重排**。
pub(crate) fn history_anchor_before(
    rect: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
    scroll: usize,
) -> Option<history::HistoryAnchor> {
    let width = history::content_rect(rect).width;
    let source = history::HistorySource::from(lx);
    let snapshot = cache.snapshot_cached(width, source)?;
    history::anchor_at(&snapshot, scroll, width)
}

/// 变化后的锚点行：视图刚重建，快照与当前状态同代。
pub(crate) fn history_anchor_row(
    rect: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
    anchor: &history::HistoryAnchor,
) -> Option<usize> {
    let width = history::content_rect(rect).width;
    let source = history::HistorySource::from(lx);
    let snapshot = cache.snapshot_ready_source(width, source);
    history::anchor_row(&snapshot, source, anchor, width)
}

/// 把指定消息滚到视口居中所需的顶部行与可滚动上限；内容不足一屏时返回 None。
///
/// 消息块高于视口时按起始行对齐（至少能看到开头）；其余情况上下留白尽量相等，
/// 接近列表末尾时自然钳到底部。
pub(crate) fn history_center_target(
    area: Rect,
    lx: &Lx,
    message_id: &str,
    cache: &mut PaneCache,
) -> Option<(usize, usize)> {
    if !chat_geometry_is_live(lx) {
        return None;
    }
    let rect = history_rect(area, lx)?;
    // 只要行数与条目区间：直接读快照，不构造每张卡片的 `CardHit`。
    let snapshot = cache.snapshot(history::content_rect(rect).width, lx);
    let (start, end) = target_row_range(lx, &snapshot, message_id)?;
    let height = usize::from(rect.height.max(1));
    let max_top = snapshot.total_rows.saturating_sub(height);
    if max_top == 0 {
        return None;
    }
    let block = end.saturating_sub(start).min(height);
    let top = start
        .saturating_sub(height.saturating_sub(block) / 2)
        .min(max_top);
    Some((top, max_top))
}

/// 解析居中目标的起止行（支持用户消息、compact 检查点、模型切换与 recap 块）。
fn target_row_range(
    lx: &Lx,
    snapshot: &history::HistorySnapshot,
    target_id: &str,
) -> Option<(usize, usize)> {
    if let Some(index) = lx
        .chat
        .messages
        .iter()
        .position(|message| message.id == target_id)
    {
        if lx.rewind.selected.as_ref().is_some_and(|selected| {
            matches!(
                selected.kind,
                crate::app::state::RewindTargetKind::Recap
                    | crate::app::state::RewindTargetKind::Usage
            ) && selected.user_message_id == target_id
        }) {
            let target_is_usage = lx.rewind.selected.as_ref().is_some_and(|selected| {
                selected.kind == crate::app::state::RewindTargetKind::Usage
            });
            for entry in &snapshot.entries {
                for block in &entry.blocks {
                    let matched = if target_is_usage {
                        matches!(
                            block.source,
                            history::BlockSource::Usage { message_index } if message_index == index
                        )
                    } else {
                        matches!(
                            block.source,
                            history::BlockSource::Recap { message_index } if message_index == index
                        )
                    };
                    if matched {
                        return Some((block.start, block.start.saturating_add(block.rows)));
                    }
                }
            }
        }
        let rows = snapshot.messages.get(index)?;
        return Some((rows.start, rows.end));
    }
    for entry in &snapshot.entries {
        match entry.kind {
            history::SnapEntryKind::Compact(index)
                if lx
                    .compact
                    .checkpoints
                    .get(index)
                    .is_some_and(|item| item.id == target_id) =>
            {
                return Some((entry.start, entry.end));
            }
            history::SnapEntryKind::ModelSwitch { last, .. }
                if lx
                    .model_switch
                    .switches
                    .get(last)
                    .is_some_and(|item| item.id == target_id) =>
            {
                return Some((entry.start, entry.end));
            }
            history::SnapEntryKind::PermissionSwitch { last, .. }
                if lx
                    .permission_switch
                    .switches
                    .get(last)
                    .is_some_and(|item| item.id == target_id) =>
            {
                return Some((entry.start, entry.end));
            }
            history::SnapEntryKind::CwdSwitch { last, .. }
                if lx
                    .cwd_switch
                    .switches
                    .get(last)
                    .is_some_and(|item| item.id == target_id) =>
            {
                return Some((entry.start, entry.end));
            }
            _ => {}
        }
    }
    None
}

/// 聊天历史滚动条几何（贴右缘一列；无消息或内容未溢出时为 None）。
pub fn history_scrollbar(
    area: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
) -> Option<scrollbar::ScrollbarLayout> {
    if !chat_geometry_is_live(lx) {
        return None;
    }
    let view = history_view_ready(area, lx, cache)?;
    history::scrollbar(
        view.body,
        view.total_rows,
        usize::from(view.body.height),
        view.scroll,
    )
}

/// 聊天历史的（渲染行数, 视口行数）；无消息时为 None。滚轮滚动按此钳制。
///
/// 视口行数取 **body**（置顶行让位后），与渲染同口径——否则滚不到最后一行。
pub fn history_rows(area: Rect, lx: &Lx, cache: &mut PaneCache) -> Option<(usize, usize)> {
    if !chat_geometry_is_live(lx) {
        return None;
    }
    let view = history_view_ready(area, lx, cache)?;
    Some((view.total_rows, usize::from(view.body.height)))
}

/// 置顶用户消息行的"跳转目标"：该消息起始行（钳到 body 的滚动上限）；无置顶行返回 None。
#[cfg(test)]
pub fn sticky_prompt_jump(area: Rect, lx: &Lx, cache: &mut PaneCache) -> Option<usize> {
    if !chat_geometry_is_live(lx) {
        return None;
    }
    // 命中/跳转只认屏幕上已画出的几何，避免在事件回调里用新内容重建。
    let view = history_view_ready(area, lx, cache)?;
    let message = view.sticky?;
    let start = view.messages.get(message)?.start;
    // 跳过去后置顶行会让位，按 body 高度钳制（与滚动上限同口径）。
    let max_top = view
        .total_rows
        .saturating_sub(usize::from(view.body.height));
    Some(start.min(max_top))
}

/// 聊天模式命中测试：回到底部按钮 > Agents 详情代码复制 > 置顶行 > 主对话代码复制。
/// 聊天区的几何是否「正在被画出来」——**所有基于历史几何的命中入口都必须先问它**。
///
/// 后台任务面板打开时，输出容器与历史区是**同一块矩形**，但历史根本没画（`build_chat`
/// 只在没有面板时画）。命中若照旧按历史几何作答，输出区就成了一个巨大的点击穿透面：
/// 点置顶行会跳一块看不见的历史、点代码块 `[❐]` 会复制看不见的代码、点 thinking
/// 头部会展开看不见的块。把判定收在这里，避免每个入口各写一遍、反复漏。
///
/// 聊天栏「回到底部」**不属于**历史几何：面板打开时它照样是活的，`chat_hit`
/// 因此先判它、再问这个。
pub(super) fn chat_geometry_is_live(lx: &Lx) -> bool {
    lx.task.is_none() && !lx.chat.loading_session && super::history::has_history(lx)
}

/// 提取当前激活后台详情页（Agents / BTW / External）的输出矩形、归属视图与带视口的 `HistorySource`。
fn task_detail_source(
    area: Rect,
    lx: &Lx,
) -> Option<(Rect, StickyTargetSurface, history::HistorySource<'_>)> {
    let page = lx.task.as_ref()?;
    let rect = task::task_output_rect(area, lx)?;
    match page.tab {
        crate::app::state::TaskTab::Agents => {
            let run = page
                .detail_agent_index(&lx.agents)
                .and_then(|index| lx.agents.runs.get(index))?;
            let source =
                history::HistorySource::from_run(run).with_viewport(history::HistoryViewport {
                    scroll: run.scroll,
                    follow_bottom: run.follow,
                });
            Some((rect, StickyTargetSurface::TaskAgents, source))
        }
        crate::app::state::TaskTab::Btw => {
            let thread = lx.btw.active_thread()?;
            let source = history::HistorySource::from_chat(&thread.chat, &thread.compact)
                .with_surface(history::HistorySurface::Btw)
                .with_viewport(history::HistoryViewport {
                    scroll: thread.scroll,
                    follow_bottom: thread.follow,
                });
            Some((rect, StickyTargetSurface::TaskBtw, source))
        }
        crate::app::state::TaskTab::External => {
            let run = task::external::selected_run(lx)?;
            let source = history::HistorySource::from_external(run).with_viewport(
                history::HistoryViewport {
                    scroll: page.external_scroll,
                    follow_bottom: page.external_follow,
                },
            );
            Some((rect, StickyTargetSurface::TaskExternal, source))
        }
        crate::app::state::TaskTab::Processes => None,
    }
}

/// 统一四视图置顶覆盖层命中：用户消息置顶行 > 展开大折叠置顶行（仅文字列触发收起，行尾空白阻断穿透）。
fn sticky_hit_for_view(
    view: &history::HistoryView,
    source: history::HistorySource<'_>,
    surface: StickyTargetSurface,
    column: u16,
    row: u16,
) -> Option<LxChatHit> {
    if let Some(sticky) = history::sticky_rect(view)
        && sticky.rect.contains((column, row).into())
    {
        let start = view.messages.get(sticky.message).map_or(0, |r| r.start);
        let max_top = view
            .total_rows
            .saturating_sub(usize::from(view.body.height));
        return Some(LxChatHit::PromptHeader {
            surface,
            target_row: start.min(max_top),
        });
    }
    if let Some(summary) = view.sticky_summary.as_ref()
        && summary.rect.contains((column, row).into())
    {
        let content = history::content_rect(summary.rect);
        let text_cols = history::tool_summary::sticky_single_line_cols(
            source,
            summary.message_index,
            summary.first_step,
            summary.count,
            content.width,
        );
        if column >= content.x && column < content.x.saturating_add(text_cols) {
            return Some(LxChatHit::SummaryHeader {
                surface,
                message_id: summary.message_id.clone(),
                anchor_call_id: summary.anchor_call_id.clone(),
                header_start: summary.header_start,
            });
        }
        return Some(LxChatHit::StickyBlocked);
    }
    if let Some(code) = view.sticky_code.as_ref()
        && code.rect.contains((column, row).into())
    {
        let content = history::content_rect(code.rect);
        let gutter = history::STEP_GUTTER;
        let code_x = content.x.saturating_add(gutter);
        let code_w = usize::from(content.width.saturating_sub(gutter));
        if row == code.rect.y.saturating_add(1) && code_w > 0 {
            let layout = crate::ui::markdown_render::code_block::build_header_layout(
                &code.lang, code_w, None,
            );
            let btn_start = code_x.saturating_add(layout.button_cols.0);
            let btn_end = code_x.saturating_add(layout.button_cols.1);
            if column >= btn_start && column < btn_end {
                if let Some(raw) = extract_sticky_code_source(source, code)
                    && !raw.is_empty()
                {
                    return Some(LxChatHit::CopyCode(raw));
                }
                return Some(LxChatHit::StickyBlocked);
            }
        }
        // 跳回代码块起始行后 3 行代码块吸顶会取消，max_top 需按跳转后视口高度计算（仅扣除可能保留的用户消息置顶 1 行）。
        let post_jump_height = view
            .area
            .height
            .saturating_sub(u16::from(view.sticky.is_some()));
        let max_top = view
            .total_rows
            .saturating_sub(usize::from(post_jump_height));
        return Some(LxChatHit::CodeBlockHeader {
            surface,
            target_row: code.top_border_row.min(max_top),
        });
    }
    None
}

/// 按 `StickyCodeRow` 定位原消息对应正文步骤并提取未折行原始代码文本。
fn extract_sticky_code_source(
    source: history::HistorySource<'_>,
    code: &history::StickyCodeRow,
) -> Option<String> {
    let message = source
        .messages
        .get(code.message_index)
        .filter(|message| message.id == code.message_id)
        .or_else(|| {
            source
                .messages
                .iter()
                .find(|message| message.id == code.message_id)
        })?;
    let Some(crate::app::state::AssistantStepView::Part { part, .. }) =
        message.steps.get(code.step_index)
    else {
        return None;
    };
    if part.kind != crate::chat::events::PartKind::Text {
        return None;
    }
    crate::ui::markdown_render::extract_code_block(&part.content, code.block_index)
}

pub fn chat_hit(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<LxChatHit> {
    // 输入框上方聊天栏右端的「回到底部」控件：**必须先于**历史几何判定——后台任务
    // 面板打开时历史没画（`chat_geometry_is_live` 为 false），但这一行上的按钮是活的。
    // BTW 的对话区虽然不能命中主历史，但同样要允许点这个按钮。
    if let Some(rect) = chat_bar::jump_bottom_rect(area, lx)
        && rect.contains((column, row).into())
    {
        return Some(LxChatHit::JumpBottom);
    }
    // 后台详情区（Agents / BTW / External）：先判双层置顶覆盖层，再判代码块复制按钮。
    if let Some((rect, surface, source)) = task_detail_source(area, lx) {
        let view = history::view_source_ready(rect, source, cache);
        if let Some(hit) = sticky_hit_for_view(&view, source, surface, column, row) {
            return Some(hit);
        }
        if !view.body.contains((column, row).into()) {
            return None;
        }
        return user_copy_at_source(view.body, view.scroll, source, column, row, cache)
            .or_else(|| code_copy_at_source(view.body, view.scroll, source, column, row, cache))
            .map(LxChatHit::CopyCode);
    }
    if !chat_geometry_is_live(lx) {
        return None;
    }
    // 命中只认屏幕上已画出的几何：内容已变但尚未重绘时，不能用新行号解释旧坐标。
    let view = history_view_ready(area, lx, cache)?;
    let source = history::HistorySource::from(lx);
    if let Some(hit) =
        sticky_hit_for_view(&view, source, StickyTargetSurface::MainChat, column, row)
    {
        return Some(hit);
    }
    // 所有命中都限定在 body 内：内容行换算出的屏幕行可能落在 body 之下（正文比视口
    // 长时），不设边界就会把聊天栏/输入框上的点击误判成「点了看不见的头部」。
    if !view.body.contains((column, row).into()) {
        return None;
    }
    user_copy_at_source(view.body, view.scroll, source, column, row, cache)
        .or_else(|| code_copy_at_source(view.body, view.scroll, source, column, row, cache))
        .map(LxChatHit::CopyCode)
}

/// 在指定历史数据源与滚动视口下命中用户消息首行右端 `[c]` 复制按钮，
/// 返回解码 `<pasted-...>` 芯片后的纯文本正文（空文本返回 `None`）。
pub(crate) fn user_copy_at_source(
    body: Rect,
    scroll: usize,
    source: history::HistorySource<'_>,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<String> {
    if !body.contains((column, row).into()) {
        return None;
    }
    let width = history::content_rect(body).width;
    let (_, btn_col) = history::rows::user_first_line_layout(width);
    let btn_col = btn_col?;
    let rel_col = column.saturating_sub(body.x);
    if rel_col < btn_col || rel_col >= btn_col.saturating_add(history::rows::USER_COPY_BTN_W) {
        return None;
    }
    let snapshot = cache.snapshot_ready_source(width, source);
    let content_row = scroll.saturating_add(usize::from(row.saturating_sub(body.y)));
    for entry in &snapshot.entries {
        if content_row < entry.start || content_row >= entry.end {
            continue;
        }
        for block in &entry.blocks {
            if content_row != block.start {
                continue;
            }
            let history::BlockPaint::UserText { text_lines, .. } = block.paint.as_ref() else {
                continue;
            };
            if text_lines.is_empty() {
                return None;
            }
            let message = source
                .messages
                .iter()
                .find(|m| entry.id.as_deref() == Some(m.id.as_str()) && m.role == "user")?;
            let decoded = crate::app::paste::expand_pasted_text(&message.user_visible_text());
            return (!decoded.is_empty()).then_some(decoded);
        }
    }
    None
}

/// 右键点击命中用户消息（覆盖主聊天 / Subagent / BTW / External 四视图），返回 `(视图归属, message_id)`。
pub fn user_action_at(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<(StickyTargetSurface, String)> {
    let (body, scroll, surface, source) = if let Some((rect, surface, source)) =
        task_detail_source(area, lx)
    {
        let view = history::view_source_ready(rect, source, cache);
        if sticky_hit_for_view(&view, source, surface, column, row).is_some() {
            return None;
        }
        (view.body, view.scroll, surface, source)
    } else {
        if !chat_geometry_is_live(lx) {
            return None;
        }
        let view = history_view_ready(area, lx, cache)?;
        let source = history::HistorySource::from(lx);
        if sticky_hit_for_view(&view, source, StickyTargetSurface::MainChat, column, row).is_some()
        {
            return None;
        }
        (
            view.body,
            view.scroll,
            StickyTargetSurface::MainChat,
            source,
        )
    };
    if !body.contains((column, row).into()) {
        return None;
    }
    let width = history::content_rect(body).width;
    let rel_col = column.saturating_sub(body.x);
    if rel_col >= width {
        return None;
    }
    let snapshot = cache.snapshot_ready_source(width, source);
    let content_row = scroll.saturating_add(usize::from(row.saturating_sub(body.y)));
    for entry in &snapshot.entries {
        if content_row < entry.start || content_row >= entry.end {
            continue;
        }
        for block in &entry.blocks {
            if let history::BlockPaint::UserText { text_lines, .. } = block.paint.as_ref() {
                let text_end = block.start.saturating_add(text_lines.len());
                if content_row >= block.start && content_row < text_end {
                    let message = source
                        .messages
                        .iter()
                        .find(|m| entry.id.as_deref() == Some(m.id.as_str()) && m.role == "user")?;
                    return Some((surface, message.id.clone()));
                }
            }
        }
    }
    None
}

/// 收集当前历史视口内所有可见用户消息正文区的屏幕矩形（供嵌套 `lx` `OSC 777;lx-rc` 多矩形透传）。
/// 自动剔除顶部置顶行（`view.sticky` / `view.sticky_summary`）覆盖的坐标，避免右键置顶行被误透传。
pub fn visible_user_message_rects(area: Rect, lx: &Lx, cache: &mut PaneCache) -> Vec<Rect> {
    let (view, source) = if let Some((rect, _, source)) = task_detail_source(area, lx) {
        (history::view_source_ready(rect, source, cache), source)
    } else {
        if !chat_geometry_is_live(lx) {
            return Vec::new();
        }
        let Some(view) = history_view_ready(area, lx, cache) else {
            return Vec::new();
        };
        (view, history::HistorySource::from(lx))
    };
    let (body, scroll) = (view.body, view.scroll);
    let content = history::content_rect(body);
    if content.width == 0 || content.height == 0 {
        return Vec::new();
    }
    let mut sticky_bottom_y = content.y;
    if let Some(sticky) = history::sticky_rect(&view) {
        sticky_bottom_y = sticky_bottom_y.max(sticky.rect.bottom());
    }
    if let Some(summary) = view.sticky_summary.as_ref() {
        sticky_bottom_y = sticky_bottom_y.max(summary.rect.bottom());
    }
    let sticky_rows = usize::from(sticky_bottom_y.saturating_sub(content.y));
    let visible_first = scroll.saturating_add(sticky_rows);
    let snapshot = cache.snapshot_ready_source(content.width, source);
    let view_end = scroll.saturating_add(usize::from(content.height));
    let mut rects = Vec::new();
    for entry in &snapshot.entries {
        if entry.end <= visible_first || entry.start >= view_end {
            continue;
        }
        for block in &entry.blocks {
            if let history::BlockPaint::UserText { text_lines, .. } = block.paint.as_ref() {
                if text_lines.is_empty() {
                    continue;
                }
                let first = block.start.max(visible_first);
                let last = block.start.saturating_add(text_lines.len()).min(view_end);
                if last > first {
                    let y = content
                        .y
                        .saturating_add(history::rows_to_u16(first - scroll));
                    let h = history::rows_to_u16(last - first);
                    rects.push(Rect::new(content.x, y, content.width, h));
                }
            }
        }
    }
    rects
}

/// 在指定历史数据源与滚动视口下命中代码块 `[❐]` 复制按钮，返回该代码块的原始代码文本。
pub(crate) fn code_copy_at_source(
    body: Rect,
    scroll: usize,
    source: history::HistorySource<'_>,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<String> {
    if !body.contains((column, row).into()) {
        return None;
    }
    let width = history::content_rect(body).width;
    let snapshot = cache.snapshot_ready_source(width, source);
    let content_row = scroll.saturating_add(usize::from(row.saturating_sub(body.y)));
    let rel_col = column.saturating_sub(body.x);
    if rel_col >= width {
        return None;
    }
    for entry in &snapshot.entries {
        if content_row < entry.start || content_row >= entry.end {
            continue;
        }
        for block in &entry.blocks {
            if content_row < block.start || content_row >= block.start.saturating_add(block.rows) {
                continue;
            }
            let history::BlockSource::Step {
                message_index,
                step_index,
            } = block.source
            else {
                continue;
            };
            let history::BlockPaint::Markdown { prefix, tail, .. } = block.paint.as_ref() else {
                continue;
            };
            let offset = content_row - block.start;
            let line = if offset < prefix.len() {
                &prefix[offset]
            } else {
                tail.get(offset - prefix.len())?
            };
            let Some(crate::ui::markdown_render::CodeLineKind::Header {
                block_index,
                button_cols: (c0, c1),
                ..
            }) = &line.code
            else {
                return None;
            };
            let block_index = *block_index;
            let (c0, c1) = (*c0, *c1);
            let base = history::STEP_GUTTER.saturating_add(line.indent);
            let start_col = base.saturating_add(c0);
            let end_col = base.saturating_add(c1).min(width);
            if rel_col < start_col || rel_col >= end_col {
                return None;
            }
            // ready 快照可能是上一帧/上一会话的几何：message_index 不是稳定身份。
            // 先用条目 ID 校验/定位当前消息，找不到就拒绝命中，绝不复制另一条消息。
            let message = source
                .messages
                .get(message_index)
                .filter(|message| entry.id.as_deref().is_none_or(|id| message.id == id))
                .or_else(|| {
                    entry
                        .id
                        .as_deref()
                        .and_then(|id| source.messages.iter().find(|message| message.id == id))
                })?;
            let Some(crate::app::state::AssistantStepView::Part { part, .. }) =
                message.steps.get(step_index)
            else {
                return None;
            };
            return crate::ui::markdown_render::extract_code_block(&part.content, block_index);
        }
    }
    None
}

/// 在任意历史数据源上做块命中（主聊天与子 agent 详情共用）。
///
/// `body` 是内容区矩形（已扣滚动条列），`scroll` 是内容行顶部偏移。调用方必须
/// 用与绘制同一份 `HistorySource` 与滚动口径，否则命中会与画面错位。
pub(crate) fn card_at_source(
    body: Rect,
    scroll: usize,
    source: history::HistorySource<'_>,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<history::CardHit> {
    if !body.contains((column, row).into()) {
        return None;
    }
    let width = history::content_rect(body).width;
    let snapshot = cache.snapshot_ready_source(width, source);
    let content_row = scroll.saturating_add(usize::from(row.saturating_sub(body.y)));
    let rel_col = column.saturating_sub(body.x);
    // 优先命中 `ToolMore` 等具体行动作，避免被外层折叠区的 `all(None)` 兜底误吞。
    let region = snapshot
        .cards
        .iter()
        .filter(|region| {
            if content_row < region.card_start
                || content_row >= region.card_start.saturating_add(region.card_rows)
            {
                return false;
            }
            let offset = content_row.saturating_sub(region.card_start);
            match &region.card_cols {
                CardCols::Full => true,
                CardCols::Chip { first, last } => {
                    rel_col < width
                        && chip_cols(*first, *last, offset, region.card_rows).is_some_and(
                            |(first_col, last_col)| {
                                rel_col >= first_col && rel_col < last_col.min(width)
                            },
                        )
                }
                CardCols::Text(cols) => {
                    // 整块没有文字时退化回整块：否则展开后的纯空白输出块没有
                    // 任何鼠标路径可以收回去。
                    cols.iter().all(Option::is_none)
                        || cols.get(offset).and_then(Option::as_ref).is_some_and(
                            |(first_col, last_col)| {
                                rel_col >= *first_col && rel_col < (*last_col).min(width)
                            },
                        )
                }
            }
        })
        .min_by_key(|region| !matches!(region.kind, history::CardKind::ToolMore { .. }))?;
    // 与 `layout(body, ...)` 同一套矩形口径：内容行 0 落在 body 顶。
    //
    // 裁剪必须在 **usize** 空间完成：`card_start` 是内容行绝对下标，直接交给
    // `rows_to_u16` 会在 65535 行处饱和，长历史（10 万行）里所有卡片都"落在视口外"，
    // 点击被静默丢弃。先裁出可见区间，再把**已裁剪的相对偏移**转 u16。
    let clip = |start: usize, rows: usize, cols: Option<(u16, u16)>| -> Option<Rect> {
        let first = start.max(scroll);
        let last = start
            .saturating_add(rows)
            .min(scroll.saturating_add(usize::from(body.height)));
        (last > first).then(|| {
            let (rx, rw) = if rows <= 1
                && let Some((c0, c1)) = cols
            {
                let x0 = c0.min(width);
                let x1 = c1.min(width);
                (body.x.saturating_add(x0), x1.saturating_sub(x0))
            } else {
                (body.x, width)
            };
            Rect::new(
                rx,
                body.y.saturating_add(history::rows_to_u16(first - scroll)),
                rw,
                history::rows_to_u16(last - first),
            )
        })
    };
    let card = match &region.card_cols {
        // 逐行文字：命中矩形就是被点那一行的文字区间（高度 1）。
        // 整块没有文字时退回整块矩形（与上面的退化命中一致）。
        CardCols::Text(cols) if !region.card_cols.text_is_blank() => {
            let offset = content_row.saturating_sub(region.card_start);
            let (first_col, last_col) = cols.get(offset).and_then(Option::as_ref).copied()?;
            let x0 = first_col.min(width);
            let x1 = last_col.min(width);
            (x1 > x0).then(|| {
                Rect::new(
                    body.x.saturating_add(x0),
                    body.y
                        .saturating_add(history::rows_to_u16(content_row.saturating_sub(scroll))),
                    x1 - x0,
                    1,
                )
            })?
        }
        CardCols::Text(_) => clip(region.card_start, region.card_rows, None)?,
        CardCols::Chip { first, last } => {
            clip(region.card_start, region.card_rows, Some((*first, *last)))?
        }
        CardCols::Full => clip(region.card_start, region.card_rows, None)?,
    };
    let mut kind = region.kind.clone();
    // Thinking 是唯一按 message_index 携带目标的卡片；ready 快照的旧下标可能
    // 已指向另一条消息。用条目 ID 解析当前下标，解析失败就当作未命中。
    if let history::CardKind::Thinking { message_index, .. } = &mut kind {
        let entry = snapshot
            .entries
            .iter()
            .find(|entry| content_row >= entry.start && content_row < entry.end)?;
        let resolved = match entry.id.as_deref() {
            Some(id) => source
                .messages
                .iter()
                .position(|message| message.id == id)?,
            None => *message_index,
        };
        *message_index = resolved;
    }
    let hit = history::CardHit {
        kind,
        card,
        clickable: region.clickable,
    };
    card.contains((column, row).into()).then_some(hit)
}

/// 折叠芯片的列区间：单行直接取区间；多行按首行/中间行/末行分别处理。
fn chip_cols(first: u16, last: u16, offset: usize, rows: usize) -> Option<(u16, u16)> {
    if rows <= 1 {
        return Some((first, last));
    }
    if offset == 0 {
        Some((first, u16::MAX))
    } else if offset + 1 == rows {
        Some((history::USER_INDENT, last))
    } else {
        Some((history::USER_INDENT, u16::MAX))
    }
}

/// 鼠标下的可交互块（工具卡片 / 思考块）的整块屏幕矩形。
///
/// 点击展开与思考块的悬停高亮都从这一个入口取几何：命中区与渲染共用同一份
/// 几何快照（[`PaneCache`]），滚动一变两边一起变。
pub fn card_at(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<history::CardHit> {
    if !chat_geometry_is_live(lx) {
        return None;
    }
    let view = history_view_ready(area, lx, cache)?;
    card_at_source(
        view.body,
        view.scroll,
        history::HistorySource::from(lx),
        column,
        row,
        cache,
    )
}

/// External 详情区指针下的可折叠块（工具 / 思考 / 用户消息）。
pub(crate) fn task_external_card_target_at(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<CardTarget> {
    let (rect, surface, source) = task_detail_source(area, lx)?;
    if surface != StickyTargetSurface::TaskExternal {
        return None;
    }
    let view = history::view_source_ready(rect, source, cache);
    card_target_at_source(view.body, view.scroll, source, column, row, cache)
}

/// Agents 详情区指针下的可折叠块（工具 / 思考 / compact / 汇报）。
///
/// 与绘制共用 `HistorySource` 与 `run.scroll` 口径；只在 Agents 页且高亮项存在时生效。
pub(crate) fn task_agents_card_target_at(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<CardTarget> {
    let (rect, surface, source) = task_detail_source(area, lx)?;
    if surface != StickyTargetSurface::TaskAgents {
        return None;
    }
    let view = history::view_source_ready(rect, source, cache);
    card_target_at_source(view.body, view.scroll, source, column, row, cache)
}

/// BTW 对话区指针下的可折叠目标（thinking / 工具卡片 / 用户消息折叠）。
pub(crate) fn task_btw_card_target_at(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<CardTarget> {
    let (rect, surface, source) = task_detail_source(area, lx)?;
    if surface != StickyTargetSurface::TaskBtw {
        return None;
    }
    let view = history::view_source_ready(rect, source, cache);
    card_target_at_source(view.body, view.scroll, source, column, row, cache)
}

/// Agents 详情区的滚动条几何（与主历史同款：贴右缘、拖拽/轨道点击共用）。
pub(crate) fn task_agents_scrollbar(
    area: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
) -> Option<scrollbar::ScrollbarLayout> {
    let (rect, surface, source) = task_detail_source(area, lx)?;
    if surface != StickyTargetSurface::TaskAgents {
        return None;
    }
    let view = history::view_source_ready(rect, source, cache);
    history::scrollbar(
        view.body,
        view.total_rows,
        usize::from(view.body.height),
        view.scroll,
    )
}

/// BTW 对话区的滚动条几何（与 Agents 详情同款：贴右缘、拖拽/轨道点击共用）。
pub(crate) fn task_btw_scrollbar(
    area: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
) -> Option<scrollbar::ScrollbarLayout> {
    let (rect, surface, source) = task_detail_source(area, lx)?;
    if surface != StickyTargetSurface::TaskBtw {
        return None;
    }
    let view = history::view_source_ready(rect, source, cache);
    history::scrollbar(
        view.body,
        view.total_rows,
        usize::from(view.body.height),
        view.scroll,
    )
}

/// 任意数据源上的可折叠目标（子 agent 详情复用）。
pub(crate) fn card_target_at_source(
    body: Rect,
    scroll: usize,
    source: history::HistorySource<'_>,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<CardTarget> {
    let hit = card_at_source(body, scroll, source, column, row, cache)?;
    hit.clickable.then(|| target_of(&hit.kind, (column, row)))
}

/// 指针下的**可折叠内容**：按下时记录目标，松开未拖动即切换折叠。
///
/// 命令卡片的参数区与输出区各自是一块点击面（点一块不连带另一块）；文件工具与
/// 思考块仍是整块点击（折叠态没有正文行，只认正文区就永远点不开）。
/// 展开前后内容不变的区域不登记点击面：点了没反应比不登记更糟。
pub fn card_target_at(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<CardTarget> {
    let hit = card_at(area, lx, column, row, cache)?;
    hit.clickable.then(|| target_of(&hit.kind, (column, row)))
}

/// 指针下的**悬停高亮**目标；只有思考块有悬停态。
///
/// 工具卡片与本地命令卡片的折叠内容不再随鼠标提亮，因此这里只认
/// [`history::CardKind::Thinking`]；点击展开仍走 [`card_target_at`]，与 hover 无关。
pub fn fold_target_at(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
    cache: &mut PaneCache,
) -> Option<CardTarget> {
    let hit = card_at(area, lx, column, row, cache)?;
    matches!(hit.kind, history::CardKind::Thinking { .. })
        .then(|| target_of(&hit.kind, (column, row)))
}

/// 命中块 → 可折叠目标。
fn target_of(kind: &history::CardKind, anchor: (u16, u16)) -> CardTarget {
    match kind {
        history::CardKind::Tool {
            message_id,
            call_id,
            section,
            ..
        } => CardTarget::Tool {
            message_id: message_id.clone(),
            call_id: call_id.clone(),
            section: *section,
        },
        history::CardKind::ToolMore {
            message_id,
            call_id,
            section,
            expected_shown,
        } => CardTarget::ToolMore {
            message_id: message_id.clone(),
            call_id: call_id.clone(),
            section: *section,
            expected_shown: *expected_shown,
        },
        history::CardKind::Thinking {
            message_index,
            step_index,
            ..
        } => CardTarget::Thinking {
            message_index: *message_index,
            step_index: *step_index,
        },
        history::CardKind::Shell {
            message_id,
            section,
            ..
        } => CardTarget::Shell {
            message_id: message_id.clone(),
            section: *section,
        },
        history::CardKind::Compact { checkpoint_id, .. } => CardTarget::Compact {
            checkpoint_id: checkpoint_id.clone(),
        },
        history::CardKind::ModelSwitch { switch_id, .. } => CardTarget::ModelSwitch {
            switch_id: switch_id.clone(),
        },
        history::CardKind::PermissionSwitch { switch_id, .. } => CardTarget::PermissionSwitch {
            switch_id: switch_id.clone(),
        },
        history::CardKind::CwdSwitch { switch_id, .. } => CardTarget::CwdSwitch {
            switch_id: switch_id.clone(),
        },
        history::CardKind::HookEvent { event_id, .. } => CardTarget::HookEvent {
            event_id: event_id.clone(),
        },
        history::CardKind::ToolHooks { call_id, .. } => CardTarget::ToolHooks {
            call_id: call_id.clone(),
        },
        history::CardKind::Attachment { path } => CardTarget::Attachment { path: path.clone() },
        history::CardKind::DownloadOriginalImage { attachment_id } => {
            CardTarget::DownloadOriginalImage {
                attachment_id: attachment_id.clone(),
            }
        }
        history::CardKind::Recap { message_id } => CardTarget::Recap {
            message_id: message_id.clone(),
        },
        history::CardKind::Usage { message_id } => CardTarget::Usage {
            message_id: message_id.clone(),
        },
        history::CardKind::ContextInjection { message_id } => CardTarget::ContextInjection {
            message_id: message_id.clone(),
        },
        history::CardKind::BuildApproved { message_id } => CardTarget::BuildApproved {
            message_id: message_id.clone(),
        },
        history::CardKind::Report {
            message_id,
            agent_id,
            more,
            ..
        } => CardTarget::Report {
            message_id: message_id.clone(),
            agent_id: agent_id.clone(),
            more: *more,
        },
        history::CardKind::AgentLink { agent_id } => CardTarget::OpenAgent {
            agent_id: agent_id.clone(),
        },
        history::CardKind::ExternalAgentLink { agent_id } => CardTarget::OpenExternalAgent {
            agent_id: agent_id.clone(),
        },
        history::CardKind::UserMessage { message_id, .. } => CardTarget::UserMessage {
            message_id: message_id.clone(),
        },
        history::CardKind::UserPaste {
            message_id,
            paste_id,
            occurrence,
            ..
        } => CardTarget::UserPaste {
            message_id: message_id.clone(),
            paste_id: *paste_id,
            occurrence: *occurrence,
        },
        history::CardKind::UserAction { message_id } => CardTarget::UserAction {
            message_id: message_id.clone(),
            anchor,
        },
        history::CardKind::ToolSummary {
            message_id,
            anchor_call_id,
            ..
        } => CardTarget::ToolSummary {
            message_id: message_id.clone(),
            anchor_call_id: anchor_call_id.clone(),
        },
    }
}

#[cfg(test)]
mod tests;

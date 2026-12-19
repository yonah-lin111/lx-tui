//! 底部多行输入框：上下 `─` 分割线 + 首行 `> ` 前缀 + markdown 高亮与折叠粘贴芯片。
//!
//! 高亮只做**编辑器色板**（`style::markdown_*`，与阅读渲染的 Crisp Slate 色板
//! 完全独立，见 `docs/standards/tui-design-requirements.md`）：token 来自
//! `ui::markdown::scan`，样式统一经 `ui::right_panel::prompt::token_style` 取用，保证输入框与
//! 全局 prompt 容器两处读法一致。
//!
//! 纯渲染：只读 `Lx`，只写 lx 页网格；返回光标绝对坐标供上层换算。

use ratatui::style::Modifier;
use unicode_width::UnicodeWidthChar;

use crate::app::markdown::TrackedSpans;
use crate::app::paste::{Projection, SegmentKind, mask_pasted_text};
use crate::app::state::lx::LxRow;
use crate::app::state::{Lx, LxEntry, OpenClawSendMode};
use crate::ui::markdown::{Token, TokenKind};
use crate::ui::{style, text};

use super::grid::{CONTINUATION, Grid};
use super::{INPUT_PREFIX, INPUT_SCROLLBAR, RULE};

/// 在主 agent 输入框顶边框（`rect.y`）右上角边框内部绘制当前沙箱权限名称
/// （纯前景色区分、无背景色、无外侧空格，最右侧保留 1 列 `─`；启用会话内存全放行时追加 `· Auto-approve`，窄宽自动降级）。
#[cfg(test)]
pub(super) fn draw_permission_label(
    grid: &mut Grid,
    rect: ratatui::layout::Rect,
    mode: crate::config::sandbox::SandboxMode,
    allow_all: bool,
) {
    draw_top_rule_labels(grid, rect, None, mode, allow_all, None, false);
}

/// 在主 agent 输入框顶边框（`rect.y`）绘制右侧工作模式 + 沙箱权限标签与左侧当前工作目录标签
/// （最左/最右各保留 1 列 `─`，左右标签之间至少间隔 2 列 `─`；
/// 窄宽降级顺序：先缩/藏左侧 cwd → 去 `Auto-approve` → 仅保留完整模式 `plan`/`build` → 仍放不下则不画残词）。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_top_rule_labels(
    grid: &mut Grid,
    rect: ratatui::layout::Rect,
    work_mode: Option<crate::chat::work_mode::WorkMode>,
    mode: crate::config::sandbox::SandboxMode,
    allow_all: bool,
    cwd: Option<&std::path::Path>,
    is_switched: bool,
) {
    if rect.width == 0 || rect.height < 3 {
        return;
    }
    let sandbox_style = style::sandbox_mode_on_border(mode);
    let sep_style = style::muted();
    let mut candidates: Vec<Vec<(String, ratatui::style::Style)>> = Vec::new();
    if let Some(wm) = work_mode {
        let mode_style = style::work_mode_on_border(wm);
        let wm_label = wm.badge_label().to_string();
        if allow_all {
            candidates.push(vec![
                (wm_label.clone(), mode_style),
                (" · ".to_string(), sep_style),
                (
                    format!(
                        "{} · {}",
                        mode.short_label(),
                        text::LX_APPROVAL_ALLOW_ALL_BADGE
                    ),
                    sandbox_style,
                ),
            ]);
        }
        candidates.push(vec![
            (wm_label.clone(), mode_style),
            (" · ".to_string(), sep_style),
            (mode.short_label().to_string(), sandbox_style),
        ]);
        candidates.push(vec![(wm_label, mode_style)]);
    } else {
        if allow_all {
            candidates.push(vec![(
                format!(
                    "{} · {}",
                    mode.short_label(),
                    text::LX_APPROVAL_ALLOW_ALL_BADGE
                ),
                sandbox_style,
            )]);
        }
        candidates.push(vec![(mode.short_label().to_string(), sandbox_style)]);
    }
    let mut right_label_x = rect.right();
    for segs in candidates {
        let total_w: u16 = segs
            .iter()
            .map(|(s, _)| u16::try_from(display_width(s)).unwrap_or(u16::MAX))
            .fold(0u16, u16::saturating_add);
        // 至少保留左侧 `INPUT_PREFIX` 列横线与最右 1 列 `─`。
        if rect.width > total_w.saturating_add(INPUT_PREFIX) {
            let mut x = rect.right().saturating_sub(total_w).saturating_sub(1);
            right_label_x = x;
            for (s, st) in segs {
                let w = u16::try_from(display_width(&s)).unwrap_or(u16::MAX);
                grid.put(x, rect.y, &s, st);
                x = x.saturating_add(w);
            }
            break;
        }
    }
    let Some(cwd_path) = cwd else {
        return;
    };
    let start_x = rect.x.saturating_add(1);
    let trailing_reserve = if right_label_x < rect.right() { 2 } else { 1 };
    let max_w = usize::from(
        right_label_x
            .saturating_sub(start_x)
            .saturating_sub(trailing_reserve),
    );
    if max_w < 4 {
        return;
    }
    let abbreviated = crate::chat::tools::cwd::abbreviate_home(cwd_path);
    let display = text::ellipsize_middle(&abbreviated, max_w);
    let cwd_style = if is_switched {
        style::lx_cwd_switched()
    } else {
        style::muted()
    };
    grid.put_clipped(
        start_x,
        rect.y,
        &display,
        cwd_style,
        u16::try_from(max_w).unwrap_or(u16::MAX),
    );
}

/// 在 AI Web 输入框顶边框（`rect.y`）右上角绘制提示词注入状态标签
/// （无外侧空格、无背景色、最右侧保留 1 列 `─`；窄宽自动降级或隐藏）。
pub(super) fn draw_ai_web_prompt_label(
    grid: &mut Grid,
    rect: ratatui::layout::Rect,
    indicator: crate::app::state::AiWebPromptIndicator,
) {
    if rect.width == 0 || rect.height < 3 {
        return;
    }
    let candidates: &[&str] = match indicator {
        crate::app::state::AiWebPromptIndicator::Active => &[
            text::LX_AI_WEB_PROMPT_BADGE_ON,
            text::LX_AI_WEB_PROMPT_BADGE_ON_SHORT,
        ],
        crate::app::state::AiWebPromptIndicator::Off => &[
            text::LX_AI_WEB_PROMPT_BADGE_OFF,
            text::LX_AI_WEB_PROMPT_BADGE_OFF_SHORT,
        ],
        crate::app::state::AiWebPromptIndicator::Unconfigured => &[
            text::LX_AI_WEB_PROMPT_BADGE_NONE,
            text::LX_AI_WEB_PROMPT_BADGE_NONE_SHORT,
        ],
    };
    let label_style = style::ai_web_prompt_on_border(indicator);
    for label in candidates {
        let label_w = u16::try_from(display_width(label)).unwrap_or(u16::MAX);
        // 至少保留左侧 `INPUT_PREFIX` 列横线与最右 1 列 `─`。
        if rect.width > label_w.saturating_add(INPUT_PREFIX) {
            let x = rect.right().saturating_sub(label_w).saturating_sub(1);
            grid.put(x, rect.y, label, label_style);
            break;
        }
    }
}

/// 绘制输入框并返回光标绝对坐标（`(row, column)`）；未聚焦或空间不足（宽 0 / 高 < 3）时为 None。
#[cfg(test)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: ratatui::layout::Rect,
    lx: &Lx,
    focused: bool,
    scroll: usize,
    visible: usize,
) -> Option<(u16, u16)> {
    draw_with_paste_items(grid, rect, lx, focused, scroll, visible, &[])
}

/// 携带自定义粘贴项色板绘制输入框。
pub(super) fn draw_with_paste_items(
    grid: &mut Grid,
    rect: ratatui::layout::Rect,
    lx: &Lx,
    focused: bool,
    scroll: usize,
    visible: usize,
    custom_paste_items: &[crate::config::paste::CustomPasteItem],
) -> Option<(u16, u16)> {
    if rect.width == 0 || rect.height < 3 {
        return None;
    }
    let text_top = rect.y + 1;
    let bottom_rule = rect.bottom() - 1;
    let rule_style = style::lx_input_rule();
    for x in rect.x..rect.right() {
        grid.set(x, rect.y, RULE, rule_style);
        grid.set(x, bottom_rule, RULE, rule_style);
    }

    let content_x = rect.x.saturating_add(INPUT_PREFIX);
    let content_w = rect
        .width
        .saturating_sub(INPUT_PREFIX)
        .saturating_sub(INPUT_SCROLLBAR);
    let rows = lx.visual_rows();
    let proj = lx.projection();
    let shell = lx.shell_mode();
    let masked = mask_pasted_text(&lx.input);
    // Shell 正文按原始脚本绘制：不做 Markdown 词法高亮。
    let tokens = if shell {
        Vec::new()
    } else {
        crate::ui::markdown::scan(&masked)
    };
    let empty_spans = TrackedSpans::default();
    let tracked_spans = if shell {
        &empty_spans
    } else {
        lx.tracked_spans()
    };
    let mut raw_line_starts = Vec::new();
    let mut offset = 0;
    for line in lx.input.split('\n') {
        raw_line_starts.push(offset);
        offset += line.len() + 1;
    }
    // 规则行右端的模式/排队提示：紧凑格式无外侧空格、最右保留 1 格 `─`（与顶边权限标签统一）；
    // Automation 始终展示 `Send: Steer` / `Send: Queue (N)` / `Send: Interrupt`（窄宽降级为纯模式名，不显示快捷键）；
    // 窄宽度先丢弃队列后缀保留 `Shell mode`，再窄才整体隐藏，绝不改变输入框高度。
    if lx.entry == LxEntry::Automation {
        if let Some((prefix, mode_label, label_rect)) = openclaw_send_mode_layout(rect, lx) {
            let mode_style = style::openclaw_send_mode(lx.openclaw.send_mode);
            let mut cursor_x = label_rect.x;
            if let Some(prefix_text) = prefix {
                let prefix_w = u16::try_from(display_width(prefix_text)).unwrap_or(u16::MAX);
                let avail = label_rect.right().saturating_sub(cursor_x);
                if avail > 0 {
                    grid.put_clipped(
                        cursor_x,
                        label_rect.y,
                        prefix_text,
                        style::muted_on_border(),
                        avail,
                    );
                }
                cursor_x = cursor_x.saturating_add(prefix_w);
            }
            let avail = label_rect.right().saturating_sub(cursor_x);
            if avail > 0 {
                grid.put_clipped(cursor_x, label_rect.y, &mode_label, mode_style, avail);
            }
        }
    } else {
        let queued = lx.chat.queue.len();
        let candidates: Vec<String> = match (shell, queued) {
            (true, 0) => vec![text::LX_INPUT_SHELL_MODE.to_string()],
            (true, n) => vec![
                format!("{} · {n} queued", text::LX_INPUT_SHELL_MODE),
                text::LX_INPUT_SHELL_MODE.to_string(),
            ],
            (false, 0) => Vec::new(),
            (false, n) => vec![format!("{n} queued")],
        };
        for label in candidates {
            let width = u16::try_from(display_width(&label)).unwrap_or(u16::MAX);
            if rect.width > width.saturating_add(INPUT_PREFIX) {
                let x = rect.right().saturating_sub(width).saturating_sub(1);
                let label_style = if shell {
                    style::shell_prompt()
                } else {
                    style::muted()
                };
                grid.put_clipped(x, bottom_rule, &label, label_style, width);
                break;
            }
        }
    }
    let (cursor_row, _) = lx.cursor_visual();
    let selection = lx.text_selection_range();
    let preview_sel = lx.preview_selection();

    let max_rows = usize::from(rect.height.saturating_sub(2));
    let mut cursor = None;
    for i in 0..visible.min(max_rows) {
        let Some(row_index) = scroll.checked_add(i) else {
            break;
        };
        let Some(row) = rows.get(row_index) else {
            break;
        };
        let y = text_top + i as u16;
        if row_index == 0 {
            if shell {
                grid.put_clipped(
                    rect.x,
                    y,
                    text::LX_INPUT_SHELL_PROMPT,
                    style::shell_prompt(),
                    rect.width,
                );
            } else {
                grid.put_clipped(
                    rect.x,
                    y,
                    text::LX_INPUT_PROMPT,
                    style::accent(),
                    rect.width,
                );
            }
        }
        paint_line(
            grid,
            content_x,
            y,
            &proj,
            row,
            &tokens,
            tracked_spans,
            &raw_line_starts,
            content_w,
            selection,
            preview_sel,
            custom_paste_items,
        );
        if row_index == cursor_row && focused && content_w > 0 {
            let disp_cursor = proj.raw_to_display(lx.cursor).clamp(row.start, row.end);
            let col = content_x.saturating_add(row.hang).saturating_add(
                u16::try_from(display_width(&proj.text()[row.start..disp_cursor]))
                    .unwrap_or(u16::MAX),
            );
            cursor = Some((y, col));
        }
    }

    if content_w > 0 && lx.input.is_empty() {
        let placeholder = text::truncate_to_width(
            if shell {
                text::LX_INPUT_SHELL_PLACEHOLDER
            } else {
                text::LX_INPUT_PLACEHOLDER
            },
            usize::from(content_w),
        );
        grid.put_clipped(content_x, text_top, &placeholder, style::muted(), content_w);
    } else if content_w > 0
        && !shell
        && scroll == 0
        && rows.len() == 1
        && let Some(hint) = lx.active_argument_hint()
    {
        let cmd_width = display_width(lx.input.trim());
        let min_offset = cmd_width.saturating_add(2);
        let offset = display_width(proj.text()).max(min_offset);
        let offset_u16 = u16::try_from(offset).unwrap_or(u16::MAX);
        if offset_u16 < content_w {
            let avail = usize::from(content_w - offset_u16);
            let placeholder = text::truncate_to_width(hint, avail);
            grid.put_clipped(
                content_x.saturating_add(offset_u16),
                text_top,
                &placeholder,
                style::muted(),
                content_w - offset_u16,
            );
        }
    }
    cursor
}

/// 按投影段与 token 高亮绘制一行 `[row.start, row.end)` 字节区间；
/// 落在选中字节范围内的字符额外反显；超宽截断。
#[expect(clippy::too_many_arguments)]
fn paint_line(
    grid: &mut Grid,
    x: u16,
    y: u16,
    proj: &Projection<'_>,
    row: &LxRow,
    tokens: &[Vec<Token>],
    tracked_spans: &TrackedSpans,
    raw_line_starts: &[usize],
    max_w: u16,
    selection: Option<(usize, usize)>,
    preview_selection: Option<(usize, usize)>,
    custom_paste_items: &[crate::config::paste::CustomPasteItem],
) {
    let right_limit = x.saturating_add(max_w);
    let mut cx = x.saturating_add(row.hang);
    let disp_text = proj.text();
    for (offset, ch) in disp_text[row.start..row.end].char_indices() {
        let width = ch.width().unwrap_or(0);
        if width == 0 {
            continue;
        }
        let disp_pos = row.start + offset;
        let seg = proj.segment_at(disp_pos);
        let mut cell_style = match seg.map(|s| &s.kind) {
            Some(SegmentKind::Chip {
                kind,
                expanded: false,
                ..
            }) => style::pasted_chip_with(kind, custom_paste_items),
            Some(SegmentKind::Chip {
                kind,
                expanded: true,
                ..
            }) => style::pasted_bg_with(kind, custom_paste_items),
            _ => {
                let raw_pos = proj.display_to_raw(disp_pos);
                let raw_line = raw_line_starts
                    .partition_point(|&start| start <= raw_pos)
                    .saturating_sub(1);
                let line_start = raw_line_starts.get(raw_line).copied().unwrap_or(0);
                let rel_raw = raw_pos.saturating_sub(line_start);
                let lex_token = tokens.get(raw_line).and_then(|line_tokens| {
                    line_tokens
                        .iter()
                        .find(|token| token.range.contains(&rel_raw))
                });
                if let Some(token) = lex_token
                    && (matches!(token.kind, TokenKind::CodeBlock | TokenKind::InlineCode)
                        || (token.kind == TokenKind::Marker && matches!(ch, '`' | '~')))
                {
                    crate::ui::right_panel::prompt::token_style(token.kind)
                } else if let Some(span) = tracked_spans.span_at(raw_pos) {
                    crate::ui::right_panel::prompt::token_style(
                        crate::ui::markdown::tracked_span_token_kind(span.kind),
                    )
                } else {
                    lex_token.map_or_else(style::text, |token| {
                        crate::ui::right_panel::prompt::token_style(token.kind)
                    })
                }
            }
        };
        if preview_selection.is_some_and(|(s, e)| disp_pos >= s && disp_pos < e) {
            cell_style = cell_style.add_modifier(Modifier::REVERSED);
        } else if let Some((sel_start, sel_end)) = selection {
            let selected = match seg {
                Some(seg)
                    if matches!(
                        seg.kind,
                        SegmentKind::Chip {
                            expanded: false,
                            ..
                        }
                    ) =>
                {
                    seg.raw.start < sel_end && seg.raw.end > sel_start
                }
                _ => {
                    let raw_pos = proj.display_to_raw(disp_pos);
                    raw_pos >= sel_start && raw_pos < sel_end
                }
            };
            if selected {
                cell_style = cell_style.add_modifier(Modifier::REVERSED);
            }
        }
        if cx.saturating_add(width as u16) > right_limit {
            break;
        }
        grid.set(cx, y, ch, cell_style);
        for dx in 1..width as u16 {
            grid.set(cx.saturating_add(dx), y, CONTINUATION, cell_style);
        }
        cx = cx.saturating_add(width as u16);
    }
}

/// 按显示宽度计算 Automation 底边框发送策略徽标文本与矩形（空闲与运行中始终显示，无快捷键提示）。
fn openclaw_send_mode_layout(
    rect: ratatui::layout::Rect,
    lx: &Lx,
) -> Option<(Option<&'static str>, String, ratatui::layout::Rect)> {
    if rect.width == 0 || rect.height < 3 || lx.entry != LxEntry::Automation {
        return None;
    }
    let bottom_rule = rect.bottom() - 1;
    let mode = lx.openclaw.send_mode;
    let q_len = lx.openclaw.queued.len();
    let mode_label = if mode == OpenClawSendMode::Queue && q_len > 0 {
        format!("{} ({q_len})", mode.label())
    } else {
        mode.label().to_string()
    };
    let full = format!("{}{mode_label}", text::OPENCLAW_SEND_MODE_PREFIX);
    let full_w = u16::try_from(display_width(&full)).unwrap_or(u16::MAX);
    if rect.width > full_w.saturating_add(INPUT_PREFIX) {
        let x = rect.right().saturating_sub(full_w).saturating_sub(1);
        return Some((
            Some(text::OPENCLAW_SEND_MODE_PREFIX),
            mode_label,
            ratatui::layout::Rect::new(x, bottom_rule, full_w, 1),
        ));
    }
    let short_w = u16::try_from(display_width(&mode_label)).unwrap_or(u16::MAX);
    if rect.width > short_w.saturating_add(INPUT_PREFIX) {
        let x = rect.right().saturating_sub(short_w).saturating_sub(1);
        return Some((
            None,
            mode_label,
            ratatui::layout::Rect::new(x, bottom_rule, short_w, 1),
        ));
    }
    None
}

/// 返回 Automation 底边框发送策略标签的命中矩形。
pub(super) fn openclaw_send_mode_rect(
    rect: ratatui::layout::Rect,
    lx: &Lx,
) -> Option<ratatui::layout::Rect> {
    openclaw_send_mode_layout(rect, lx).map(|(_, _, r)| r)
}

/// 文本显示宽度（宽字符按两列计）。
fn display_width(content: &str) -> usize {
    content.chars().map(|ch| ch.width().unwrap_or(0)).sum()
}

#[cfg(test)]
mod tests;

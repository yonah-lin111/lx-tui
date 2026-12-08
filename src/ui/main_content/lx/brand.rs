//! lx 欢迎页品牌区：像素字标、Tip 提示与标签页式入口。
//!
//! 只读状态、只写 lx 页网格或 Buffer；图标像素画与信任页品牌区共用。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use crate::app::state::LxEntry;
use crate::app::state::lx::{StartupCount, StartupCounts};
use crate::openclaw::{OpenClawConnStatus, OpenClawDisconnectReason};
use crate::ui::{style, text};

use super::grid::Grid;

/// 欢迎页 OpenClaw 引导卡可点击动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenClawGuideAction {
    AutoDetect,
    Retry,
    OpenSettings,
}

/// 欢迎页 OpenClaw 引导按钮命中矩形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenClawGuideHit {
    pub rect: Rect,
    pub action: OpenClawGuideAction,
}

/// 首页资源计数段命中矩形（`AGENTS.md` / `mcp` / `skills`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InventoryHit {
    pub kind: crate::app::overlay::LxInventoryKind,
    pub rect: Rect,
}

/// 图标像素画尺寸（列 × 像素行 = 单元格行 × 2）。
pub(crate) const LOGO_WIDTH: u16 = 20;
pub(crate) const LOGO_ROWS: u16 = 7;
/// `LX` 像素画 + 1 列间距 + `Web` 字样的组合宽度（20 + 1 + 3 = 24）。
pub(super) const WEB_LOGO_WIDTH: u16 = LOGO_WIDTH + 1 + 3;
/// 图标底边与 Tip 行之间的行距。
pub(crate) const LOGO_GAP: u16 = 2;
/// 选中入口下方的下划线行（字符与占用行数）。
const ENTRY_UNDERLINE: char = '─';
pub(super) const UNDERLINE_ROWS: u16 = 1;

/// 基准 LX 像素字标（20 列 × 14 像素行）；'.' 透明，其余字符取 `style::logo_pixel` 调色板。
///
/// 三个入口共用同一形状，仅按入口做配色微调，保证 `LX` 形象一致。
pub(crate) const ICON_LX: &[&str] = &[
    ".kkk...kkkkk....kkkk",
    "kppbk..kccck...kpppk",
    "kppbk..kbbbk...kppnk",
    "kppbk..kbbbk..kppnnk",
    "kppbk..kkbbbbkppnnk.",
    "kppbk...kbbbkppnnk..",
    "kppbk....kbkppnnk...",
    "kppbk....kbkppnk....",
    "kppbk....kppnnknpk..",
    "kppbk...kppnnknnpk..",
    "kppbk..kppnnknnnnpk.",
    "kppbkppkpppnkk.knnnk",
    "kbbbbbkpnnkk...knnnk",
    "kkkkkkkkkkk.....kkkk",
];

/// 按入口对基准字标做配色微调：形状不变、只换调色板槽位。
pub(crate) fn icon_pixel(entry: LxEntry, ch: char) -> char {
    match entry {
        LxEntry::Native => ch,
        // 粉/深粉 与 天蓝/冰蓝 互换。
        LxEntry::Hybrid => match ch {
            'p' => 'n',
            'n' => 'p',
            'b' => 'c',
            'c' => 'b',
            other => other,
        },
        // 粉系 与 蓝系 互换。
        LxEntry::Automation => match ch {
            'p' => 'c',
            'c' => 'p',
            'b' => 'n',
            'n' => 'b',
            other => other,
        },
        // 主粉与天蓝互换、深粉与冰蓝互换。
        LxEntry::AiWeb => match ch {
            'p' => 'b',
            'b' => 'p',
            'n' => 'c',
            'c' => 'n',
            other => other,
        },
    }
}

/// 放置 `LX` 图标（或纯 Web 模式下 `LX Web` 组合）：按整体宽度居中，放不下返回 None。
pub(super) fn place_icon_with_wordmark(
    tip_y: u16,
    region_top: u16,
    content_x: u16,
    content_w: u16,
    web_only: bool,
) -> Option<(u16, u16)> {
    let total_w = if web_only {
        let label_w = u16::try_from(text::LX_ENTRY_AI_WEB.width()).unwrap_or(3);
        LOGO_WIDTH
            .saturating_add(1)
            .saturating_add(label_w)
            .max(WEB_LOGO_WIDTH)
    } else {
        LOGO_WIDTH
    };
    if content_w < total_w {
        return None;
    }
    let top = tip_y
        .checked_sub(LOGO_GAP + LOGO_ROWS)
        .filter(|top| *top >= region_top)?;
    let x = content_x + content_w.saturating_sub(total_w) / 2;
    Some((x, top))
}

/// 在 `LX` 像素画右侧紧邻绘制 `Web` 字样（与像素画底边基线对齐）。
pub(super) fn draw_web_wordmark(grid: &mut Grid, ix: u16, iy: u16) {
    let wx = ix.saturating_add(LOGO_WIDTH).saturating_add(1);
    let wy = iy.saturating_add(LOGO_ROWS.saturating_sub(1));
    let label = text::LX_ENTRY_AI_WEB;
    let length = label.chars().count();
    for (position, ch) in label.chars().enumerate() {
        let cell_style = style::lx_entry_label_style(LxEntry::AiWeb, position, length, true);
        grid.set(wx.saturating_add(position as u16), wy, ch, cell_style);
    }
}

/// 绘制像素字标（按入口调色）。
pub(super) fn draw_icon(grid: &mut Grid, x: u16, y: u16, entry: LxEntry) {
    for (row, pair) in ICON_LX.chunks(2).enumerate() {
        let [top, bottom] = pair else {
            break;
        };
        let cell_y = y + row as u16;
        for column in 0..LOGO_WIDTH {
            let top = icon_pixel(entry, top.chars().nth(usize::from(column)).unwrap_or('.'));
            let bottom = icon_pixel(
                entry,
                bottom.chars().nth(usize::from(column)).unwrap_or('.'),
            );
            if let Some((ch, pixel_style)) = pixel_glyph(top, bottom) {
                grid.set(x + column, cell_y, ch, pixel_style);
            }
        }
    }
}

/// 直接把基准 LX 图标像素画进缓冲区（信任页品牌区复用；不走整页网格）。
pub(crate) fn draw_art(buf: &mut Buffer, x: u16, y: u16) {
    for (row, pair) in ICON_LX.chunks(2).enumerate() {
        let [top, bottom] = pair else {
            break;
        };
        let cell_y = y + row as u16;
        for column in 0..LOGO_WIDTH {
            let top = top.chars().nth(usize::from(column)).unwrap_or('.');
            let bottom = bottom.chars().nth(usize::from(column)).unwrap_or('.');
            if let Some((ch, pixel_style)) = pixel_glyph(top, bottom)
                && let Some(cell) = buf.cell_mut((x + column, cell_y))
            {
                cell.set_char(ch);
                cell.set_style(pixel_style);
            }
        }
    }
}

/// 两个纵向像素画进一个单元格：同色实块，异色上半块（前景上/背景下）。
fn pixel_glyph(top: char, bottom: char) -> Option<(char, Style)> {
    match (style::logo_pixel(top), style::logo_pixel(bottom)) {
        (None, None) => None,
        (Some(color), None) => Some(('▀', Style::default().fg(color))),
        (None, Some(color)) => Some(('▄', Style::default().fg(color))),
        (Some(color), Some(_)) if top == bottom => Some(('█', Style::default().fg(color))),
        (Some(top_color), Some(bottom_color)) => {
            Some(('▀', Style::default().fg(top_color).bg(bottom_color)))
        }
    }
}

/// 首页资源计数：`1 AGENTS.md · 4 mcp · 3 skills`；失败追加 `1 error`。
/// 窄窗格容不下全段时优先省略左侧 `AGENTS.md`，保留核心 `mcp · skills`。
///
/// 与 [`layout_inventory`] 共用唯一布局口径，保证绘制与鼠标命中完全一致。
pub(super) fn draw_inventory(grid: &mut Grid, rect: Rect, counts: StartupCounts) {
    let (placed, _) = layout_inventory(rect, counts);
    for (x, value, value_style) in placed {
        grid.put(x, rect.y, &value, value_style);
    }
}

/// 同源计算 `AGENTS.md · mcp · skills` 渲染段与命中矩形，确保绘制与点击完全一致。
pub(super) fn layout_inventory(
    rect: Rect,
    counts: StartupCounts,
) -> (Vec<(u16, String, Style)>, Vec<InventoryHit>) {
    use crate::app::overlay::LxInventoryKind;

    if rect.width == 0 || rect.height == 0 {
        return (Vec::new(), Vec::new());
    }
    let sep = (
        format!(" {} ", text::LX_ENTRY_SEPARATOR),
        style::muted(),
        None,
    );
    let agents_md = (
        format!("{} {}", counts.agents_md, text::LX_HOME_AGENTS_MD),
        style::chat_agents_md(),
        Some(LxInventoryKind::AgentsMd),
    );
    let mcp = inventory_parts(
        counts.mcp,
        text::LX_HOME_MCP,
        style::chat_tool_verb(),
        LxInventoryKind::Mcp,
    );
    let skills = inventory_parts(
        counts.skills,
        text::LX_HOME_SKILLS,
        style::chat_tool_param(),
        LxInventoryKind::Skills,
    );
    let mut core_segments: Vec<(String, Style, Option<LxInventoryKind>)> = mcp;
    core_segments.push(sep.clone());
    core_segments.extend(skills);

    let mut full_segments: Vec<(String, Style, Option<LxInventoryKind>)> = vec![agents_md, sep];
    full_segments.extend(core_segments.iter().cloned());

    let full_width: usize = full_segments
        .iter()
        .map(|(value, _, _)| value.width())
        .sum();
    let segments = if full_width <= usize::from(rect.width) {
        full_segments
    } else {
        core_segments
    };
    let width: usize = segments.iter().map(|(value, _, _)| value.width()).sum();
    let width = u16::try_from(width).unwrap_or(u16::MAX);
    // 放得下时居中绘制；极窄超宽时从左起按剩余列宽截断。
    let mut x = if width > rect.width {
        rect.x
    } else {
        rect.x + rect.width.saturating_sub(width) / 2
    };
    let mut remaining = usize::from(rect.width);
    let mut placed = Vec::with_capacity(segments.len());
    let mut hits = Vec::with_capacity(3);
    let mut active_hit: Option<(LxInventoryKind, u16, u16)> = None;

    for (value, value_style, kind) in segments {
        if remaining == 0 {
            break;
        }
        let value = text::truncate_to_width(&value, remaining);
        if value.is_empty() {
            break;
        }
        let used = value.width().min(remaining);
        let used_u16 = u16::try_from(used).unwrap_or(u16::MAX);
        match (active_hit, kind) {
            (Some((cur_kind, start_x, cur_w)), Some(next_kind))
                if cur_kind == next_kind && start_x.saturating_add(cur_w) == x =>
            {
                active_hit = Some((cur_kind, start_x, cur_w.saturating_add(used_u16)));
            }
            (prev, Some(next_kind)) => {
                if let Some((prev_kind, start_x, cur_w)) = prev
                    && cur_w > 0
                {
                    hits.push(InventoryHit {
                        kind: prev_kind,
                        rect: Rect::new(start_x, rect.y, cur_w, 1),
                    });
                }
                active_hit = Some((next_kind, x, used_u16));
            }
            (prev, None) => {
                if let Some((prev_kind, start_x, cur_w)) = prev
                    && cur_w > 0
                {
                    hits.push(InventoryHit {
                        kind: prev_kind,
                        rect: Rect::new(start_x, rect.y, cur_w, 1),
                    });
                }
                active_hit = None;
            }
        }
        placed.push((x, value, value_style));
        x = x.saturating_add(used_u16);
        remaining = remaining.saturating_sub(used);
    }
    if let Some((prev_kind, start_x, cur_w)) = active_hit
        && cur_w > 0
    {
        hits.push(InventoryHit {
            kind: prev_kind,
            rect: Rect::new(start_x, rect.y, cur_w, 1),
        });
    }
    (placed, hits)
}

fn inventory_parts(
    count: StartupCount,
    label: &str,
    color: Style,
    kind: crate::app::overlay::LxInventoryKind,
) -> Vec<(String, Style, Option<crate::app::overlay::LxInventoryKind>)> {
    let mut parts = vec![(format!("{} {label}", count.ready), color, Some(kind))];
    if count.errors > 0 {
        let label = if count.errors == 1 {
            text::LX_HOME_ERROR
        } else {
            text::LX_HOME_ERRORS
        };
        parts.push((" ".to_string(), style::muted(), Some(kind)));
        parts.push((
            format!("{} {label}", count.errors),
            style::agent_fail(),
            Some(kind),
        ));
    }
    parts
}

/// 站点行标签按可用列截取：窄窗格不使用 `…`，否则 8 列的 Gemini/Grok
/// 都会变成同一个 `G…`，用户无法区分。
pub(super) fn ai_web_site_label_for_width(
    site: crate::app::state::AiWebSite,
    width: u16,
) -> String {
    let label = text::ai_web_site_label(site);
    if label.width() <= usize::from(width) {
        return label.to_string();
    }
    label.chars().take(usize::from(width)).collect()
}

/// 计算 AI Web 站点选择行内各站点的命中矩形（水平居中于 `rect`）。
pub(super) fn place_ai_web_sites(rect: Rect) -> Vec<(crate::app::state::AiWebSite, Rect)> {
    if rect.width == 0 || rect.height == 0 {
        return Vec::new();
    }
    const SITE_GAP: u16 = 3;
    let sites = crate::app::state::AiWebSite::ALL;
    let mut widths: Vec<u16> = sites
        .iter()
        .map(|site| u16::try_from(text::ai_web_site_label(*site).width()).unwrap_or(u16::MAX))
        .collect();
    let gaps = u16::try_from(sites.len().saturating_sub(1)).unwrap_or(0);
    let natural = widths
        .iter()
        .fold(0u16, |sum, w| sum.saturating_add(*w))
        .saturating_add(SITE_GAP.saturating_mul(gaps));
    // 窄窗格优先保证三个站点都可见：把间隔从 3 降到 1，再按可用列均分。
    // 8 列时得到 [2,2,2]，10 列时得到 [3,3,2]，避免后两个站点退化成同名单字母。
    let gap = if natural > rect.width { 1 } else { SITE_GAP };
    if natural > rect.width {
        // 窄窗格：按可用列等分宽度，避免后一个站点被整体裁掉而无法点击。
        let available = rect.width.saturating_sub(gap.saturating_mul(gaps));
        let count = u16::try_from(sites.len()).unwrap_or(1).max(1);
        let base = (available / count).max(1);
        let remainder = available.saturating_sub(base.saturating_mul(count));
        for (index, width) in widths.iter_mut().enumerate() {
            let in_remainder = u16::try_from(index).is_ok_and(|i| i < remainder);
            *width = base.saturating_add(u16::from(in_remainder));
        }
    }
    let total = widths
        .iter()
        .fold(0u16, |sum, w| sum.saturating_add(*w))
        .saturating_add(gap.saturating_mul(gaps));
    let mut x = rect.x.saturating_add(rect.width.saturating_sub(total) / 2);
    let mut out = Vec::with_capacity(sites.len());
    for (site, w) in sites.into_iter().zip(widths) {
        let clamped_w = w.min(rect.right().saturating_sub(x));
        if clamped_w > 0 {
            out.push((site, Rect::new(x, rect.y, clamped_w, 1)));
        }
        x = x.saturating_add(w).saturating_add(gap);
    }
    out
}

/// 绘制 AI Web 站点选择行：采用各站点品牌渐变色，选中项加粗，并在处于二级焦点时绘制下划线。
pub(super) fn draw_ai_web_sites(
    grid: &mut Grid,
    rect: Rect,
    selected: crate::app::state::AiWebSite,
    show_underline: bool,
) {
    let placed = place_ai_web_sites(rect);
    let can_underline = rect.height > UNDERLINE_ROWS;
    for (index, (site, site_rect)) in placed.iter().enumerate() {
        let label = ai_web_site_label_for_width(*site, site_rect.width);
        let length = label.chars().count();
        let is_selected = *site == selected;
        for (position, ch) in label.chars().enumerate() {
            let cell_style = style::ai_web_site_label_style(*site, position, length, is_selected);
            grid.set(
                site_rect.x.saturating_add(position as u16),
                site_rect.y,
                ch,
                cell_style,
            );
        }
        if show_underline && is_selected && can_underline {
            for position in 0..length {
                let cell_style = style::ai_web_site_label_style(*site, position, length, false);
                grid.set(
                    site_rect.x.saturating_add(position as u16),
                    site_rect.y + UNDERLINE_ROWS,
                    ENTRY_UNDERLINE,
                    cell_style,
                );
            }
        }
        if let Some((_, next_rect)) = placed.get(index + 1) {
            let gap = next_rect.x.saturating_sub(site_rect.right());
            grid.put(
                site_rect.right().saturating_add(gap / 2),
                site_rect.y,
                text::LX_ENTRY_SEPARATOR,
                style::muted(),
            );
        }
    }
}

/// 绘制 Tip 提示行：`Tip:` 前缀强调色、其后句子次要信息；整体居中、超宽截断。
pub(super) fn draw_tip(grid: &mut Grid, rect: Rect, entry: LxEntry) {
    let full = format!(
        "{} {}",
        text::LX_TIP_PREFIX,
        text::lx_entry_description(entry)
    );
    let full = text::truncate_to_width(&full, usize::from(rect.width));
    let full_w = u16::try_from(full.width()).unwrap_or(u16::MAX);
    let start = rect.x + rect.width.saturating_sub(full_w) / 2;
    let Some(rest) = full.strip_prefix(text::LX_TIP_PREFIX) else {
        grid.put(start, rect.y, &full, style::muted());
        return;
    };
    grid.put(start, rect.y, text::LX_TIP_PREFIX, style::accent());
    let prefix_w = u16::try_from(text::LX_TIP_PREFIX.width()).unwrap_or(0);
    grid.put(start + prefix_w, rect.y, rest, style::muted());
}

/// 绘制 AI Web 首页站点行正下方的提示词注入状态说明（居中，窄宽或当前不可切换时省略快捷键提示再截断）。
pub(super) fn draw_ai_web_prompt_hint(
    grid: &mut Grid,
    rect: Rect,
    indicator: crate::app::state::AiWebPromptIndicator,
    can_toggle: bool,
) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let primary_style = style::ai_web_prompt_home(indicator);
    let (primary, suffix) = match indicator {
        crate::app::state::AiWebPromptIndicator::Active => (
            format!(
                "{} {}",
                text::agent::STEP_MARK_DOT_FILLED,
                text::LX_AI_WEB_PROMPT_HOME_ON
            ),
            can_toggle.then(|| {
                format!(
                    " {} {}",
                    text::LX_ENTRY_SEPARATOR,
                    text::LX_AI_WEB_PROMPT_HOME_TOGGLE_HINT
                )
            }),
        ),
        crate::app::state::AiWebPromptIndicator::Off => (
            format!(
                "{} {}",
                text::agent::STEP_MARK_DOT_HOLLOW,
                text::LX_AI_WEB_PROMPT_HOME_OFF
            ),
            can_toggle.then(|| {
                format!(
                    " {} {}",
                    text::LX_ENTRY_SEPARATOR,
                    text::LX_AI_WEB_PROMPT_HOME_TOGGLE_HINT
                )
            }),
        ),
        crate::app::state::AiWebPromptIndicator::Unconfigured => (
            format!(
                "{} {}",
                text::agent::STEP_MARK_DOT_HOLLOW,
                text::LX_AI_WEB_PROMPT_HOME_NONE
            ),
            None,
        ),
    };
    let primary_w = primary.width();
    let suffix_w = suffix.as_ref().map_or(0, |s| s.width());
    let show_suffix = suffix.is_some() && primary_w + suffix_w <= usize::from(rect.width);
    if show_suffix {
        let total_w = u16::try_from(primary_w + suffix_w).unwrap_or(rect.width);
        let x = rect.x + rect.width.saturating_sub(total_w) / 2;
        grid.put(x, rect.y, &primary, primary_style);
        if let Some(suf) = suffix.as_deref() {
            grid.put(
                x.saturating_add(u16::try_from(primary_w).unwrap_or(0)),
                rect.y,
                suf,
                style::muted(),
            );
        }
    } else {
        let clipped = text::truncate_to_width(&primary, usize::from(rect.width));
        let clipped_w = u16::try_from(clipped.width()).unwrap_or(rect.width);
        let x = rect.x + rect.width.saturating_sub(clipped_w) / 2;
        grid.put(x, rect.y, &clipped, primary_style);
    }
}

/// 标签页式入口：标签按该入口 logo 粉→蓝渐变着色、选中加粗；横排用 `·` 分隔。
pub(super) fn draw_entries(
    grid: &mut Grid,
    selected: LxEntry,
    entries: &[(LxEntry, Rect)],
    horizontal: bool,
    show_underline: bool,
) {
    for (index, (entry, rect)) in entries.iter().enumerate() {
        let label = text::lx_entry_label(*entry);
        let length = label.chars().count();
        for (position, ch) in label.chars().enumerate() {
            let cell_style =
                style::lx_entry_label_style(*entry, position, length, *entry == selected);
            grid.set(
                rect.x.saturating_add(position as u16),
                rect.y,
                ch,
                cell_style,
            );
        }
        if show_underline && *entry == selected {
            for position in 0..length {
                let cell_style = style::lx_entry_label_style(*entry, position, length, false);
                grid.set(
                    rect.x.saturating_add(position as u16),
                    rect.y + UNDERLINE_ROWS,
                    ENTRY_UNDERLINE,
                    cell_style,
                );
            }
        }
        if horizontal && let Some((_, next)) = entries.get(index + 1) {
            let gap = next.x.saturating_sub(rect.right());
            grid.put(
                rect.right() + gap / 2,
                rect.y,
                text::LX_ENTRY_SEPARATOR,
                style::muted(),
            );
        }
    }
}

fn guide_actions(status: &OpenClawConnStatus) -> Vec<OpenClawGuideAction> {
    match status {
        // `Connecting` 在 `place_openclaw_guide` 已提前返回、不会走到这里，与 `Connected` 同臂。
        OpenClawConnStatus::Connected | OpenClawConnStatus::Connecting => Vec::new(),
        OpenClawConnStatus::Reconnecting { .. } => {
            vec![OpenClawGuideAction::OpenSettings]
        }
        OpenClawConnStatus::Disconnected(reason) => match reason {
            OpenClawDisconnectReason::Disabled => vec![OpenClawGuideAction::OpenSettings],
            OpenClawDisconnectReason::NotConfigured
            | OpenClawDisconnectReason::AuthFailed { .. } => {
                vec![
                    OpenClawGuideAction::AutoDetect,
                    OpenClawGuideAction::OpenSettings,
                ]
            }
            OpenClawDisconnectReason::PairingRequired { .. }
            | OpenClawDisconnectReason::GatewayUnreachable { .. }
            | OpenClawDisconnectReason::ProtocolMismatch { .. }
            | OpenClawDisconnectReason::NetworkError { .. } => {
                vec![
                    OpenClawGuideAction::Retry,
                    OpenClawGuideAction::OpenSettings,
                ]
            }
        },
    }
}

fn guide_button_label(action: OpenClawGuideAction) -> String {
    let text_label = match action {
        OpenClawGuideAction::AutoDetect => text::OPENCLAW_BTN_AUTO_DETECT,
        OpenClawGuideAction::Retry => text::OPENCLAW_BTN_RETRY,
        OpenClawGuideAction::OpenSettings => text::OPENCLAW_BTN_OPEN_SETTINGS,
    };
    format!("[ {text_label} ]")
}

fn guide_is_error(status: &OpenClawConnStatus) -> bool {
    matches!(
        status,
        OpenClawConnStatus::Disconnected(
            OpenClawDisconnectReason::GatewayUnreachable { .. }
                | OpenClawDisconnectReason::AuthFailed { .. }
                | OpenClawDisconnectReason::PairingRequired { .. }
                | OpenClawDisconnectReason::ProtocolMismatch { .. }
                | OpenClawDisconnectReason::NetworkError { .. }
        )
    )
}

fn wrap_guide_body(body: &str, inner_w: usize) -> Vec<String> {
    if body.trim().is_empty() || inner_w == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for para in body.lines() {
        let trimmed = para.trim();
        if trimmed.is_empty() {
            continue;
        }
        lines.extend(text::wrap(trimmed, inner_w));
    }
    lines
}

/// 引导卡在指定宽度下的理想高度（含上下边框）。
pub(super) fn guide_height(status: &OpenClawConnStatus, avail_w: u16) -> u16 {
    let Some((_, body)) = text::openclaw_status_guide(status) else {
        return 0;
    };
    let card_w = avail_w.min(68).max(avail_w.min(28));
    let inner_w = usize::from(card_w.saturating_sub(4)).max(1);
    let body_lines = wrap_guide_body(&body, inner_w);
    // 顶边框(1) + 标题(1) + 正文(N) + 呼吸空行(1) + 按钮行(1) + 底边框(1)
    let base = 5u16;
    base.saturating_add(u16::try_from(body_lines.len()).unwrap_or(0))
}

/// 计算未连接/离线引导卡的边框矩形与按钮命中矩形。
pub(super) fn place_openclaw_guide(
    rect: Rect,
    status: &OpenClawConnStatus,
) -> (Rect, Vec<OpenClawGuideHit>) {
    if rect.width == 0
        || rect.height == 0
        || matches!(
            status,
            OpenClawConnStatus::Connected | OpenClawConnStatus::Connecting
        )
    {
        return (Rect::default(), Vec::new());
    }
    let card_w = rect.width.min(68).max(rect.width.min(28));
    let card_x = rect.x.saturating_add(rect.width.saturating_sub(card_w) / 2);
    let ideal_h = guide_height(status, rect.width);
    let card_h = ideal_h.min(rect.height).max(1);
    let card_rect = Rect::new(card_x, rect.y, card_w, card_h);

    let actions = guide_actions(status);
    if actions.is_empty() || card_h < 2 || card_w < 8 {
        return (card_rect, Vec::new());
    }
    let has_border = card_h >= 4 && card_w >= 12;
    let btn_y = if has_border {
        card_rect.bottom().saturating_sub(2)
    } else {
        card_rect.bottom().saturating_sub(1)
    };
    let inner_x = if has_border {
        card_rect.x.saturating_add(2)
    } else {
        card_rect.x
    };
    let inner_w = if has_border {
        card_rect.width.saturating_sub(4)
    } else {
        card_rect.width
    };
    if inner_w == 0 {
        return (card_rect, Vec::new());
    }

    let labels: Vec<(OpenClawGuideAction, String)> = actions
        .into_iter()
        .map(|a| (a, guide_button_label(a)))
        .collect();
    let gap = 2u16;
    let total_w: u16 = labels
        .iter()
        .map(|(_, l)| u16::try_from(l.width()).unwrap_or(u16::MAX))
        .fold(0u16, |acc, w| acc.saturating_add(w))
        .saturating_add(
            gap.saturating_mul(u16::try_from(labels.len().saturating_sub(1)).unwrap_or(0)),
        );
    let gap = if total_w > inner_w { 1 } else { gap };
    let mut x = inner_x;
    let mut hits = Vec::with_capacity(labels.len());
    for (action, label) in labels {
        let avail = inner_x.saturating_add(inner_w).saturating_sub(x);
        if avail == 0 {
            break;
        }
        let w = u16::try_from(label.width()).unwrap_or(u16::MAX).min(avail);
        if w > 0 {
            hits.push(OpenClawGuideHit {
                rect: Rect::new(x, btn_y, w, 1),
                action,
            });
            x = x.saturating_add(w).saturating_add(gap);
        }
    }
    (card_rect, hits)
}

/// 绘制未配置 / 离线 / 重连中的友好分步引导卡片与可点击胶囊按钮。
pub(super) fn draw_openclaw_guide(
    grid: &mut Grid,
    rect: Rect,
    status: &OpenClawConnStatus,
    loading_frame: usize,
) -> Vec<OpenClawGuideHit> {
    let Some((title, body)) = text::openclaw_status_guide(status) else {
        return Vec::new();
    };
    let (card_rect, hits) = place_openclaw_guide(rect, status);
    if card_rect.width == 0 || card_rect.height == 0 {
        return Vec::new();
    }
    let has_border = card_rect.height >= 4 && card_rect.width >= 12;
    let is_error = guide_is_error(status);
    let border_style = style::openclaw_guide_border(is_error);

    if has_border {
        let right = card_rect.right().saturating_sub(1);
        let bottom = card_rect.bottom().saturating_sub(1);
        grid.set(card_rect.x, card_rect.y, '┌', border_style);
        grid.set(right, card_rect.y, '┐', border_style);
        grid.set(card_rect.x, bottom, '└', border_style);
        grid.set(right, bottom, '┘', border_style);
        for x in (card_rect.x + 1)..right {
            grid.set(x, card_rect.y, '─', border_style);
            grid.set(x, bottom, '─', border_style);
        }
        for y in (card_rect.y + 1)..bottom {
            grid.set(card_rect.x, y, '│', border_style);
            grid.set(right, y, '│', border_style);
        }
    }

    let inner_x = if has_border {
        card_rect.x.saturating_add(2)
    } else {
        card_rect.x
    };
    let inner_w = if has_border {
        card_rect.width.saturating_sub(4)
    } else {
        card_rect.width
    };
    if inner_w == 0 {
        return hits;
    }

    let title_y = if has_border {
        card_rect.y.saturating_add(1)
    } else {
        card_rect.y
    };
    let dot = match status {
        OpenClawConnStatus::Connecting | OpenClawConnStatus::Reconnecting { .. } => {
            text::OPENCLAW_RECONNECT_FRAMES[loading_frame % text::OPENCLAW_RECONNECT_FRAMES.len()]
        }
        _ => text::OPENCLAW_DOT_OFFLINE,
    };
    let dot_style = style::openclaw_conn_dot(status);
    let dot_w = u16::try_from(dot.width()).unwrap_or(1);
    grid.put_clipped(inner_x, title_y, dot, dot_style, inner_w);
    let title_x = inner_x.saturating_add(dot_w).saturating_add(1);
    let title_avail = inner_x.saturating_add(inner_w).saturating_sub(title_x);
    if title_avail > 0 {
        let clipped_title = text::truncate_to_width(title, usize::from(title_avail));
        grid.put_clipped(
            title_x,
            title_y,
            &clipped_title,
            style::strong(),
            title_avail,
        );
    }

    // 留给正文的垂直行数（避开标题行与底部按钮行）。
    let btn_y = hits.first().map_or(
        if has_border {
            card_rect.bottom().saturating_sub(1)
        } else {
            card_rect.bottom()
        },
        |hit| hit.rect.y,
    );
    let body_top = title_y.saturating_add(1);
    let max_body_rows = usize::from(btn_y.saturating_sub(body_top));
    if max_body_rows > 0 {
        let wrapped = wrap_guide_body(&body, usize::from(inner_w));
        for (idx, line) in wrapped.into_iter().take(max_body_rows).enumerate() {
            let y = body_top.saturating_add(u16::try_from(idx).unwrap_or(0));
            grid.put_clipped(inner_x, y, &line, style::muted(), inner_w);
        }
    }

    for (idx, hit) in hits.iter().enumerate() {
        let label =
            text::truncate_to_width(&guide_button_label(hit.action), usize::from(hit.rect.width));
        let btn_style = style::openclaw_guide_button(idx == 0);
        grid.put_clipped(hit.rect.x, hit.rect.y, &label, btn_style, hit.rect.width);
    }

    hits
}

#[cfg(test)]
mod tests;

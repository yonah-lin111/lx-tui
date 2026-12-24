//! 屏幕区域划分：纯函数，输入终端矩形与状态。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{AppState, CompactPanel};
use crate::config::Config;
use crate::tiling::COLLAPSED_STRIP;
use crate::ui::text;

/// 导航按钮与 tab 条之间的留白列数。
const COMPACT_HEADER_GAP: u16 = 1;

/// 主界面各区域的矩形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewLayout {
    pub left_panel: Rect,
    pub tab_bar: Rect,
    pub main_content: Rect,
    /// 右侧统一容器（外框 + `Prompt`/`Todo` tab + 底边框身份标签）。
    pub right_panel: Rect,
    /// 右栏是否位于主内容左侧（与 main_content 互换）。
    pub right_panel_left: bool,
    /// 紧凑模式顶部导航栏（单行）；桌面布局为 0。
    pub compact_header: Rect,
    /// 紧凑模式左栏入口按钮；桌面布局为 0。
    pub compact_left_button: Rect,
    /// 紧凑模式右栏入口按钮；桌面布局为 0。
    pub compact_right_button: Rect,
    /// 紧凑模式退出按钮（`[EXIT]` 或 `[x]`，极窄时宽度为 0）；桌面布局为 0。
    pub compact_exit_button: Rect,
    /// 当前是否为紧凑单列布局。
    pub compact: bool,
}

/// 紧凑顶栏动态尺寸规格（由 `&AppState` 纯推导，供紧凑布局计算精确不重叠矩形）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactHeaderSpec {
    pub panel: Option<CompactPanel>,
    pub left_width: u16,
    pub right_width: u16,
    pub exit_width: u16,
}

impl CompactHeaderSpec {
    /// 由当前状态推导动态顶栏按钮宽度（`[ws]`/`[ws*]`、当前右栏页名、渐进 `[EXIT]`/`[x]`）。
    pub fn from_state(state: &AppState, area_width: u16) -> Self {
        let left_label = if state.has_active_workspace_agent() {
            text::COMPACT_LEFT_ACTIVE_LABEL
        } else {
            text::COMPACT_LEFT_LABEL
        };
        let right_label = text::compact_right_label(state.right_tab);
        let exit_width = text::compact_exit_label(area_width)
            .map(|s| u16::try_from(s.width()).unwrap_or(u16::MAX))
            .unwrap_or(0);
        Self {
            panel: state.compact_panel(),
            left_width: u16::try_from(left_label.width()).unwrap_or(u16::MAX),
            right_width: u16::try_from(right_label.width()).unwrap_or(u16::MAX),
            exit_width,
        }
    }

    /// 无状态默认规格（兼容 `compute` / `compute_with_panel` 纯布局调用方）。
    pub fn default_for(panel: Option<CompactPanel>, area_width: u16) -> Self {
        let exit_width = text::compact_exit_label(area_width)
            .map(|s| u16::try_from(s.width()).unwrap_or(u16::MAX))
            .unwrap_or(0);
        Self {
            panel,
            left_width: u16::try_from(text::COMPACT_LEFT_LABEL.width()).unwrap_or(u16::MAX),
            right_width: u16::try_from(text::COMPACT_RIGHT_LABEL.width()).unwrap_or(u16::MAX),
            exit_width,
        }
    }
}

/// 按当前完整 [`AppState`] 划分主界面（渲染与鼠标命中统一入口）。
pub fn compute_for_state(area: Rect, config: &Config, state: &AppState) -> ViewLayout {
    if area.width > 0 && area.width <= config.narrow_width {
        return compact_layout(area, CompactHeaderSpec::from_state(state, area.width));
    }
    compute_with_panel(
        area,
        config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
        state.compact_panel(),
    )
}

/// 划分主界面；标签栏横跨主区与 prompt 栏，prompt 与窗格同顶同底；
/// 侧栏折叠且宽度充足时保留窄条，prompt 始终可见；`prompt_left` 为真时
/// prompt 紧贴侧栏、窗格在主区右侧；右列面板折叠时收为 `COLLAPSED_STRIP` 窄条。
///
/// 紧凑布局固定显示 Chat；需要全屏侧栏的调用方使用 [`compute_with_panel`]。
pub fn compute(
    area: Rect,
    config: &Config,
    sidebar_collapsed: bool,
    sidebar_width: u16,
    prompt_collapsed: bool,
    prompt_width: u16,
    prompt_left: bool,
    panes_collapsed: bool,
) -> ViewLayout {
    compute_with_panel(
        area,
        config,
        sidebar_collapsed,
        sidebar_width,
        prompt_collapsed,
        prompt_width,
        prompt_left,
        panes_collapsed,
        None,
    )
}

/// 划分主界面；`compact_panel` 在紧凑模式下决定显示 Chat、全屏左栏或全屏右栏。
#[allow(clippy::too_many_arguments)]
pub fn compute_with_panel(
    area: Rect,
    config: &Config,
    sidebar_collapsed: bool,
    sidebar_width: u16,
    prompt_collapsed: bool,
    prompt_width: u16,
    prompt_left: bool,
    panes_collapsed: bool,
    compact_panel: Option<CompactPanel>,
) -> ViewLayout {
    if area.width > 0 && area.width <= config.narrow_width {
        return compact_layout(
            area,
            CompactHeaderSpec::default_for(compact_panel, area.width),
        );
    }
    let sidebar_width = resolved_sidebar_width(area, config, sidebar_collapsed, sidebar_width);
    let left_panel = Rect {
        width: sidebar_width,
        ..area
    };
    let available = area.width.saturating_sub(sidebar_width);
    let strip = COLLAPSED_STRIP.min(available);
    // 位置模型：只有右列面板可折叠（prompt 在右折叠 prompt，prompt 在左折叠主区）。
    let prompt_width = if prompt_left && panes_collapsed {
        available.saturating_sub(strip)
    } else if prompt_collapsed && !prompt_left {
        strip
    } else {
        clamp_prompt_width(available, prompt_width, config.min_pane_width)
    };
    let main_width = if prompt_left && panes_collapsed {
        strip
    } else {
        available.saturating_sub(prompt_width)
    };
    let main_x = area.x + sidebar_width;
    let tab_bar = Rect {
        x: main_x,
        y: area.y,
        width: available,
        height: 1.min(area.height),
    };
    let body_y = area.y + tab_bar.height;
    let body_height = area.height.saturating_sub(tab_bar.height);
    let (panes_x, prompt_x) = if prompt_left {
        (main_x + prompt_width, main_x)
    } else {
        (main_x, area.x + area.width - prompt_width)
    };
    let right_panel = Rect {
        x: prompt_x,
        y: body_y,
        width: prompt_width,
        height: body_height,
    };
    let main_content = Rect {
        x: panes_x,
        y: body_y,
        width: main_width,
        height: body_height,
    };
    let zero = Rect::new(area.x, area.y, 0, 0);

    ViewLayout {
        left_panel,
        tab_bar,
        main_content,
        right_panel,
        right_panel_left: prompt_left,
        compact_header: zero,
        compact_left_button: zero,
        compact_right_button: zero,
        compact_exit_button: zero,
        compact: false,
    }
}

/// 紧凑单列布局：单行顶部导航栏 + Chat 或全屏侧栏。
///
/// 顶部行按 `[ws*] │ tabs │ [RightTab] │ [EXIT]/[x]` 排布，极端窄宽优先保 `[ws]` 与右栏按钮零重叠。
fn compact_layout(area: Rect, spec: CompactHeaderSpec) -> ViewLayout {
    let header_height = 1.min(area.height);
    let header = Rect::new(area.x, area.y, area.width, header_height);
    let body = Rect::new(
        area.x,
        area.y + header_height,
        area.width,
        area.height.saturating_sub(header_height),
    );

    let nav_height = header_height;
    let left_width = spec.left_width.min(area.width);
    let left_button = Rect::new(area.x, area.y, left_width, nav_height);

    let remaining_after_left = area.width.saturating_sub(left_width);
    let exit_needed = spec
        .right_width
        .saturating_add(spec.exit_width)
        .saturating_add(COMPACT_HEADER_GAP);
    let exit_button = if spec.exit_width > 0 && remaining_after_left >= exit_needed {
        Rect::new(
            area.right().saturating_sub(spec.exit_width),
            area.y,
            spec.exit_width,
            nav_height,
        )
    } else {
        Rect::new(area.right(), area.y, 0, nav_height)
    };

    let right_end = if exit_button.width > 0 {
        exit_button.x.saturating_sub(COMPACT_HEADER_GAP)
    } else {
        area.right()
    };
    let right_avail = right_end.saturating_sub(left_button.right());
    let right_width = spec.right_width.min(right_avail);
    let right_button = Rect::new(
        right_end.saturating_sub(right_width),
        area.y,
        right_width,
        nav_height,
    );

    let tab_x = left_button
        .right()
        .saturating_add(COMPACT_HEADER_GAP)
        .min(right_button.x);
    let tab_right = right_button.x.saturating_sub(COMPACT_HEADER_GAP).max(tab_x);
    let tab_bar = Rect::new(tab_x, area.y, tab_right.saturating_sub(tab_x), nav_height);

    let zero = Rect::new(body.x, body.y, 0, body.height);
    let (left_panel, main_content, right_panel) = match spec.panel {
        Some(CompactPanel::Left) => (body, zero, zero),
        Some(CompactPanel::Right) => (zero, zero, body),
        None => (zero, body, zero),
    };
    ViewLayout {
        left_panel,
        tab_bar,
        main_content,
        right_panel,
        right_panel_left: false,
        compact_header: header,
        compact_left_button: left_button,
        compact_right_button: right_button,
        compact_exit_button: exit_button,
        compact: true,
    }
}

/// 侧栏分区矩形：上半工作区列表、表头行（分割线 + Agents 标题与折叠按钮）、下半 agents。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarSections {
    pub workspaces: Rect,
    pub divider: Rect,
    pub agents: Rect,
}

/// 侧栏分区几何：展开态表头在竖直中线；agents 折叠时内容收为 0 行、表头贴底。
/// 内容区不足两行时返回 None，由调用方退回单列表渲染。
pub fn sidebar_sections(sidebar: Rect, agents_collapsed: bool) -> Option<SidebarSections> {
    if sidebar.width <= 2 || sidebar.height <= 2 {
        return None;
    }
    let inner = Rect::new(
        sidebar.x + 1,
        sidebar.y + 1,
        sidebar.width - 2,
        sidebar.height - 2,
    );
    if inner.height < 2 {
        return None;
    }
    let divider_row = if agents_collapsed {
        inner.height - 1
    } else {
        inner.height / 2
    };
    let workspaces = Rect {
        height: divider_row,
        ..inner
    };
    let divider = Rect {
        y: inner.y + divider_row,
        height: 1,
        ..inner
    };
    let agents = Rect {
        y: inner.y + divider_row + 1,
        height: inner.height - divider_row - 1,
        ..inner
    };
    Some(SidebarSections {
        workspaces,
        divider,
        agents,
    })
}

/// 右列默认宽度（侧栏位）：主区可用宽度的 2/5，两侧各保 `min_width`。
pub fn side_width(available: u16, min_width: u16) -> u16 {
    clamp_prompt_width(available, available.saturating_mul(2) / 5, min_width)
}

/// 启动默认右列宽度：按终端区域推算可用宽度后取 [`side_width`]。
pub fn default_side_width(area: Rect, config: &Config, sidebar_collapsed: bool) -> u16 {
    let available = area.width.saturating_sub(resolved_sidebar_width(
        area,
        config,
        sidebar_collapsed,
        config.sidebar_width,
    ));
    side_width(available, config.min_pane_width)
}

/// 拖拽侧栏分割线到屏幕列 `boundary_x` 时侧栏应有的宽度（屏幕坐标）。
///
/// 上限同时受配置与"主区至少 `min_pane_width`"约束；空间不足时回退最小宽度。
pub fn sidebar_width_at(view: &ViewLayout, config: &Config, boundary_x: u16) -> u16 {
    let total = view
        .main_content
        .right()
        .saturating_sub(view.left_panel.x)
        .max(view.left_panel.width);
    let max = config
        .sidebar_max_width
        .min(total.saturating_sub(config.min_pane_width))
        .max(config.sidebar_min_width);
    let desired = boundary_x
        .saturating_sub(view.left_panel.x)
        .saturating_add(1);
    desired.clamp(config.sidebar_min_width, max)
}

/// 拖拽分割线到屏幕列 `boundary_x` 时 prompt 应有的宽度（屏幕坐标）；
/// 按 prompt 所在侧换算：prompt 临靠哪条分割线，哪列就映射为当前宽度。
pub fn prompt_width_at(view: &ViewLayout, boundary_x: u16, min_width: u16) -> u16 {
    let available = view
        .main_content
        .width
        .saturating_add(view.right_panel.width);
    let width = if view.right_panel_left {
        boundary_x
            .saturating_sub(view.right_panel.x)
            .saturating_add(1)
    } else {
        view.right_panel.right().saturating_sub(boundary_x)
    };
    clamp_prompt_width(available, width, min_width)
}

/// 左栏宽度：展开取运行时值并钳制配置边界，折叠且宽度充足取窄条，否则隐藏。
///
/// 仅桌面分支调用：紧凑阈值内的宽度已在 [`compute_with_panel`] 提前返回，
/// 保留判断用于启动宽度推算与直接调用方。
fn resolved_sidebar_width(area: Rect, config: &Config, sidebar_collapsed: bool, width: u16) -> u16 {
    let wide_enough = area.width > config.narrow_width;
    if !sidebar_collapsed && wide_enough {
        width
            .clamp(config.sidebar_min_width, config.sidebar_max_width)
            .min(area.width)
    } else if sidebar_collapsed && wide_enough {
        COLLAPSED_STRIP
    } else {
        0
    }
}

/// 右栏宽度约束：两侧各保持至少 `min_width`；空间不足时均分。
fn clamp_prompt_width(available: u16, width: u16, min_width: u16) -> u16 {
    if available >= min_width.saturating_mul(2) {
        width.clamp(min_width, available - min_width)
    } else {
        available / 2
    }
}

#[cfg(test)]
mod tests;

//! `lx` 输入框 Markdown 块命令面板（`#` / `-` / `1.` / `>` / ```` ``` ```` / `|` 触发）。
//!
//! 样式、宽度与交互完全对齐 `@` 提及面板和 `/` 命令面板：
//! - 复用共享组件 [`CommandPanelView`]（`borderless: true` 顶部蓝色横线 + `❯` 选中标记 + 底部快捷键提示）；
//! - 宽度拉满至输入框全宽（`width: Some(input.width)`），底边紧贴输入框上沿（`PanelPlacement::Above`）；
//! - 统一读取 `lx.active_editor().panel`，自动兼容主输入框与 BTW composer；
//! - 绘制与鼠标点击/悬停/滚轮共用 [`layout`] / [`item_at`] 同一几何。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::state::Lx;
use crate::ui::text;
use crate::ui::widgets::command_panel::{
    self, CommandItem, CommandPanelView, PanelLayout, PanelPlacement,
};

/// 最多同时显示的候选行数（与 `@` / `/` 面板一致）。
const MAX_POPUP_ROWS: u16 = 8;
const PANEL_BORDER_ROWS: u16 = 2;
const PANEL_FOOTER_ROWS: u16 = 2;

struct PanelData {
    area: Rect,
    input: Rect,
    active: usize,
    anchor: usize,
    viewport: Option<usize>,
    rows: Vec<(String, String)>,
}

/// 面板上方可用区域：宽度与输入框严格等宽，底边贴输入框上沿。
fn panel_area(area: Rect, input: Rect) -> Option<Rect> {
    let above = input.y.saturating_sub(area.y);
    if above == 0 || input.width == 0 {
        return None;
    }
    Some(Rect::new(input.x, area.y, input.width, above))
}

fn panel_data(area: Rect, lx: &Lx) -> Option<PanelData> {
    if (lx.task.is_some() && !lx.btw_editing() && !lx.agents_editing())
        || super::approval::visible(lx)
    {
        return None;
    }
    // 更高优先级面板打开时让位，避免重影。
    let editor = lx.active_editor();
    if editor.paste_panel().is_some()
        || editor.text_paste_panel().is_some()
        || editor.mention().is_open()
        || editor.refer.is_some()
        || editor.slash.is_some()
    {
        return None;
    }
    let panel = editor.panel.as_ref()?;
    if panel.items().is_empty() {
        return None;
    }
    let input = super::input_rect(area, lx)?;
    let popup_area = panel_area(area, input)?;
    let rows = panel
        .items()
        .iter()
        .map(|id| text::block_command_text(*id))
        .collect();
    Some(PanelData {
        area: popup_area,
        input,
        active: panel.active(),
        anchor: panel.anchor(),
        viewport: panel.viewport(),
        rows,
    })
}

fn view<'a>(items: &'a [CommandItem<'a>], data: &'a PanelData) -> CommandPanelView<'a> {
    let above = data.area.height;
    let cap = above.min(
        MAX_POPUP_ROWS
            .saturating_add(PANEL_BORDER_ROWS)
            .saturating_add(PANEL_FOOTER_ROWS),
    );
    CommandPanelView {
        items,
        active: data.active,
        current: None,
        window_anchor: Some(data.anchor),
        window_start: data.viewport,
        anchor_row: above,
        max_height: Some(cap),
        fixed_height: false,
        title: Some(text::LX_BLOCK_PANEL_TITLE),
        tabs: None,
        right_title: None,
        footer: Some(text::COMMAND_PANEL_FOOTER),
        width: Some(data.input.width),
        placement: PanelPlacement::Above,
        borderless: true,
        hide_active_marker: false,
        disabled: None,
        disabled_label_style: None,
        context_lines: &[],
    }
}

/// 面板几何布局（供点击防穿透、滚轮命中与测试复用）。
pub(crate) fn layout(area: Rect, lx: &Lx) -> Option<PanelLayout> {
    let data = panel_data(area, lx)?;
    let items: Vec<CommandItem<'_>> = data
        .rows
        .iter()
        .map(|(label, preview)| CommandItem::Inline {
            label,
            preview,
            tag: "",
        })
        .collect();
    command_panel::layout(data.area, &view(&items, &data))
}

/// 屏幕坐标命中的 Markdown 命令条目索引。
pub(crate) fn item_at(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<usize> {
    let data = panel_data(area, lx)?;
    let items: Vec<CommandItem<'_>> = data
        .rows
        .iter()
        .map(|(label, preview)| CommandItem::Inline {
            label,
            preview,
            tag: "",
        })
        .collect();
    let lay = command_panel::layout(data.area, &view(&items, &data))?;
    command_panel::item_at(&lay, &items, column, row)
}

/// 绘制 Markdown 命令面板（在 `Buffer` 阶段绘制，与 `@` / `/` 面板同级）。
pub(super) fn render(area: Rect, buf: &mut Buffer, lx: &Lx) {
    let Some(data) = panel_data(area, lx) else {
        return;
    };
    let items: Vec<CommandItem<'_>> = data
        .rows
        .iter()
        .map(|(label, preview)| CommandItem::Inline {
            label,
            preview,
            tag: "",
        })
        .collect();
    command_panel::render(data.area, buf, &view(&items, &data));
}

//! Docs 面板几何与工具栏按钮布局：树视图与编辑视图共用外框内 2 行表头。

use ratatui::layout::Rect;

use crate::app::docs::DocsMode;
use crate::app::prompt::geometry::{PROMPT_TREE_HEADER_HEIGHT, prompt_body_split_with_todo};
use crate::tiling::pane_inner_rect;
use crate::ui::right_panel::prompt::geometry::{
    PROMPT_FOLDERS_WIDTH, prompt_divider_rect, prompt_toolbar_rect,
};

const BUTTON_WIDTH: u16 = 3;
const BUTTON_GAP: u16 = 1;

/// Docs 工具栏按钮种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocsToolbarButton {
    /// 树视图 `[/]` / 编辑视图 `[≡]`。
    Mode,
    /// 树视图右侧 `[+]` 快捷新建文档。
    New,
    /// 编辑视图 `[←]` 撤销。
    Undo,
    /// 编辑视图 `[→]` 重做。
    Redo,
    /// 编辑视图 `[refDir]` 引用文件夹弹窗。
    Folders,
    /// 编辑视图保存状态点 `●`。
    Save,
}

/// 工具栏行矩形（高 1）；面板过矮时为 None。
pub fn docs_toolbar_rect(panel: Rect) -> Option<Rect> {
    prompt_toolbar_rect(panel)
}

/// 标题/分割线行矩形（整行含左右边框列）；面板过矮时为 None。
pub fn docs_title_row_rect(panel: Rect) -> Option<Rect> {
    prompt_divider_rect(panel).map(|row| Rect {
        x: panel.x,
        width: panel.width,
        ..row
    })
}

/// 主内容区（扣除 2 行表头与右缘 1 列滚动条槽）。
pub fn docs_text_rect(panel: Rect) -> Rect {
    prompt_body_split_with_todo(panel, false, 0, 0, false).main
}

/// 主滚动条槽（含树视图扣掉搜索框+分割线的规则）。
pub fn docs_scrollbar_gutter(panel: Rect, mode: DocsMode) -> Option<Rect> {
    let gutter = prompt_body_split_with_todo(panel, false, 0, 0, false).main_scrollbar?;
    match mode {
        DocsMode::Tree => (gutter.height > PROMPT_TREE_HEADER_HEIGHT).then(|| Rect {
            y: gutter.y.saturating_add(PROMPT_TREE_HEADER_HEIGHT),
            height: gutter.height.saturating_sub(PROMPT_TREE_HEADER_HEIGHT),
            ..gutter
        }),
        DocsMode::Editor => (gutter.height > 0).then_some(gutter),
    }
}

/// 树视图搜索框行矩形。
pub fn docs_search_rect(panel: Rect) -> Option<Rect> {
    let inner = docs_text_rect(panel);
    (inner.width > 0 && inner.height > 0).then(|| Rect::new(inner.x, inner.y, inner.width, 1))
}

/// 工具栏按钮矩形（严格遵循窄屏退让优先级，不重叠、不贴出右边框）。
pub fn docs_toolbar_button_rect(
    panel: Rect,
    button: DocsToolbarButton,
    mode: DocsMode,
) -> Option<Rect> {
    docs_toolbar_button_rect_with_options(panel, button, mode, true)
}

/// 工具栏按钮矩形（支持按当前工作区类型隐藏 `[refDir]`）。
pub fn docs_toolbar_button_rect_with_options(
    panel: Rect,
    button: DocsToolbarButton,
    mode: DocsMode,
    show_ref_dir: bool,
) -> Option<Rect> {
    let bar = docs_toolbar_rect(panel)?;
    if bar.width == 0 {
        return None;
    }
    let inner = pane_inner_rect(panel);
    if inner.width == 0 {
        return None;
    }
    match mode {
        DocsMode::Tree => match button {
            DocsToolbarButton::Mode => {
                (bar.width >= BUTTON_WIDTH).then(|| Rect::new(bar.x, bar.y, BUTTON_WIDTH, 1))
            }
            DocsToolbarButton::New => {
                let x = inner.right().checked_sub(1 + BUTTON_WIDTH)?;
                // 至少在 `[≡]` 右侧保留 1 列空白间隙。
                let min_x = bar.x.saturating_add(BUTTON_WIDTH + 1);
                (x >= min_x).then(|| Rect::new(x, bar.y, BUTTON_WIDTH, 1))
            }
            _ => None,
        },
        DocsMode::Editor => {
            let save_x = bar.right().checked_sub(1)?;
            let mode_rect =
                (bar.width >= BUTTON_WIDTH).then(|| Rect::new(bar.x, bar.y, BUTTON_WIDTH, 1));
            let save_rect = (save_x >= bar.x.saturating_add(BUTTON_WIDTH + 1))
                .then(|| Rect::new(save_x, bar.y, 1, 1));
            let undo_x = bar.x.saturating_add(BUTTON_WIDTH + BUTTON_GAP);
            let redo_x = undo_x.saturating_add(BUTTON_WIDTH + BUTTON_GAP);
            let undo_redo_end = redo_x.saturating_add(BUTTON_WIDTH);
            // 优先保留 Mode 与 Save；再保留 Undo/Redo；最后保留 [refDir]。
            let has_undo_redo = save_rect.is_some_and(|save| undo_redo_end < save.x)
                || (save_rect.is_none() && undo_redo_end <= bar.right());
            let left_end = if has_undo_redo {
                undo_redo_end
            } else {
                bar.x.saturating_add(BUTTON_WIDTH)
            };
            let folders_rect = show_ref_dir
                .then(|| {
                    save_rect.and_then(|save| {
                        let fx = save.x.checked_sub(1 + PROMPT_FOLDERS_WIDTH)?;
                        (fx > left_end).then(|| Rect::new(fx, bar.y, PROMPT_FOLDERS_WIDTH, 1))
                    })
                })
                .flatten();
            match button {
                DocsToolbarButton::Mode => mode_rect,
                DocsToolbarButton::Undo => {
                    has_undo_redo.then(|| Rect::new(undo_x, bar.y, BUTTON_WIDTH, 1))
                }
                DocsToolbarButton::Redo => {
                    has_undo_redo.then(|| Rect::new(redo_x, bar.y, BUTTON_WIDTH, 1))
                }
                DocsToolbarButton::Folders => folders_rect,
                DocsToolbarButton::Save => save_rect,
                DocsToolbarButton::New => None,
            }
        }
    }
}

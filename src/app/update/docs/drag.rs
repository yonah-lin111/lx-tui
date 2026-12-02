//! Docs 树鼠标拖拽归类（reparent）：2 层文件夹嵌套校验与落点实时反显。

use std::time::Instant;

use crate::app::docs::{DocsDropHit, DocsEffect, DocsRowKind};
use crate::app::effects::Effect;
use crate::app::state::{AppState, DocsDrag, DocsDragSource, DocsDropMark};
use crate::app::toast::{Toast, ToastKind};
use crate::ui::text;

use super::tree_view::{click_docs_row, docs_row_double_click, open_docs_row, select_docs_row};

/// Docs 移动被拒绝的原因（决定 toast 文案）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocsMoveReject {
    Depth,
    Nested,
    Noop,
}

/// 按下树行：选中行并登记拖拽起点；搜索过滤词非空时禁用拖拽，折叠与双击推迟到松开。
pub fn begin_docs_drag(state: &mut AppState, row: usize) -> bool {
    let Some(row_data) = state.docs_panel.rows().get(row).copied() else {
        return false;
    };
    let source = match row_data.kind {
        DocsRowKind::Folder => state
            .docs_panel
            .tree
            .folder_of_row(row_data)
            .map(|folder| DocsDragSource::Folder(folder.id)),
        DocsRowKind::Item => state
            .docs_panel
            .tree
            .item_of_row(row_data)
            .map(|item| DocsDragSource::Item(item.id)),
    };
    let Some(source) = source else {
        return false;
    };
    let searching = !state.docs_panel.search.text().trim().is_empty();
    let changed = select_docs_row(state, row);
    state.docs_drag = Some(DocsDrag {
        source,
        from_row: row,
        pressed_at: Instant::now(),
        dragging: false,
        drop_mark: DocsDropMark::None,
        enabled: !searching,
    });
    state.docs_hover = None;
    changed
}

/// 拖动：跨到与起点不同的行或末行以下空白才置为拖动并实时计算落点高亮。
pub fn drag_docs_to(state: &mut AppState, hit: DocsDropHit) -> bool {
    let Some(drag) = state.docs_drag else {
        return false;
    };
    if !drag.enabled {
        return false;
    }
    let crossed = match hit {
        DocsDropHit::Row(row) => row != drag.from_row,
        DocsDropHit::Root => true,
        DocsDropHit::Outside => false,
    };
    let dragging = drag.dragging || crossed;
    let mark = if dragging {
        docs_drop_mark(state, &drag, hit)
    } else {
        DocsDropMark::None
    };
    if dragging == drag.dragging && mark == drag.drop_mark {
        return false;
    }
    if let Some(active) = state.docs_drag.as_mut() {
        active.dragging = dragging;
        active.drop_mark = mark;
    }
    true
}

/// 落点实时反显：合法文件夹行高亮对应文件夹，回根层且在空白处显示 `Root` 提示。
fn docs_drop_mark(state: &AppState, drag: &DocsDrag, hit: DocsDropHit) -> DocsDropMark {
    let Ok(target) = docs_drop_container(state, drag, hit) else {
        return DocsDropMark::None;
    };
    let Some(folder_id) = target else {
        return match hit {
            DocsDropHit::Row(row) => DocsDropMark::Row(row),
            DocsDropHit::Root => DocsDropMark::Root,
            DocsDropHit::Outside => DocsDropMark::None,
        };
    };
    state
        .docs_panel
        .row_of_folder(folder_id)
        .map_or(DocsDropMark::None, DocsDropMark::Row)
}

/// 松开：未拖动走单击/双击；拖动则校验目标容器并入队移动效应或弹拒绝 Toast。
pub fn finish_docs_drag(state: &mut AppState, hit: DocsDropHit) -> bool {
    state.drag_autoscroll = None;
    let Some(drag) = state.docs_drag.take() else {
        return false;
    };
    state.docs_hover = None;
    if !drag.dragging {
        if docs_row_double_click(state, drag.source, drag.pressed_at) {
            return open_docs_row(state, drag.from_row);
        }
        return click_docs_row(state, drag.from_row);
    }
    if hit == DocsDropHit::Outside {
        return false;
    }
    match docs_drop_container(state, &drag, hit) {
        Ok(target) => {
            let effect = match drag.source {
                DocsDragSource::Item(id) => DocsEffect::MoveDoc {
                    id,
                    folder_id: target,
                },
                DocsDragSource::Folder(id) => DocsEffect::MoveFolder {
                    id,
                    parent_id: target,
                },
            };
            state.effects.push(Effect::Docs(effect));
            true
        }
        Err(DocsMoveReject::Noop) => false,
        Err(reason) => {
            show_reject_toast(state, reason);
            true
        }
    }
}

/// 解析落点对应的目标文件夹（`None` 为根层）；非法落点返回拒绝原因。
pub fn docs_drop_container(
    state: &AppState,
    drag: &DocsDrag,
    hit: DocsDropHit,
) -> Result<Option<i64>, DocsMoveReject> {
    let target = match hit {
        DocsDropHit::Outside => return Err(DocsMoveReject::Noop),
        DocsDropHit::Root => None,
        DocsDropHit::Row(row) => {
            let Some(row_data) = state.docs_panel.rows().get(row).copied() else {
                return Err(DocsMoveReject::Noop);
            };
            match row_data.kind {
                DocsRowKind::Folder => state
                    .docs_panel
                    .tree
                    .folder_of_row(row_data)
                    .map(|folder| Some(folder.id))
                    .ok_or(DocsMoveReject::Noop)?,
                DocsRowKind::Item => state
                    .docs_panel
                    .tree
                    .item_of_row(row_data)
                    .map(|item| item.folder_id)
                    .ok_or(DocsMoveReject::Noop)?,
            }
        }
    };
    match drag.source {
        DocsDragSource::Item(id) => {
            let Some(item) = state.docs_panel.tree.item(id) else {
                return Err(DocsMoveReject::Noop);
            };
            if target == item.folder_id {
                return Err(DocsMoveReject::Noop);
            }
            Ok(target)
        }
        DocsDragSource::Folder(id) => {
            let Some(folder) = state.docs_panel.tree.folder(id) else {
                return Err(DocsMoveReject::Noop);
            };
            if target == folder.parent_id {
                return Err(DocsMoveReject::Noop);
            }
            let Some(target) = target else {
                return Ok(None);
            };
            if target == id {
                return Err(DocsMoveReject::Noop);
            }
            if state
                .docs_panel
                .tree
                .folders()
                .iter()
                .any(|sub| sub.parent_id == Some(id))
            {
                return Err(DocsMoveReject::Nested);
            }
            if folder.parent_id.is_some() {
                return Err(DocsMoveReject::Depth);
            }
            let Some(target_folder) = state.docs_panel.tree.folder(target) else {
                return Err(DocsMoveReject::Noop);
            };
            if target_folder.parent_id.is_some() {
                return Err(DocsMoveReject::Depth);
            }
            Ok(Some(target))
        }
    }
}

fn show_reject_toast(state: &mut AppState, reason: DocsMoveReject) {
    let message = match reason {
        DocsMoveReject::Depth => text::TOAST_PROMPT_MOVE_DEPTH,
        DocsMoveReject::Nested => text::TOAST_PROMPT_MOVE_NESTED,
        DocsMoveReject::Noop => return,
    };
    let anchor = Some(state.docs.id());
    crate::app::update::show_toast_at(
        state,
        anchor,
        Toast::new(ToastKind::Danger, message, anchor, Instant::now()),
    );
}

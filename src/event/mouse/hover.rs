//! 鼠标移动悬停：工作区/标签/Agents 高亮、tooltip、分割线指针形状与终端鼠标转发。

use std::collections::HashMap;
use std::time::Instant;

use crossterm::event::MouseEvent;
use ratatui::layout::Direction;

use crate::app::overlay::Overlay;
use crate::app::state::AppState;
use crate::app::update;
use crate::config::Config;
use crate::event::remote::PaneSession;
use crate::platform::PointerShape;
use crate::tiling::{self, PaneId};
use crate::ui;

use super::super::paste;
use super::super::session::Geometry;
use super::hit::{
    lx_block_panel_item_at, lx_mention_item_at, lx_pane_at, lx_paste_item_at, lx_refer_item_at,
    lx_slash_item_at, lx_toast_at, mention_item_at, pane_at, pane_boundary_draggable,
    pane_content_inner, panel_item_at, prompt_boundary_hit, slash_item_at,
};
use super::wheel::forward_pane_mouse_event;

/// 指针进入顶部浮动命令面板时，清除可能残留的下层折叠卡片、回到底部按钮与 tooltip 悬停。
fn clear_lx_under_panel_hover(state: &mut AppState, dirty: &mut bool) {
    if update::clear_tooltip(state) {
        *dirty = true;
    }
    for id in state.all_lx_pane_ids() {
        if update::hover_lx_jump_bottom(state, id, false) {
            *dirty = true;
        }
        if update::hover_lx_chat(state, id, None) {
            *dirty = true;
        }
    }
}

/// 设置鼠标指针形状；终端不支持时静默回退。
pub(crate) fn set_pointer_shape(shape: PointerShape) {
    if let Err(error) = crate::platform::set_pointer_shape(shape) {
        tracing::debug!(%error, "pointer shape write failed");
    }
}

/// 恢复默认鼠标指针形状。
pub(crate) fn reset_pointer_shape() {
    set_pointer_shape(PointerShape::Default);
}

/// 鼠标移动悬停事件处理。
pub(crate) fn handle_mouse_moved(
    mouse: &MouseEvent,
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    geometry: &Geometry,
    config: &Config,
    cache: &mut ui::RenderCache,
    dirty: &mut bool,
) {
    let Geometry {
        screen,
        rects,
        view,
    } = geometry;
    let hovering_toast = ui::toast::rect(state, view, rects, *screen, config)
        .is_some_and(|toast| toast.contains((mouse.column, mouse.row).into()));
    if update::set_toast_hover(state, hovering_toast) {
        *dirty = true;
    }
    // lx 窗格自己的 toast：在所有提前 return（模态浮层与二级面板）之前更新悬停状态，
    // 确保打开模态或移入 `/resume` 等面板时能及时解除冻结，且浮在二级面板之上的
    // lx toast 优先生效、不穿透触发底层二级面板悬停。
    let hovering_lx_toast = state
        .overlay
        .is_none()
        .then(|| lx_toast_at(rects, view, state, mouse.column, mouse.row))
        .flatten();
    let lx_toast_panes = state.all_lx_pane_ids();
    for pane in lx_toast_panes {
        let hovered = hovering_lx_toast.is_some_and(|(id, _)| id == pane);
        if update::set_lx_toast_hover(state, pane, hovered) {
            *dirty = true;
        }
    }
    // 浮层打开时悬停只服务菜单高亮，不触碰底层 hover 状态。
    if state.overlay.is_some() {
        if let Some(Overlay::Menu(menu)) = state.overlay.as_ref() {
            let layout = ui::overlay::menu_layout(state, *screen, menu);
            if let Some(index) = ui::widgets::menu::item_at(&layout, mouse.column, mouse.row) {
                if layout.scroll > 0 {
                    update::pin_menu_scroll(state, layout.scroll);
                }
                if update::set_menu_selection(state, index) {
                    *dirty = true;
                }
                // 若切换条目复位了 confirming 导致菜单宽度收缩，需重新校验收缩后的布局
                // 是否仍包含鼠标位置；若菜单已从指针下方缩走，立即清除悬停高亮。
                if let Some(Overlay::Menu(updated)) = state.overlay.as_ref() {
                    let updated_layout = ui::overlay::menu_layout(state, *screen, updated);
                    if ui::widgets::menu::item_at(&updated_layout, mouse.column, mouse.row)
                        .is_none()
                        && update::clear_menu_hover(state)
                    {
                        *dirty = true;
                    }
                }
            } else if !layout.area.contains((mouse.column, mouse.row).into())
                && update::clear_menu_hover(state)
            {
                *dirty = true;
            }
        }
        if let Some(Overlay::ReferencedFolderMenu(menu)) = state.overlay.as_ref() {
            // 悬停只铺悬停底色，不移动 `❯` 选中标记（对齐 prompt 树列表）；离开弹窗清空。
            let hover = ui::overlay::referenced_menu_row_at(*screen, menu, mouse.column, mouse.row);
            if update::hover_referenced_menu(state, hover) {
                *dirty = true;
            }
        }
        if let Some(Overlay::ReferencedFolderSearch(search)) = state.overlay.as_ref()
            && let Some(index) =
                ui::overlay::referenced_search_item_at(*screen, search, mouse.column, mouse.row)
            && update::set_referenced_search_selection(state, index)
        {
            *dirty = true;
        }
        if let Some(Overlay::Connect(panel)) = state.overlay.as_ref() {
            // 悬停只铺底色，不移动 `❯` 选中标记；离开行/边框时清空。
            let hover = ui::overlay::connect_row_at(*screen, panel, mouse.column, mouse.row);
            if update::hover_connect(state, hover) {
                *dirty = true;
            }
        }
        if let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref() {
            let now_ms = ui::main_content::lx::current_epoch_ms();
            let hit = ui::overlay::notice_hit_at(
                *screen,
                &state.openclaw_notices,
                dialog,
                now_ms,
                mouse.column,
                mouse.row,
            );
            if update::hover_openclaw_notice(state, hit.hovered_row(), hit.to_hover_action()) {
                *dirty = true;
            }
        }
        if let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref() {
            let now_ms = ui::main_content::lx::current_epoch_ms();
            let hit =
                ui::overlay::tasks_hit_at(*screen, state, dialog, now_ms, mouse.column, mouse.row);
            let (row, tab, scope) = match hit {
                ui::overlay::TasksModalHit::Row(idx) => (Some(idx), None, false),
                ui::overlay::TasksModalHit::Tab(tab) => (None, Some(tab), false),
                ui::overlay::TasksModalHit::ToggleScope => (None, None, true),
                _ => (None, None, false),
            };
            if update::hover_openclaw_tasks(state, row, tab, scope) {
                *dirty = true;
            }
        }
        if let Some(Overlay::HookReview(dialog)) = state.overlay.as_ref() {
            let hovered =
                ui::overlay::hook_review_button_at(*screen, dialog, mouse.column, mouse.row);
            if update::hover_hook_review(state, hovered) {
                *dirty = true;
            }
        }
        if let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref() {
            let hovered = ui::overlay::new_workspace_shell(*screen, dialog).and_then(|shell| {
                ui::overlay::new_workspace_tab_at(&shell, mouse.column, mouse.row)
            });
            if update::hover_new_workspace_tab(state, hovered) {
                *dirty = true;
            }
        }
        if update::set_prompt_tree_hover(state, None) {
            *dirty = true;
        }
        if update::set_docs_hover(state, None) {
            *dirty = true;
        }
        if update::set_todo_hover(state, None) {
            *dirty = true;
        }
        if update::set_todo_scope_hover(state, None) {
            *dirty = true;
        }
        if update::set_workspace_history_hover(state, None) {
            *dirty = true;
        }
        // 引用文件夹内容弹窗的边框按钮可提示；其余浮层与紧凑模式一律抑制 tooltip。
        let tooltip_target =
            if !view.compact && matches!(state.overlay, Some(Overlay::ReferencedFolderSearch(_))) {
                ui::tooltip::target_at(view, state, *screen, mouse.column, mouse.row)
            } else {
                None
            };
        if update::set_tooltip_target(state, tooltip_target, Instant::now()) {
            *dirty = true;
        }
        return;
    }
    // 侧栏工作区行与标签栏的悬停高亮先于浮层命中计算：指针离开条目区即清空。
    let workspace_hover = if state.sidebar_collapsed || state.workspace_drag.is_some() {
        None
    } else {
        ui::workspace_item_at(view, state, mouse.column, mouse.row)
    };
    let workspace_unopened_hover = if state.sidebar_collapsed || state.workspace_drag.is_some() {
        None
    } else {
        ui::workspace_unopened_at(view, state, mouse.column, mouse.row).map(|target| target.path)
    };
    let history_hover = if state.sidebar_collapsed || state.workspace_history.drag.is_some() {
        None
    } else {
        ui::workspace_history_row_at(view, state, mouse.column, mouse.row)
    };
    let tab_layout = ui::tab_bar::layout(view, state.active_workspace(), state.tab_scroll);
    let tab_hover = ui::tab_bar::tab_at(&tab_layout, mouse.column, mouse.row);
    let agent_hover = ui::agent_item_index_at(view, state, mouse.column, mouse.row);
    let mut item_hover_changed = update::set_workspace_hover(state, workspace_hover);
    item_hover_changed |= update::set_workspace_unopened_hover(state, workspace_unopened_hover);
    item_hover_changed |= update::set_workspace_history_hover(state, history_hover);
    item_hover_changed |= update::set_tab_hover(state, tab_hover);
    item_hover_changed |= update::set_agent_hover(state, agent_hover);
    if item_hover_changed {
        *dirty = true;
    }
    if super::docs::handle_docs_hover(mouse, state, view, hovering_toast, dirty) {
        return;
    }
    if let Some(index) = paste::paste_item_at(state, view, mouse.column, mouse.row) {
        if update::hover_paste(state, index) {
            *dirty = true;
        }
        if update::clear_tooltip(state) {
            *dirty = true;
        }
        return;
    }
    if let Some(index) = paste::refer_item_at(state, view, mouse.column, mouse.row) {
        if update::hover_refer(state, index) {
            *dirty = true;
        }
        if update::clear_tooltip(state) {
            *dirty = true;
        }
        return;
    }
    if let Some(index) = mention_item_at(state, view, mouse.column, mouse.row) {
        if update::hover_mention(state, index) {
            *dirty = true;
        }
        if update::clear_tooltip(state) {
            *dirty = true;
        }
        return;
    }
    if hovering_lx_toast.is_none() {
        if let Some((pane, index)) =
            super::hit::lx_approval_item_at(state, rects, view, mouse.column, mouse.row)
        {
            if update::hover_lx_approval(state, pane, index) {
                *dirty = true;
            }
            clear_lx_under_panel_hover(state, dirty);
            return;
        }
        if let Some((pane, inner)) = lx_pane_at(state, rects, view, mouse.column, mouse.row)
            && state.pane_anywhere(pane).is_some_and(|target| {
                ui::main_content::lx::approval_visible(&target.lx)
                    && ui::main_content::lx::approval_layout(inner, &target.lx).is_some_and(
                        |layout| layout.rect.contains((mouse.column, mouse.row).into()),
                    )
            })
        {
            clear_lx_under_panel_hover(state, dirty);
            return;
        }
        if let Some((pane, index)) = lx_paste_item_at(state, rects, view, mouse.column, mouse.row) {
            if update::hover_lx_paste(state, pane, index) {
                *dirty = true;
            }
            clear_lx_under_panel_hover(state, dirty);
            return;
        }
        if let Some((pane, index)) = lx_mention_item_at(state, rects, view, mouse.column, mouse.row)
        {
            if update::hover_lx_mention(state, pane, index) {
                *dirty = true;
            }
            clear_lx_under_panel_hover(state, dirty);
            return;
        }
        if let Some((pane, index)) = lx_refer_item_at(state, rects, view, mouse.column, mouse.row) {
            if update::hover_lx_refer(state, pane, index) {
                *dirty = true;
            }
            clear_lx_under_panel_hover(state, dirty);
            return;
        }
        if let Some((pane, index)) = lx_slash_item_at(state, rects, view, mouse.column, mouse.row) {
            if update::hover_lx_slash(state, pane, index) {
                *dirty = true;
            }
            clear_lx_under_panel_hover(state, dirty);
            return;
        }
        if let Some((pane, index)) =
            lx_block_panel_item_at(state, rects, view, mouse.column, mouse.row)
        {
            if update::hover_lx_panel(state, pane, index) {
                *dirty = true;
            }
            clear_lx_under_panel_hover(state, dirty);
            return;
        }
        if let Some((pane, inner)) = lx_pane_at(state, rects, view, mouse.column, mouse.row)
            && state.pane_anywhere(pane).is_some_and(|target| {
                ui::main_content::lx::command_panel_contains(
                    inner,
                    &target.lx,
                    mouse.column,
                    mouse.row,
                )
            })
        {
            clear_lx_under_panel_hover(state, dirty);
            return;
        }
    }
    if let Some(index) = slash_item_at(state, view, mouse.column, mouse.row) {
        if update::hover_slash(state, index) {
            *dirty = true;
        }
        if update::clear_tooltip(state) {
            *dirty = true;
        }
        return;
    }
    if let Some(index) = panel_item_at(state, view, mouse.column, mouse.row) {
        if update::hover_panel(state, index) {
            *dirty = true;
        }
        if update::clear_tooltip(state) {
            *dirty = true;
        }
        return;
    }
    // 指针停在任意一条 lx 提示上时，都不触发它下面那些控件的悬停反馈。
    let hovering_toast = hovering_toast || hovering_lx_toast.is_some();
    let lx_rects = super::hit::lx_rects(state, rects, view);
    // lx 输入框上方「回到底部」按钮悬停高亮：不在按钮上即清空（含离开窗格）。
    let jump_hover = if hovering_toast {
        None
    } else {
        ui::main_content::lx::chat_bar::jump_bottom_hit(&lx_rects, state, mouse.column, mouse.row)
    };
    for (id, _) in &lx_rects {
        if update::hover_lx_jump_bottom(state, *id, jump_hover == Some(*id)) {
            *dirty = true;
        }
    }
    // lx 聊天卡片悬停：折叠内容提亮 / 思考块恢复品红。悬停状态归窗格所有——
    // 指针下的那个 lx 窗格拿到目标，其余窗格一律清空，否则上一张卡片会一直亮着。
    let pointer = lx_pane_at(state, rects, view, mouse.column, mouse.row).filter(|(pane, _)| {
        state
            .pane_anywhere(*pane)
            .is_some_and(|target| target.lx.task.is_none())
    });
    let card_hover = pointer.and_then(|(pane, inner)| {
        let target = state.pane_anywhere(pane)?;
        let inner = pane_content_inner(state, view, pane, inner);
        ui::main_content::lx::fold_target_at(
            inner,
            &target.lx,
            mouse.column,
            mouse.row,
            cache.pane(pane),
        )
    });
    let pointer_pane = pointer.map(|(pane, _)| pane);
    for (id, _) in &lx_rects {
        let hover = card_hover.clone().filter(|_| Some(*id) == pointer_pane);
        if update::hover_lx_chat(state, *id, hover) {
            *dirty = true;
        }
    }
    // 容器 tab 悬停：仅在未折叠（或紧凑模式全屏右栏可见）且指针不在 toast 上时生效；离开即清空。
    let right_tab_hover = if hovering_toast || (state.prompt_collapsed && !view.compact) {
        None
    } else {
        ui::right_panel::tab_at_scrolled(
            view.right_panel,
            state.right_tab,
            state.right_tab_scroll,
            mouse.column,
            mouse.row,
        )
    };
    if update::set_right_tab_hover(state, right_tab_hover) {
        *dirty = true;
    }
    // Todo 行悬停：仅在 Todo 面板可见时计算；指针离开或切入列表管理视图即清空。
    let todo_panel_visible = (view.compact || !state.prompt_collapsed)
        && view.right_panel.width > 0
        && state.right_tab == crate::app::state::RightTab::Todo
        && state.todo.view_mode() == crate::app::state::todo::TodoViewMode::Items
        && state.todo_drag.is_none()
        && !hovering_toast;
    // `/` 类型面板优先于底层列表行：指针停在其候选行上时只高亮候选；面板空白/空态也吞掉悬停。
    let over_type_panel = todo_panel_visible
        && ui::right_panel::todo::todo_type_panel_rect(view.right_panel, state)
            .is_some_and(|rect| rect.contains((mouse.column, mouse.row).into()));
    let type_hover = if over_type_panel {
        ui::right_panel::todo::todo_type_panel_row_at(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        )
    } else {
        None
    };
    if update::set_todo_type_hover(state, type_hover) {
        *dirty = true;
    }
    let todo_hover = if !todo_panel_visible || over_type_panel {
        None
    } else {
        // `row_at` 给的是**显示**下标；悬停状态与渲染层都用列表下标比较，
        // 必须在这里换算一次，否则幽灵行打开时悬停会高亮到下一行。
        ui::right_panel::todo::row_at(view.right_panel, state, mouse.column, mouse.row)
            .and_then(|display| ui::right_panel::todo::list_index(state, display))
    };
    if update::set_todo_hover(state, todo_hover) {
        *dirty = true;
    }
    let todo_scope_hover = if hovering_toast
        || (state.prompt_collapsed && !view.compact)
        || view.right_panel.width == 0
        || state.right_tab != crate::app::state::RightTab::Todo
        || state.todo.view_mode() != crate::app::state::todo::TodoViewMode::ScopeList
    {
        None
    } else {
        ui::right_panel::todo::scope_list::row_at(view.right_panel, state, mouse.column, mouse.row)
    };
    if update::set_todo_scope_hover(state, todo_scope_hover) {
        *dirty = true;
    }
    super::files::handle_files_hover(
        state,
        view.right_panel,
        hovering_toast,
        view.compact,
        mouse.column,
        mouse.row,
        dirty,
    );
    // 提示词树/页列表悬停：仅树视图或页视图且在文本区内；指针离开即清空。
    let prompt_main = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    let tree_hover =
        if hovering_toast || state.prompt_drag.is_some() || !update::prompt_panel_active(state) {
            None
        } else if update::prompt_tree_mode(state) {
            ui::right_panel::prompt::tree::row_at(
                prompt_main,
                &state.prompt_owner().prompt_panel,
                mouse.column,
                mouse.row,
            )
        } else if update::prompt_pages_mode(state) {
            ui::right_panel::prompt::pages::page_row_at(
                prompt_main,
                &state.prompt_owner().prompt_panel,
                mouse.column,
                mouse.row,
            )
        } else {
            None
        };
    if update::set_prompt_tree_hover(state, tree_hover) {
        *dirty = true;
    }
    // 最近页面抽屉条目悬停：两行同时高亮；指针离开即清空。
    let recent_hover = if hovering_toast || state.prompt_drag.is_some() {
        None
    } else {
        ui::right_panel::prompt::frame::prompt_recent_row_at(
            view.right_panel,
            state,
            mouse.column,
            mouse.row,
        )
    };
    if update::set_prompt_recent_hover(state, recent_hover) {
        *dirty = true;
    }
    // 按钮 tooltip：紧凑模式、拖拽排序/列表拖拽或指针在 toast 上时不触发；目标变化重置显示计时。
    let tooltip_target = if view.compact
        || hovering_toast
        || state.workspace_drag.is_some()
        || state.workspace_history.drag.is_some()
        || state.prompt_drag.is_some()
        || state.docs_drag.is_some()
        || state.todo_drag.is_some()
    {
        None
    } else {
        ui::tooltip::target_at(view, state, *screen, mouse.column, mouse.row)
    };
    if update::set_tooltip_target(state, tooltip_target, Instant::now()) {
        *dirty = true;
    }
    let boundary = tiling::resize_boundary_at(rects, mouse.column, mouse.row);
    // 紧凑模式没有可见的桌面分割线/交换按钮：不显示拖拽指针，也不建立 hover 状态。
    let left_panel_hover = !view.compact
        && !hovering_toast
        && ui::left_panel_boundary_at(view, mouse.column, mouse.row);
    // 交换按钮是控件：悬停它不视为分割线悬停（不高亮、不显示拖拽指针）。
    let swap_hover =
        !view.compact && !hovering_toast && ui::swap_button_at(view, mouse.column, mouse.row);
    let prompt_hover = !view.compact
        && !hovering_toast
        && !left_panel_hover
        && !swap_hover
        && boundary.is_some_and(|hit| prompt_boundary_hit(state, hit));
    let pane_hover = if hovering_toast || left_panel_hover || prompt_hover || swap_hover {
        None
    } else {
        boundary.filter(|hit| pane_boundary_draggable(state, *hit))
    };
    let mut hover_changed = update::set_sidebar_hover(state, left_panel_hover);
    hover_changed |= update::set_prompt_hover(state, prompt_hover);
    hover_changed |= update::set_pane_hover(state, pane_hover);
    if hover_changed {
        let shape = if left_panel_hover || prompt_hover {
            PointerShape::EwResize
        } else {
            match pane_hover.map(|hit| hit.direction) {
                Some(Direction::Horizontal) => PointerShape::EwResize,
                Some(Direction::Vertical) => PointerShape::NsResize,
                None => PointerShape::Default,
            }
        };
        set_pointer_shape(shape);
        *dirty = true;
    }
    if let Some((pane, inner)) = pane_at(state, rects, mouse.column, mouse.row) {
        forward_pane_mouse_event(state, sessions, pane, inner, mouse);
    }
}

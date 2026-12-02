//! Docs 树行、空白区与编辑区的右键菜单及重命名浮层入口。

use crate::app::overlay::{
    Menu, MenuCommand, Overlay, OverlayTarget, Rename, RenameTarget, TextInput,
};
use crate::app::state::AppState;

/// Docs 文档行右键菜单：`Edit` / `Rename` / `Copy content` / `Delete`（行内二次确认）。
pub fn open_docs_item_menu(state: &mut AppState, item_id: i64, anchor: (u16, u16)) {
    if state.docs_panel.tree.item(item_id).is_none() {
        return;
    }
    state.docs_drag = None;
    state.docs_scroll_drag = None;
    state.docs_search_drag = false;
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::DocsItem { item_id },
        commands: vec![
            MenuCommand::EditDoc,
            MenuCommand::RenameDoc,
            MenuCommand::CopyDocContent,
            MenuCommand::DeleteDoc,
        ],
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// Docs 文件夹行右键菜单：根层与第 2 层含 `New subfolder`，第 3 层仅 `New doc` / `Rename` / `Delete`。
pub fn open_docs_folder_menu(state: &mut AppState, folder_id: i64, anchor: (u16, u16)) {
    if state.docs_panel.tree.folder(folder_id).is_none() {
        return;
    }
    state.docs_drag = None;
    state.docs_scroll_drag = None;
    state.docs_search_drag = false;
    let mut commands = vec![MenuCommand::NewDoc];
    if state.docs_panel.tree.can_create_subfolder(folder_id) {
        commands.push(MenuCommand::NewDocSubFolder);
    }
    commands.push(MenuCommand::RenameDocFolder);
    commands.push(MenuCommand::DeleteDocFolder);
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::DocsFolder { folder_id },
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// Docs 树空白区域右键菜单：`New doc` / `New folder`。
pub fn open_docs_tree_menu(state: &mut AppState, anchor: (u16, u16)) {
    state.docs_drag = None;
    state.docs_scroll_drag = None;
    state.docs_search_drag = false;
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::DocsTree,
        commands: vec![MenuCommand::NewDoc, MenuCommand::NewDocFolder],
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// Docs 编辑区正文右键菜单：`Select All` / `Copy content` / `Rename` / `Delete`。
pub fn open_docs_editor_menu(state: &mut AppState, anchor: (u16, u16)) {
    let Some(item_id) = state.docs_panel.editing else {
        return;
    };
    state.drag_autoscroll = None;
    state.selection_autoscroll = None;
    state.docs_drag = None;
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::DocsEditor { item_id },
        commands: vec![
            MenuCommand::DocsSelectAll,
            MenuCommand::CopyDocContent,
            MenuCommand::RenameDoc,
            MenuCommand::DeleteDoc,
        ],
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开 Docs 文件夹/文档重命名弹窗，预填当前名称。
pub fn open_docs_rename(state: &mut AppState, target: RenameTarget) {
    let current = match target {
        RenameTarget::DocsFolder { folder_id } => state
            .docs_panel
            .tree
            .folder(folder_id)
            .map(|folder| folder.name.clone()),
        RenameTarget::DocsItem { item_id } => state
            .docs_panel
            .tree
            .item(item_id)
            .map(|item| item.name.clone()),
        _ => None,
    };
    let Some(name) = current else {
        return;
    };
    state.overlay = Some(Overlay::Rename(Rename {
        target,
        input: TextInput::new(name),
    }));
}

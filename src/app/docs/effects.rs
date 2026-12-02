//! Docs 面板异步/持久化效应定义（经 `Effect::Docs(DocsEffect)` 路由至 `db::service::docs`）。

use crate::tiling::PaneId;

/// Docs 持久化效应。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocsEffect {
    CreateFolder {
        parent_id: Option<i64>,
        name: String,
    },
    RenameFolder {
        id: i64,
        name: String,
    },
    DeleteFolder {
        id: i64,
    },
    MoveFolder {
        id: i64,
        parent_id: Option<i64>,
    },
    CreateDoc {
        folder_id: Option<i64>,
        name: String,
        open: bool,
    },
    RenameDoc {
        id: i64,
        name: String,
    },
    DeleteDoc {
        id: i64,
    },
    MoveDoc {
        id: i64,
        folder_id: Option<i64>,
    },
    SaveContent {
        id: i64,
        content: String,
        editor: PaneId,
        revision: u64,
    },
}

//! 全局 Docs 面板纯数据模型：3 层文件夹树、单正文文档条目、视图状态与持久效应。

pub mod effects;
pub mod panel;
pub mod tree;

pub use effects::DocsEffect;
pub use panel::{DocsEditorStash, DocsMode, DocsPanel};
pub use tree::{DocsDropHit, DocsFolder, DocsItem, DocsRow, DocsRowKind, DocsTree};

#[cfg(test)]
mod tests;

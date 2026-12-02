//! 全局 Docs 面板状态：树视图/编辑视图切换、搜索过滤、保存防抖与历史暂存。

use crate::app::overlay::TextInput;
use crate::app::prompt::PromptHistory;

use super::tree::{DocsFolder, DocsRow, DocsRowKind, DocsTree};

/// Docs 面板视图模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DocsMode {
    /// 默认落点：树状目录管理器。
    #[default]
    Tree,
    /// 编辑视图：编辑绑定文档正文。
    Editor,
}

/// 离开编辑视图时的编辑历史暂存：绑定文档与完整历史。
#[derive(Debug)]
pub struct DocsEditorStash {
    pub doc_id: i64,
    pub history: PromptHistory,
}

/// 全局 Docs 面板状态。
#[derive(Debug)]
pub struct DocsPanel {
    pub tree: DocsTree,
    pub loaded: bool,
    pub mode: DocsMode,
    pub selected: usize,
    pub editing: Option<i64>,
    pub scroll: usize,
    /// 进入树视图前的绑定文档 id（用户未改过树选中时点 `[/]` 原样返回）。
    pub tree_return: Option<i64>,
    pub tree_selection_touched: bool,
    pub search: TextInput,
    /// 尚未收到 DB 确认的在途保存文档 id 集合（防止重载覆盖本地脏正文）。
    pending_saves: Vec<i64>,
    /// 离开编辑视图时暂存的撤销/重做历史，回到同一文档时无损恢复。
    editor_stash: Option<DocsEditorStash>,
}

impl Default for DocsPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl DocsPanel {
    /// 空面板：默认落在 `DocsMode::Tree`。
    pub fn new() -> Self {
        Self {
            tree: DocsTree::new(),
            loaded: false,
            mode: DocsMode::Tree,
            selected: 0,
            editing: None,
            scroll: 0,
            tree_return: None,
            tree_selection_touched: false,
            search: TextInput::new(""),
            pending_saves: Vec::new(),
            editor_stash: None,
        }
    }

    /// 标记文档正文已写入内存、等待数据库确认。
    pub fn mark_pending(&mut self, doc_id: i64) {
        if !self.pending_saves.contains(&doc_id) {
            self.pending_saves.push(doc_id);
        }
    }

    /// 清除文档的待确认标记（保存成功或文档已被删除）。
    pub fn clear_pending(&mut self, doc_id: i64) {
        self.pending_saves.retain(|id| *id != doc_id);
    }

    /// 文档是否有未确认的保存。
    pub fn is_pending(&self, doc_id: i64) -> bool {
        self.pending_saves.contains(&doc_id)
    }

    /// 待确认文档 id 列表（重载合并与清理用）。
    pub fn pending_saves(&self) -> &[i64] {
        &self.pending_saves
    }

    /// 仅保留仍有效的待确认标记。
    pub fn retain_pending(&mut self, keep: &[i64]) {
        self.pending_saves.retain(|id| keep.contains(id));
    }

    /// 清除全部待确认标记。
    pub fn clear_pending_saves(&mut self) {
        self.pending_saves.clear();
    }

    /// 进入树视图：记录当前编辑绑定并复位"用户改过选中"标记。
    pub fn enter_tree_view(&mut self) {
        self.tree_return = self.editing;
        self.tree_selection_touched = false;
    }

    /// 暂存离开编辑视图时的完整历史状态。
    pub fn stash_editor(&mut self, doc_id: i64, history: PromptHistory) {
        self.editor_stash = Some(DocsEditorStash { doc_id, history });
    }

    /// 编辑状态暂存（只读）。
    pub fn editor_stash(&self) -> Option<&DocsEditorStash> {
        self.editor_stash.as_ref()
    }

    /// 取走编辑状态暂存。
    pub fn take_editor_stash(&mut self) -> Option<DocsEditorStash> {
        self.editor_stash.take()
    }

    /// 丢弃编辑状态暂存。
    pub fn clear_editor_stash(&mut self) {
        self.editor_stash = None;
    }

    /// 记录用户显式改过树选中。
    pub fn mark_tree_selection(&mut self) {
        self.tree_selection_touched = true;
    }

    /// 本次树视图中用户是否显式改过选中。
    pub fn tree_selection_touched(&self) -> bool {
        self.tree_selection_touched
    }

    /// 返回编辑视图的恢复目标：暂存绑定仍存在时返回该文档 id。
    pub fn tree_restore_target(&self) -> Option<i64> {
        self.tree_return.filter(|id| self.tree.item(*id).is_some())
    }

    /// 可见行（支持大小写不敏感子串过滤）；过滤时忽略折叠状态，命中文件夹展示整棵子树，
    /// 命中文档展示完整祖先链。
    pub fn rows(&self) -> Vec<DocsRow> {
        let query = self.search.text().trim().to_lowercase();
        if query.is_empty() {
            return self.tree.rows();
        }
        let folders = self.tree.folders();
        let items = self.tree.items();
        let mut rows = Vec::new();
        for (index, folder) in folders.iter().enumerate() {
            if folder.parent_id.is_some() {
                continue;
            }
            let full = name_matches(&folder.name, &query);
            let sub_visible = |sub: &DocsFolder| {
                full || name_matches(&sub.name, &query)
                    || items.iter().any(|item| {
                        item.folder_id == Some(sub.id) && name_matches(&item.name, &query)
                    })
            };
            let any_child = folders
                .iter()
                .any(|sub| sub.parent_id == Some(folder.id) && sub_visible(sub))
                || items.iter().any(|item| {
                    item.folder_id == Some(folder.id) && name_matches(&item.name, &query)
                });
            if !(full || any_child) {
                continue;
            }
            rows.push(DocsRow {
                kind: DocsRowKind::Folder,
                index,
                depth: 0,
            });
            for (sub_index, sub) in folders.iter().enumerate() {
                if sub.parent_id != Some(folder.id) {
                    continue;
                }
                let sub_full = full || name_matches(&sub.name, &query);
                let child_items: Vec<usize> = items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        item.folder_id == Some(sub.id)
                            && (sub_full || name_matches(&item.name, &query))
                    })
                    .map(|(item_index, _)| item_index)
                    .collect();
                if !sub_full && child_items.is_empty() {
                    continue;
                }
                rows.push(DocsRow {
                    kind: DocsRowKind::Folder,
                    index: sub_index,
                    depth: 1,
                });
                for item_index in child_items {
                    rows.push(DocsRow {
                        kind: DocsRowKind::Item,
                        index: item_index,
                        depth: 2,
                    });
                }
            }
            for (item_index, item) in items.iter().enumerate() {
                if item.folder_id == Some(folder.id) && (full || name_matches(&item.name, &query)) {
                    rows.push(DocsRow {
                        kind: DocsRowKind::Item,
                        index: item_index,
                        depth: 1,
                    });
                }
            }
        }
        for (item_index, item) in items.iter().enumerate() {
            if item.folder_id.is_none() && name_matches(&item.name, &query) {
                rows.push(DocsRow {
                    kind: DocsRowKind::Item,
                    index: item_index,
                    depth: 0,
                });
            }
        }
        rows
    }

    /// 查找指定文档在当前可见行中的下标。
    pub fn row_of_item(&self, item_id: i64) -> Option<usize> {
        self.rows().iter().position(|row| {
            self.tree
                .item_of_row(*row)
                .is_some_and(|item| item.id == item_id)
        })
    }

    /// 查找指定文件夹在当前可见行中的下标。
    pub fn row_of_folder(&self, folder_id: i64) -> Option<usize> {
        self.rows().iter().position(|row| {
            self.tree
                .folder_of_row(*row)
                .is_some_and(|folder| folder.id == folder_id)
        })
    }

    /// 将选中下标钳制到当前可见行范围内。
    pub fn clamp_selection(&mut self) {
        let len = self.rows().len();
        if len == 0 {
            self.selected = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }
}

fn name_matches(name: &str, lower_query: &str) -> bool {
    name.to_lowercase().contains(lower_query)
}

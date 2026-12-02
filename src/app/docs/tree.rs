//! Docs 树模型：2 层文件夹嵌套 + 单正文文档条目，纯内存结构。

use crate::db::{DocFolderRecord, DocRecord};

/// Docs 文件夹：`parent_id` 指向根层文件夹（`Some` 时为第 2 层）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocsFolder {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
    pub collapsed: bool,
}

/// Docs 文档条目（单正文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocsItem {
    pub id: i64,
    pub folder_id: Option<i64>,
    pub name: String,
    pub content: String,
    pub updated_at: i64,
}

/// 树列表中的一行种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocsRowKind {
    Folder,
    Item,
}

/// 一行可见节点：种类、对应集合下标与缩进深度（0 根层、1 一级文件夹内、2 二级文件夹内）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocsRow {
    pub kind: DocsRowKind,
    pub index: usize,
    pub depth: u8,
}

/// 树视图上的拖拽指针落点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocsDropHit {
    Row(usize),
    Root,
    Outside,
}

/// 全局 Docs 树：文件夹与文档条目的扁平存储。
#[derive(Debug, Default, Clone)]
pub struct DocsTree {
    folders: Vec<DocsFolder>,
    items: Vec<DocsItem>,
}

impl DocsTree {
    /// 空树。
    pub fn new() -> Self {
        Self::default()
    }

    /// 用 DB 记录整体替换；同 id 文件夹保留折叠状态，列表按 `id ASC` 排序保证稳定。
    pub fn replace(&mut self, folders: Vec<DocsFolder>, mut items: Vec<DocsItem>) {
        let collapsed: Vec<(i64, bool)> = self
            .folders
            .iter()
            .map(|folder| (folder.id, folder.collapsed))
            .collect();
        let mut folders = folders;
        for folder in &mut folders {
            folder.collapsed = collapsed
                .iter()
                .find(|(id, _)| *id == folder.id)
                .is_some_and(|(_, collapsed)| *collapsed);
        }
        folders.sort_by_key(|folder| folder.id);
        items.sort_by_key(|item| item.id);
        self.folders = folders;
        self.items = items;
    }

    /// 全部文件夹。
    pub fn folders(&self) -> &[DocsFolder] {
        &self.folders
    }

    /// 全部文档条目。
    pub fn items(&self) -> &[DocsItem] {
        &self.items
    }

    /// 按 id 取文件夹。
    pub fn folder(&self, id: i64) -> Option<&DocsFolder> {
        self.folders.iter().find(|folder| folder.id == id)
    }

    /// 按 id 取文件夹（可变）。
    pub fn folder_mut(&mut self, id: i64) -> Option<&mut DocsFolder> {
        self.folders.iter_mut().find(|folder| folder.id == id)
    }

    /// 按 id 取文档条目。
    pub fn item(&self, id: i64) -> Option<&DocsItem> {
        self.items.iter().find(|item| item.id == id)
    }

    /// 按 id 取文档条目（可变）。
    pub fn item_mut(&mut self, id: i64) -> Option<&mut DocsItem> {
        self.items.iter_mut().find(|item| item.id == id)
    }

    /// 文件夹深度：根层 0、子层 1；不存在为 None。
    pub fn folder_depth(&self, id: i64) -> Option<usize> {
        let folder = self.folder(id)?;
        Some(usize::from(folder.parent_id.is_some()))
    }

    /// 是否可在该文件夹下新建子文件夹（仅根层文件夹允许）。
    pub fn can_create_subfolder(&self, id: i64) -> bool {
        self.folder_depth(id) == Some(0)
    }

    /// 切换文件夹折叠状态；不存在时 no-op。
    pub fn toggle_folder(&mut self, id: i64) {
        if let Some(folder) = self.folder_mut(id) {
            folder.collapsed = !folder.collapsed;
        }
    }

    /// 可见行：根层文件夹（含展开内容的子树）在前，根层文档在后；
    /// 文件夹内子文件夹在前、文档在后，折叠的文件夹隐藏后代。
    pub fn rows(&self) -> Vec<DocsRow> {
        let mut rows = Vec::new();
        for (index, folder) in self.folders.iter().enumerate() {
            if folder.parent_id.is_some() {
                continue;
            }
            rows.push(DocsRow {
                kind: DocsRowKind::Folder,
                index,
                depth: 0,
            });
            if folder.collapsed {
                continue;
            }
            self.push_children(&mut rows, folder.id);
        }
        for (index, item) in self.items.iter().enumerate() {
            if item.folder_id.is_none() {
                rows.push(DocsRow {
                    kind: DocsRowKind::Item,
                    index,
                    depth: 0,
                });
            }
        }
        rows
    }

    /// 展开的根层文件夹：先子文件夹（含其文档），再直属文档。
    fn push_children(&self, rows: &mut Vec<DocsRow>, parent: i64) {
        for (index, folder) in self.folders.iter().enumerate() {
            if folder.parent_id != Some(parent) {
                continue;
            }
            rows.push(DocsRow {
                kind: DocsRowKind::Folder,
                index,
                depth: 1,
            });
            if folder.collapsed {
                continue;
            }
            for (item_index, item) in self.items.iter().enumerate() {
                if item.folder_id == Some(folder.id) {
                    rows.push(DocsRow {
                        kind: DocsRowKind::Item,
                        index: item_index,
                        depth: 2,
                    });
                }
            }
        }
        for (index, item) in self.items.iter().enumerate() {
            if item.folder_id == Some(parent) {
                rows.push(DocsRow {
                    kind: DocsRowKind::Item,
                    index,
                    depth: 1,
                });
            }
        }
    }

    /// 按可见行取文件夹。
    pub fn folder_of_row(&self, row: DocsRow) -> Option<&DocsFolder> {
        (row.kind == DocsRowKind::Folder)
            .then(|| self.folders.get(row.index))
            .flatten()
    }

    /// 按可见行取文档条目。
    pub fn item_of_row(&self, row: DocsRow) -> Option<&DocsItem> {
        (row.kind == DocsRowKind::Item)
            .then(|| self.items.get(row.index))
            .flatten()
    }
}

impl From<DocFolderRecord> for DocsFolder {
    fn from(record: DocFolderRecord) -> Self {
        Self {
            id: record.id,
            parent_id: record.parent_id,
            name: record.name,
            collapsed: false,
        }
    }
}

impl From<DocRecord> for DocsItem {
    fn from(record: DocRecord) -> Self {
        Self {
            id: record.id,
            folder_id: record.folder_id,
            name: record.name,
            content: record.content,
            updated_at: record.updated_at,
        }
    }
}

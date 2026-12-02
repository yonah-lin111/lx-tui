//! Docs 树模型：3 层文件夹嵌套 + 单正文文档条目，纯内存结构。

use crate::db::{DocFolderRecord, DocRecord};

/// Docs 文件夹：`parent_id` 指向父文件夹（支持最多 3 层：深度 0/1/2）。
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

/// 一行可见节点：种类、对应集合下标与缩进深度（0 根层、1..=3 依次嵌套）。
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

    /// 文件夹深度：根层 0、二层 1、三层 2；不存在或异常成环返回 None。
    pub fn folder_depth(&self, id: i64) -> Option<usize> {
        let mut current = self.folder(id)?;
        let mut depth = 0usize;
        while let Some(parent_id) = current.parent_id {
            depth += 1;
            if depth > 16 {
                return None;
            }
            current = self.folder(parent_id)?;
        }
        Some(depth)
    }

    /// 文件夹子树高度：叶文件夹为 0，含一层子文件夹为 1，依此类推。
    pub fn folder_subtree_height(&self, id: i64) -> usize {
        self.subtree_height_bounded(id, 0)
    }

    fn subtree_height_bounded(&self, id: i64, guard: usize) -> usize {
        if guard > 16 {
            return 0;
        }
        let mut max_child = 0usize;
        for folder in &self.folders {
            if folder.parent_id == Some(id) {
                let h = 1 + self.subtree_height_bounded(folder.id, guard + 1);
                max_child = max_child.max(h);
            }
        }
        max_child
    }

    /// `candidate` 是否是 `ancestor` 自身或其后代文件夹。
    pub fn is_folder_descendant(&self, candidate: i64, ancestor: i64) -> bool {
        let mut current = Some(candidate);
        let mut hops = 0usize;
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            hops += 1;
            if hops > 16 {
                return false;
            }
            current = self.folder(id).and_then(|folder| folder.parent_id);
        }
        false
    }

    /// 是否可在该文件夹下新建子文件夹（根层与第 2 层允许，最多 3 层）。
    pub fn can_create_subfolder(&self, id: i64) -> bool {
        self.folder_depth(id).is_some_and(|depth| depth < 2)
    }

    /// 文档完整路径（如 `/a/b/c/xxx` 或根目录 `/xxx`）；文档不存在或祖先异常成环返回 None。
    pub fn doc_path(&self, item_id: i64) -> Option<String> {
        let item = self.item(item_id)?;
        let mut segments: Vec<&str> = Vec::new();
        let mut current = item.folder_id;
        let mut hops = 0usize;
        while let Some(folder_id) = current {
            let folder = self.folder(folder_id)?;
            segments.push(folder.name.as_str());
            hops += 1;
            if hops > 16 {
                return None;
            }
            current = folder.parent_id;
        }
        segments.reverse();
        let mut out = String::new();
        for seg in segments {
            out.push('/');
            out.push_str(seg);
        }
        out.push('/');
        out.push_str(&item.name);
        Some(out)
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
            self.push_children(&mut rows, folder.id, 1);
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

    /// 展开文件夹的子树：先递归子文件夹，再追加直属文档。
    fn push_children(&self, rows: &mut Vec<DocsRow>, parent: i64, depth: u8) {
        if depth > 4 {
            return;
        }
        for (index, folder) in self.folders.iter().enumerate() {
            if folder.parent_id != Some(parent) {
                continue;
            }
            rows.push(DocsRow {
                kind: DocsRowKind::Folder,
                index,
                depth,
            });
            if !folder.collapsed {
                self.push_children(rows, folder.id, depth + 1);
            }
        }
        for (index, item) in self.items.iter().enumerate() {
            if item.folder_id == Some(parent) {
                rows.push(DocsRow {
                    kind: DocsRowKind::Item,
                    index,
                    depth,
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

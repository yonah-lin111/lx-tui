//! v48 迁移 DDL：全局 Docs 文件夹与文档条目表。

/// v48：新增全局 `docs_folder` 与 `docs_item` 表及查询索引。
pub(in crate::db::migration) const SCHEMA_V48_DOCS: &str = r#"
CREATE TABLE IF NOT EXISTS docs_folder (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    parent_id  INTEGER REFERENCES docs_folder(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_docs_folder_parent
    ON docs_folder(parent_id, id);

CREATE TABLE IF NOT EXISTS docs_item (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    folder_id  INTEGER REFERENCES docs_folder(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    content    TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_docs_item_folder
    ON docs_item(folder_id, id);
"#;

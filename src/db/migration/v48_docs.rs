//! v48 迁移：新增全局 Docs 文件夹与文档条目表。

use super::schema::SCHEMA_V48_DOCS;
use super::{Database, Result, ensure_no_foreign_key_violation};

impl Database {
    /// v48：全局 Docs 文件夹与文档条目表（只增表，不触碰既有数据）。
    pub(super) fn migrate_v48_docs(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V48_DOCS)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 48)?;
        transaction.commit()?;
        Ok(())
    }
}

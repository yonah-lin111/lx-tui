//! 会话旁路产物（recap、model_switch、`/usage` 卡片）的同步持久化封装。

use std::path::Path;

use super::Persistence;

impl Persistence {
    /// 写入或覆盖一条消息回顾。
    pub fn commit_recap(
        &self,
        workspace: &Path,
        commit: &crate::db::chat::RecapCommit,
    ) -> crate::db::Result<crate::db::chat::MessageRecap> {
        let db = self.db.as_ref().ok_or(crate::db::DbError::Unavailable)?;
        db.commit_recap(workspace, commit)
    }

    /// 撤销最新一次模型切换。
    pub fn revert_model_switch(
        &self,
        workspace: &Path,
        session_id: &str,
        switch_id: &str,
        expected_revision: i64,
        operation_id: &str,
    ) -> crate::db::Result<Option<crate::db::chat::ModelSnapshot>> {
        let db = self.db.as_ref().ok_or(crate::db::DbError::Unavailable)?;
        db.revert_model_switch(
            workspace,
            session_id,
            switch_id,
            expected_revision,
            operation_id,
        )
    }

    /// 删除一条消息回顾。
    pub fn delete_recap(
        &self,
        workspace: &Path,
        session_id: &str,
        message_id: &str,
        expected_revision: i64,
        operation_id: &str,
    ) -> crate::db::Result<()> {
        let db = self.db.as_ref().ok_or(crate::db::DbError::Unavailable)?;
        db.delete_recap(
            workspace,
            session_id,
            message_id,
            expected_revision,
            operation_id,
        )
    }

    /// 聚合会话用量并写入或原地刷新 `/usage` 卡片。
    pub fn commit_usage_card(
        &self,
        workspace: &Path,
        commit: &crate::db::chat::UsageCardCommit,
    ) -> crate::db::Result<crate::db::chat::MessageUsageCard> {
        let db = self.db.as_ref().ok_or(crate::db::DbError::Unavailable)?;
        db.commit_usage_card(workspace, commit)
    }

    /// 删除一条 `/usage` 卡片并推进会话 revision。
    pub fn delete_usage_card(
        &self,
        workspace: &Path,
        session_id: &str,
        message_id: &str,
        expected_revision: i64,
        operation_id: &str,
    ) -> crate::db::Result<()> {
        let db = self.db.as_ref().ok_or(crate::db::DbError::Unavailable)?;
        db.delete_usage_card(
            workspace,
            session_id,
            message_id,
            expected_revision,
            operation_id,
        )
    }

    /// 删除一条 `You run command`（用户 `!cmd`）记录并推进会话 revision。
    pub fn delete_user_shell_message(
        &self,
        workspace: &Path,
        session_id: &str,
        message_id: &str,
        expected_revision: i64,
        operation_id: &str,
    ) -> crate::db::Result<()> {
        let db = self.db.as_ref().ok_or(crate::db::DbError::Unavailable)?;
        db.delete_user_shell_message(
            workspace,
            session_id,
            message_id,
            expected_revision,
            operation_id,
        )
    }

    /// 批量加载会话全部 `/usage` 卡片。
    pub fn load_usage_cards(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> crate::db::Result<Vec<crate::db::chat::MessageUsageCard>> {
        let db = self.db.as_ref().ok_or(crate::db::DbError::Unavailable)?;
        db.load_usage_cards(workspace, session_id)
    }
}

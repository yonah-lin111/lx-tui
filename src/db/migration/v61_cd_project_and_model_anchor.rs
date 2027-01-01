//! v61 迁移：一次增量迁移添加三列与非空锚点唯一索引：
//! - `agent_session.cd_project_cwd`：`/cd` 固定项目参照路径（与执行 cwd、工作区存储键解耦）；
//! - `agent_message.is_prompt_turn`：新主会话 user 消息的真人独立提示词标记（`NULL/0/1`）；
//! - `agent_model_switch.after_user_sequence`：模型更新绑定的宿主用户消息序号（`>= 0`）；
//! - `idx_model_switch_user_anchor`：同会话同一宿主用户消息至多一条锚定模型更新。
//!
//! 增量升级，不重建表、不关闭外键、不改写既有历史数据；旧行三列自然保持 `NULL`。

use super::{Database, Result, column_exists, ensure_no_foreign_key_violation};

impl Database {
    /// v61：为 `/cd` 项目起点与用户锚定模型更新幂等增加三列及唯一索引。
    pub(super) fn migrate_v61_cd_project_and_model_anchor(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_session", "cd_project_cwd")? {
            transaction
                .execute_batch("ALTER TABLE agent_session ADD COLUMN cd_project_cwd TEXT;")?;
        }
        if !column_exists(&transaction, "agent_message", "is_prompt_turn")? {
            transaction.execute_batch(
                "ALTER TABLE agent_message ADD COLUMN is_prompt_turn INTEGER \
                 CHECK (is_prompt_turn IS NULL OR is_prompt_turn IN (0, 1));",
            )?;
        }
        if !column_exists(&transaction, "agent_model_switch", "after_user_sequence")? {
            transaction.execute_batch(
                "ALTER TABLE agent_model_switch ADD COLUMN after_user_sequence INTEGER \
                 CHECK (after_user_sequence IS NULL OR after_user_sequence >= 0);",
            )?;
        }
        transaction.execute_batch(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_model_switch_user_anchor \
             ON agent_model_switch(session_id, after_user_sequence) \
             WHERE after_user_sequence IS NOT NULL;",
        )?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 61)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;

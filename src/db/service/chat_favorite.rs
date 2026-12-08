//! 会话收藏持久化服务封装（从 `db/service/chat.rs` 拆分，保持单文件 ≤ 1000 行）。

use std::path::Path;

use crate::db::chat::SessionFavoriteState;

use super::Persistence;

impl Persistence {
    /// 切换（`target == None`）或显式设置指定会话的收藏状态；不刷新 `updated_at_ms`。
    pub fn set_chat_session_favorite(
        &self,
        workspace: &Path,
        session_id: &str,
        target: Option<bool>,
    ) -> Option<SessionFavoriteState> {
        self.with_db(|db| db.set_session_favorite(workspace, session_id, target))
            .flatten()
    }

    /// 确保工作区在库中已登记（供 Daemon 无头执行引擎发起首轮前调用）。
    pub fn ensure_workspace_for_daemon(&self, workspace: &Path) -> bool {
        self.with_db(|db| db.ensure_workspace(workspace)).is_some()
    }
}

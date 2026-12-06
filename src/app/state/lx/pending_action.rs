//! 流式输出期间入队的待生效会话动作（按触发先后 FIFO 排布，与 `pending_steers` 独立）。
//!
//! 覆盖 `/model`（含 `Ctrl+T`）、`/permission`、`/usage`（含 `/cost`、`/stats`）与 `!cmd`（`UserShell`）。
//! 纯状态类型，供 `app::update::chat::pending_actions` 调度以及 `ui::main_content::lx::steer_strip` 只读渲染。

use std::path::PathBuf;

use crate::config::sandbox::SandboxMode;

use super::PendingModelSwitch;

/// 流式输出期间入队的待生效会话动作（FIFO 排布，与 `pending_steers` 完全独立）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingTurnAction {
    /// 待生效模型/思考等级切换（连续切换原位覆盖 `to_*`，保留最初 `from_*` 与排队位置）。
    Model(PendingModelSwitch),
    /// 待生效沙箱权限切换（连续切换原位覆盖 `to_mode`，保留最初 `from_mode` 与排队位置）。
    Permission {
        from_mode: SandboxMode,
        to_mode: SandboxMode,
    },
    /// 待执行会话用量快照（幂等去重，轮末 DB 落盘后生成完整 `◆ Usage` 卡片）。
    Usage,
    /// 待执行本地 Shell 命令（支持连续排多条，不去重；轮末串行执行）。
    Shell {
        /// 含 `!` 前缀的原始完整输入（用于 `Esc` 撤回回显输入框）。
        full_text: String,
        /// 去除前导 `!` 后的展示命令文本（单行化显示在 `steer_strip`，同时供轮末直接执行）。
        command: String,
        /// 入队时刻冻结的工作目录。
        cwd: PathBuf,
    },
}

impl PendingTurnAction {
    /// 返回模型切换负载引用（非 `Model` 变体为 `None`）。
    pub fn as_model(&self) -> Option<&PendingModelSwitch> {
        match self {
            Self::Model(pending) => Some(pending),
            _ => None,
        }
    }

    /// 返回待生效目标权限模式（非 `Permission` 变体为 `None`）。
    pub fn pending_permission_mode(&self) -> Option<SandboxMode> {
        match self {
            Self::Permission { to_mode, .. } => Some(*to_mode),
            _ => None,
        }
    }
}

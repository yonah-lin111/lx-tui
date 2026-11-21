//! OpenClaw 后台通知（Notice）纯数据模型。
//!
//! 收纳来自本机与局域网所有 OpenClaw 主机的 `cron` 完成摘要与 `task` 终态事件，
//! 替代旧单槽顶部自动弹窗，由 Automation 底栏 `n notice` 打开大尺寸手风琴模态统一查看与跳转。

/// 通知列表最大保留条数（超出后淘汰最旧记录）。
pub const MAX_OPENCLAW_NOTICES: usize = 50;

/// OpenClaw 后台通知分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenClawNoticeKind {
    CronFinished,
    CronFailed,
    TaskCompleted,
    TaskFailed,
}

impl OpenClawNoticeKind {
    /// 是否属于失败/错误类通知。
    pub fn is_failure(self) -> bool {
        matches!(self, Self::CronFailed | Self::TaskFailed)
    }

    /// 紧凑图标符号。
    pub fn glyph(self) -> &'static str {
        match self {
            Self::CronFinished => "◆",
            Self::CronFailed => "▲",
            Self::TaskCompleted => "●",
            Self::TaskFailed => "▲",
        }
    }
}

/// 单条 OpenClaw 后台通知记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenClawNotice {
    pub id: u64,
    pub gateway_id: String,
    pub gateway_name: String,
    pub kind: OpenClawNoticeKind,
    pub title: String,
    pub body: String,
    pub agent_id: Option<String>,
    pub session_key: Option<String>,
    /// 有有效目标会话时为 `true`；超时/错误无会话时为 `false`，点击 Open 将在目标主机与 Agent 下新建会话。
    pub has_target_session: bool,
    pub created_at_ms: i64,
}

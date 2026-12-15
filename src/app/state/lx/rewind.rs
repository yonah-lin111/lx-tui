//! 最新轮次撤销的纯状态：待命、最新目标、四项动作面板与执行中。
//!
//! 只保存选择与已加载数据；所有 IO 经 `Effect` 交给事件层。`ui/` 只读本状态。

use std::time::Instant;

use crate::db::chat::{FileAvailability, NoticeRecord};
use crate::tiling::PaneId;

use super::slash::PanelWindow;

/// 双 Esc 待命窗口：3 秒内没有第二次 Esc 即取消等待。
pub const REWIND_ARM_WINDOW: std::time::Duration = std::time::Duration::from_secs(3);

/// 撤销动作（普通轮次四项，compact 检查点另有一项）。
///
/// compact 撤销**只恢复上下文指针**：不碰文件、不删消息，因此动作集与普通轮次不同
/// （面板按目标类型取 `actions`，不使用固定的 `ALL` 下标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewindAction {
    RevertAndDelete,
    DeleteOnly,
    RevertOnly,
    Cancel,
    /// 恢复到此 compact 检查点之前（上下文指针回退，消息与文件保持原样）。
    RestoreCompact,
    /// 撤销一次模型切换：会话模型回滚到切换前，并删除该时间线条目。
    RestoreModel,
    /// 删除一条 recap（只删回顾，不动消息与文件）。
    DeleteRecap,
    /// 删除一条 `/usage` 卡片（只删卡片，不动消息与文件）。
    DeleteUsage,
    /// 删除一条 `You run command`（用户 `!cmd`）记录（只删命令记录，不回滚文件）。
    DeleteUserShell,
    /// 撤销一条 `Preview report` 提交：删除该汇报及后续回复、必要时回滚文件，并把对应 Preview 轮次解锁回 `pending` 重新作答。
    RestorePreviewReport,
}

impl RewindAction {
    /// 面板顺序：默认第一项。
    pub const ALL: [RewindAction; 4] = [
        RewindAction::RevertAndDelete,
        RewindAction::DeleteOnly,
        RewindAction::RevertOnly,
        RewindAction::Cancel,
    ];

    /// 稳定动作值（DB / 测试共用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RevertAndDelete => "revert_and_delete",
            Self::DeleteOnly => "delete_only",
            Self::RevertOnly => "revert_only",
            Self::Cancel => "cancel",
            Self::RestoreCompact => "restore_compact",
            Self::RestoreModel => "restore_model",
            Self::DeleteRecap => "delete_recap",
            Self::DeleteUsage => "delete_usage",
            Self::DeleteUserShell => "delete_user_shell",
            Self::RestorePreviewReport => "restore_preview_report",
        }
    }

    /// 写入 `agent_session_notice.kind` 的受约束枚举值（遵守 SQLite `CHECK` 约束，零 DB 迁移）。
    pub fn notice_kind(self) -> &'static str {
        match self {
            Self::RevertAndDelete => "revert_and_delete",
            Self::DeleteOnly | Self::RestorePreviewReport => "delete_only",
            Self::RevertOnly => "revert_only",
            other => other.as_str(),
        }
    }

    /// 是否恢复文件（`PreviewReport` 对齐 `/compact` 只撤回对话与解锁 Preview，不依赖文件快照）。
    pub fn reverts_files(self) -> bool {
        matches!(self, Self::RevertAndDelete | Self::RevertOnly)
    }

    /// 是否删除最新轮次对话。
    pub fn deletes_conversation(self) -> bool {
        matches!(
            self,
            Self::RevertAndDelete | Self::DeleteOnly | Self::RestorePreviewReport
        )
    }

    /// 成功后是否回填用户原文（只有普通用户轮次删对话才回填，`Preview report` 禁止把 raw XML 回填进输入框）。
    pub fn fills_draft(self) -> bool {
        matches!(self, Self::RevertAndDelete | Self::DeleteOnly)
    }

    /// 是否撤销 compact 检查点。
    pub fn restores_compact(self) -> bool {
        matches!(self, Self::RestoreCompact)
    }
}

/// 撤销目标的种类：普通对话轮次或系统事件（compact / 模型切换 / recap）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RewindTargetKind {
    /// 最新用户轮次（文件 scope + 对话）。
    #[default]
    Turn,
    /// compact 检查点（只回退上下文指针）。
    Compact,
    /// 模型切换记录（会话模型回滚到切换前）。
    ModelSwitch,
    /// 消息 recap（只删除回顾）。
    Recap,
    /// `/usage` 用量快照卡片（只删除卡片）。
    Usage,
    /// `You run command`（用户 `!cmd` 本地命令，只删除命令记录，不触碰文件）。
    UserShell,
    /// `Preview report` 提交唤醒轮次（独立撤回并解锁对应 Preview 轮次重新作答）。
    PreviewReport,
    /// `/report` 总结检查点（只删除该报告条目）。
    Report,
}

/// 冻结的撤销目标：稳定 user message ID（compact 时为检查点 ID）+ 会话 revision。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindTarget {
    pub session_id: String,
    /// 普通轮次为用户消息 ID；compact 为检查点 ID；模型切换为 switch ID；
    /// recap 为挂接的 assistant 消息 ID。
    pub user_message_id: String,
    pub expected_revision: u64,
    pub pane: PaneId,
    /// 发起时输入框内容：成功后只在与该值仍相同时回填。
    pub input_at_open: String,
    /// 用户原文（来自持久化 user message；compact 为空）。
    pub user_text: String,
    /// 目标种类（决定面板动作集与执行路径）。
    pub kind: RewindTargetKind,
}

/// 文件快照可用性（面板据此禁用含文件动作）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SnapshotState {
    /// 尚未查询完成。
    #[default]
    Loading,
    Managed {
        files: usize,
    },
    KnownEmpty,
    AlreadyRestored,
    Unavailable,
    Incomplete,
}

impl SnapshotState {
    /// 从 DB 可用性映射。
    pub fn from_db(availability: &FileAvailability) -> Self {
        match availability {
            FileAvailability::Ready { paths: 0 } => Self::KnownEmpty,
            FileAvailability::Ready { paths } => Self::Managed { files: *paths },
            FileAvailability::KnownEmpty => Self::KnownEmpty,
            FileAvailability::AlreadyRestored => Self::AlreadyRestored,
            FileAvailability::Unavailable => Self::Unavailable,
            FileAvailability::Incomplete => Self::Incomplete,
        }
    }

    /// 含文件动作是否可用。
    ///
    /// 已恢复也保持可用：仅文件恢复是幂等无操作，组合操作此时只删对话（设计 4.3）。
    pub fn files_available(self) -> bool {
        matches!(
            self,
            Self::Managed { .. } | Self::KnownEmpty | Self::AlreadyRestored
        )
    }

    /// 面板文件选项禁用时的说明键。
    pub fn unavailable_reason(self) -> Option<&'static str> {
        match self {
            Self::Unavailable => Some("File snapshot unavailable"),
            Self::Incomplete => Some("File snapshot incomplete"),
            Self::Loading => Some("Checking file snapshot..."),
            _ => None,
        }
    }
}

/// 撤销面板的范围类型（UI 据此选择说明文案）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewindScope {
    Turn,
    Compact,
    ModelSwitch,
    Recap,
    Usage,
    UserShell,
    PreviewReport,
    /// 详情 composer 的 `/rewind` 确认。
    Detail,
}

/// 详情 composer 撤销确认面板的描述（只影响文案与执行路由）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailRewindPanel {
    pub kind: super::detail::DetailRewindKind,
}

/// 撤销动作面板状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindPanel {
    pub window: PanelWindow,
    pub snapshot: SnapshotState,
    /// 本面板的动作集（普通轮次四项；compact 只有恢复与取消）。
    pub actions: Vec<RewindAction>,
    /// Some 表示详情 composer 的撤销确认；执行路由据此走详情链路。
    pub detail: Option<DetailRewindPanel>,
    /// 目标是否为 `/report` 总结（UI 使用报告专用文案）。
    pub report: bool,
}

impl RewindPanel {
    /// 普通轮次的四项动作面板（默认第一项）。
    pub fn new(snapshot: SnapshotState) -> Self {
        Self {
            window: PanelWindow::new(0),
            snapshot,
            actions: RewindAction::ALL.to_vec(),
            detail: None,
            report: false,
        }
    }

    /// compact 检查点的面板：只有「恢复上下文」与「取消」。
    pub fn for_compact() -> Self {
        Self {
            window: PanelWindow::new(0),
            snapshot: SnapshotState::KnownEmpty,
            actions: vec![RewindAction::RestoreCompact, RewindAction::Cancel],
            detail: None,
            report: false,
        }
    }

    /// 模型切换条目的面板：只有「撤销模型切换」与「取消」。
    pub fn for_model_switch() -> Self {
        Self {
            window: PanelWindow::new(0),
            snapshot: SnapshotState::KnownEmpty,
            actions: vec![RewindAction::RestoreModel, RewindAction::Cancel],
            detail: None,
            report: false,
        }
    }

    /// recap 条目的面板：只有「删除回顾」与「取消」。
    pub fn for_recap() -> Self {
        Self {
            window: PanelWindow::new(0),
            snapshot: SnapshotState::KnownEmpty,
            actions: vec![RewindAction::DeleteRecap, RewindAction::Cancel],
            detail: None,
            report: false,
        }
    }

    /// `/usage` 卡片的面板：只有「删除用量卡」与「取消」。
    pub fn for_usage() -> Self {
        Self {
            window: PanelWindow::new(0),
            snapshot: SnapshotState::KnownEmpty,
            actions: vec![RewindAction::DeleteUsage, RewindAction::Cancel],
            detail: None,
            report: false,
        }
    }

    /// `You run command` 卡片的面板：只有「删除命令记录」与「取消」。
    pub fn for_user_shell() -> Self {
        Self {
            window: PanelWindow::new(0),
            snapshot: SnapshotState::KnownEmpty,
            actions: vec![RewindAction::DeleteUserShell, RewindAction::Cancel],
            detail: None,
            report: false,
        }
    }

    /// `Preview report` 卡片的面板：只有「撤回 Preview 提交并重新作答」与「取消」（对齐 `/compact` 单独撤回）。
    pub fn for_preview_report() -> Self {
        Self {
            window: PanelWindow::new(0),
            snapshot: SnapshotState::KnownEmpty,
            actions: vec![RewindAction::RestorePreviewReport, RewindAction::Cancel],
            detail: None,
            report: false,
        }
    }

    /// 详情 composer 的轮次撤销：与主 `/rewind` 相同的四项动作（默认第一项）。
    pub fn for_detail(kind: super::detail::DetailRewindKind, snapshot: SnapshotState) -> Self {
        Self {
            window: PanelWindow::new(0),
            snapshot,
            actions: RewindAction::ALL.to_vec(),
            detail: Some(DetailRewindPanel { kind }),
            report: false,
        }
    }

    /// 详情 composer 的 compact 撤销：只有「恢复上下文」与「取消」。
    pub fn for_detail_compact(kind: super::detail::DetailRewindKind) -> Self {
        Self {
            window: PanelWindow::new(0),
            snapshot: SnapshotState::KnownEmpty,
            actions: vec![RewindAction::RestoreCompact, RewindAction::Cancel],
            detail: Some(DetailRewindPanel { kind }),
            report: false,
        }
    }

    /// 详情 composer 的 `/report` 撤销：只删除报告条目与取消。
    pub fn for_detail_report(kind: super::detail::DetailRewindKind) -> Self {
        Self {
            window: PanelWindow::new(0),
            snapshot: SnapshotState::KnownEmpty,
            actions: vec![RewindAction::RestoreCompact, RewindAction::Cancel],
            detail: Some(DetailRewindPanel { kind }),
            report: true,
        }
    }

    /// 面板范围类型；文案映射在 UI 层完成，状态层不依赖 `ui`。
    pub fn scope(&self) -> RewindScope {
        if self.detail.is_some() {
            RewindScope::Detail
        } else if self.actions.contains(&RewindAction::RestoreCompact) {
            RewindScope::Compact
        } else if self.actions.contains(&RewindAction::RestoreModel) {
            RewindScope::ModelSwitch
        } else if self.actions.contains(&RewindAction::DeleteRecap) {
            RewindScope::Recap
        } else if self.actions.contains(&RewindAction::DeleteUsage) {
            RewindScope::Usage
        } else if self.actions.contains(&RewindAction::DeleteUserShell) {
            RewindScope::UserShell
        } else if self.actions.contains(&RewindAction::RestorePreviewReport) {
            RewindScope::PreviewReport
        } else {
            RewindScope::Turn
        }
    }

    /// 高亮动作。
    pub fn active_action(&self) -> RewindAction {
        self.actions
            .get(self.window.active)
            .copied()
            .unwrap_or(RewindAction::Cancel)
    }

    /// 动作数量（渲染与导航共用）。
    pub fn len(&self) -> usize {
        self.actions.len()
    }

    /// 动作集是否为空（只为对称 `len`；正常构造下恒为 false）。
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    /// 该动作当前是否可选（含文件动作要求快照可用；compact 恢复恒可用）。
    pub fn enabled(&self, action: RewindAction) -> bool {
        !action.reverts_files() || self.snapshot.files_available()
    }
}

/// 执行中的操作（唯一 operation id 防重复提交）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindExecution {
    pub operation_id: String,
    pub action: RewindAction,
    pub target: RewindTarget,
}

/// 撤销提示的展示视图（独立于消息，不进入模型上下文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindNoticeView {
    pub id: String,
    pub sequence: i64,
    pub kind: String,
    pub restored_file_count: usize,
    pub files_already_restored: bool,
}

impl RewindNoticeView {
    /// 从持久化记录构造。
    pub fn from_record(record: &NoticeRecord) -> Self {
        Self {
            id: record.id.clone(),
            sequence: record.sequence,
            kind: record.kind.clone(),
            restored_file_count: usize::try_from(record.restored_file_count).unwrap_or(0),
            files_already_restored: record.files_already_restored,
        }
    }
}

/// 每窗格的撤销状态。
#[derive(Debug, Clone, Default)]
pub struct LxRewind {
    /// 空闲双 Esc 的待命时刻；编辑/焦点/会话变化清除。
    pub armed_at: Option<Instant>,
    /// 已选中的最新轮次目标；`Some` 即 SelectedLatest。
    pub selected: Option<RewindTarget>,
    /// 下一次取得几何时要把该用户消息滚到视口居中（只消费一次）。
    pub center_target: Option<String>,
    /// 最近一次预检得到的快照可用性（打开面板时沿用）。
    pub snapshot: SnapshotState,
    /// 四项动作面板；与 `selected` 同时存在时为 ActionPanel。
    pub panel: Option<RewindPanel>,
    /// 执行中；吞掉重复确认。
    pub executing: Option<RewindExecution>,
}

impl LxRewind {
    /// 清除待命与选择（面板由调用方按语义处理）。
    pub fn clear(&mut self) {
        self.armed_at = None;
        self.selected = None;
        self.center_target = None;
        self.panel = None;
        self.executing = None;
    }

    /// 是否正在执行（禁止发送、重复确认与草稿修改）。
    pub fn is_executing(&self) -> bool {
        self.executing.is_some()
    }
}

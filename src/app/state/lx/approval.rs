//! 沙箱审批命令面板的挂起状态（FIFO）。
//!
//! 边界：纯状态；按键路由与点击确认在 `app::update::chat::approval`，
//! 回执与 IO 在 `event::chat`。

use std::borrow::Cow;

use crate::chat::sandbox::{SandboxApprovalDecision, SandboxApprovalKind, SandboxApprovalRequest};
use crate::ui::text;

use super::RequestKey;
use super::slash::PanelWindow;

/// 审批面板中单条选项触发的动作：标准单条裁决、会话级内存态全放行，
/// 或把外部 ACP Agent 提供的原生选项 / URL 确认结果原样回传。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalAction {
    Decision(SandboxApprovalDecision),
    AllowAllForSession,
    /// 外部 ACP 原生权限选项：`option_id` 原样回传，`kind` 用于 `allow_always` 记账。
    ExternalOption {
        option_id: String,
        kind: String,
    },
    /// 外部 ACP `mode: "url"` 确认结果。
    ExternalUrl(ExternalUrlDecision),
}

/// 外部 ACP Agent 提供的原生权限选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalApprovalOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

/// 外部 ACP Agent 原生审批载荷（权限选项 / URL 确认）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalApprovalKind {
    Permission {
        options: Vec<ExternalApprovalOption>,
        /// 标准权限请求（含 `allow_*`）追加 lx 的 `Allow all for session` 快捷项。
        allow_all_shortcut: bool,
        description: Option<String>,
        diff_preview: Option<String>,
    },
    Url {
        elicitation_id: String,
        host: String,
        url: String,
        message: String,
    },
}

/// 外部 ACP `mode: "url"` 确认项的三态裁决。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalUrlDecision {
    Accept,
    Decline,
    Cancel,
}

/// 审批面板中的单条可执行选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalOption {
    pub label: Cow<'static, str>,
    pub preview: String,
    pub action: ApprovalAction,
}

/// 一条待处理的沙箱审批。
#[derive(Debug, Clone)]
pub struct ApprovalState {
    /// 归属键。
    pub key: RequestKey,
    /// 工具调用 id。
    pub call_id: String,
    /// 展示内容（外部原生审批沿用同一份上下文载体：命令 / cwd / 来源）。
    pub request: SandboxApprovalRequest,
    /// 高亮与滚动窗口（与 `/model` 共用同一套面板窗口状态）。
    pub window: PanelWindow,
    /// 外部 ACP Agent 原生审批载荷；`None` 表示 lx 本地沙箱审批。
    pub external: Option<ExternalApprovalKind>,
}

impl ApprovalState {
    /// 构造一条审批（默认高亮第一项）。
    pub fn new(key: RequestKey, call_id: String, request: SandboxApprovalRequest) -> Self {
        Self {
            key,
            call_id,
            request,
            window: PanelWindow::new(0),
            external: None,
        }
    }

    /// 构造一条外部 ACP 原生权限审批：选项列表与 `optionId` 原样保留。
    pub fn new_external_permission(
        key: RequestKey,
        call_id: String,
        request: SandboxApprovalRequest,
        options: Vec<ExternalApprovalOption>,
        allow_all_shortcut: bool,
        description: Option<String>,
        diff_preview: Option<String>,
    ) -> Self {
        Self {
            key,
            call_id,
            request,
            window: PanelWindow::new(0),
            external: Some(ExternalApprovalKind::Permission {
                options,
                allow_all_shortcut,
                description,
                diff_preview,
            }),
        }
    }

    /// 构造一条外部 ACP `mode: "url"` 确认项（`Open in browser` / `Decline` / `Cancel`）。
    pub fn new_external_url(
        key: RequestKey,
        call_id: String,
        request: SandboxApprovalRequest,
        elicitation_id: String,
        host: String,
        url: String,
        message: String,
    ) -> Self {
        Self {
            key,
            call_id,
            request,
            window: PanelWindow::new(0),
            external: Some(ExternalApprovalKind::Url {
                elicitation_id,
                host,
                url,
                message,
            }),
        }
    }

    /// 当前审批的可选裁决项列表。
    ///
    /// 外部原生载荷优先：权限选项按原顺序渲染（`allow_all_shortcut` 时在首个拒绝项前
    /// 插入 `Allow all for session`），URL 确认固定三项。
    pub fn options(&self) -> Vec<ApprovalOption> {
        match &self.external {
            Some(ExternalApprovalKind::Permission {
                options,
                allow_all_shortcut,
                ..
            }) => external_permission_options(options, *allow_all_shortcut),
            Some(ExternalApprovalKind::Url { host, .. }) => url_confirm_options(host),
            None => self.sandbox_options(),
        }
    }

    /// lx 本地沙箱审批的选项（顺序固定，内存态全放行恒位于 Deny / Keep blocked 之前）。
    fn sandbox_options(&self) -> Vec<ApprovalOption> {
        let mut out = Vec::with_capacity(4);
        match self.request.kind {
            SandboxApprovalKind::Escalation => {
                out.push(ApprovalOption {
                    label: text::LX_APPROVAL_OPT_ONCE.into(),
                    preview: String::new(),
                    action: ApprovalAction::Decision(SandboxApprovalDecision::Once),
                });
                if self.request.can_approve_for_session() {
                    let prefix = self
                        .request
                        .prefix_rule
                        .as_deref()
                        .map(|tokens| tokens.join(" "))
                        .unwrap_or_default();
                    out.push(ApprovalOption {
                        label: text::LX_APPROVAL_OPT_SESSION.into(),
                        preview: prefix,
                        action: ApprovalAction::Decision(SandboxApprovalDecision::ForSession),
                    });
                }
                out.push(allow_all_option());
                out.push(ApprovalOption {
                    label: text::LX_APPROVAL_OPT_DENY.into(),
                    preview: String::new(),
                    action: ApprovalAction::Decision(SandboxApprovalDecision::Denied),
                });
            }
            SandboxApprovalKind::Retry => {
                out.push(ApprovalOption {
                    label: text::LX_APPROVAL_OPT_RETRY_ONCE.into(),
                    preview: String::new(),
                    action: ApprovalAction::Decision(SandboxApprovalDecision::Once),
                });
                out.push(ApprovalOption {
                    label: text::LX_APPROVAL_OPT_RETRY_SESSION.into(),
                    preview: text::LX_APPROVAL_OPT_SESSION_PREVIEW.to_string(),
                    action: ApprovalAction::Decision(SandboxApprovalDecision::ForSession),
                });
                out.push(allow_all_option());
                out.push(ApprovalOption {
                    label: text::LX_APPROVAL_OPT_KEEP_BLOCKED.into(),
                    preview: String::new(),
                    action: ApprovalAction::Decision(SandboxApprovalDecision::Denied),
                });
            }
            SandboxApprovalKind::Rule => {
                out.push(ApprovalOption {
                    label: text::LX_APPROVAL_OPT_ONCE.into(),
                    preview: String::new(),
                    action: ApprovalAction::Decision(SandboxApprovalDecision::Once),
                });
                if self.request.can_approve_for_session() {
                    let prefix = self
                        .request
                        .prefix_rule
                        .as_deref()
                        .map(|tokens| tokens.join(" "))
                        .unwrap_or_default();
                    out.push(ApprovalOption {
                        label: text::LX_APPROVAL_OPT_ALWAYS_ALLOW.into(),
                        preview: prefix,
                        action: ApprovalAction::Decision(SandboxApprovalDecision::ForSession),
                    });
                }
                out.push(allow_all_option());
                out.push(ApprovalOption {
                    label: text::LX_APPROVAL_OPT_DENY.into(),
                    preview: String::new(),
                    action: ApprovalAction::Decision(SandboxApprovalDecision::Denied),
                });
            }
            SandboxApprovalKind::ChangeDirectory => {
                out.push(ApprovalOption {
                    label: text::LX_APPROVAL_OPT_APPROVE_MOVE.into(),
                    preview: text::LX_APPROVAL_OPT_SESSION_PREVIEW.to_string(),
                    action: ApprovalAction::Decision(SandboxApprovalDecision::Once),
                });
                out.push(allow_all_option());
                out.push(ApprovalOption {
                    label: text::LX_APPROVAL_OPT_DENY.into(),
                    preview: String::new(),
                    action: ApprovalAction::Decision(SandboxApprovalDecision::Denied),
                });
            }
        }
        out
    }

    /// `Esc` / 拒绝：外部权限选首个拒绝项（无拒绝项回 `Denied` 兜底），URL 回 `Cancel`。
    pub fn deny_action(&self) -> ApprovalAction {
        match &self.external {
            Some(ExternalApprovalKind::Permission { options, .. }) => options
                .iter()
                .find(|option| {
                    option
                        .kind
                        .trim()
                        .to_ascii_lowercase()
                        .starts_with("reject")
                })
                .map_or(
                    ApprovalAction::Decision(SandboxApprovalDecision::Denied),
                    |option| ApprovalAction::ExternalOption {
                        option_id: option.option_id.clone(),
                        kind: option.kind.clone(),
                    },
                ),
            Some(ExternalApprovalKind::Url { .. }) => {
                ApprovalAction::ExternalUrl(ExternalUrlDecision::Cancel)
            }
            None => ApprovalAction::Decision(SandboxApprovalDecision::Denied),
        }
    }

    /// 键盘上下循环移动高亮。
    pub fn move_active(&mut self, delta: isize) -> bool {
        let len = self.options().len();
        if len == 0 {
            return false;
        }
        self.window.move_active(delta, len);
        true
    }

    /// 鼠标悬停设置高亮；越界或未变化返回 false。
    pub fn set_active(&mut self, index: usize) -> bool {
        let len = self.options().len();
        if index >= len || self.window.active == index {
            return false;
        }
        self.window.set_active(index);
        true
    }

    /// 当前高亮选项对应的动作。
    pub fn active_action(&self) -> ApprovalAction {
        self.options()
            .get(self.window.active)
            .map(|opt| opt.action.clone())
            .unwrap_or_else(|| self.deny_action())
    }

    /// 指定索引对应的动作。
    pub fn action_at(&self, index: usize) -> Option<ApprovalAction> {
        self.options().get(index).map(|opt| opt.action.clone())
    }
}

/// 外部原生权限选项 → 面板选项；`Allow all for session` 插在首个拒绝项之前。
fn external_permission_options(
    options: &[ExternalApprovalOption],
    allow_all_shortcut: bool,
) -> Vec<ApprovalOption> {
    let mut out: Vec<ApprovalOption> = Vec::with_capacity(options.len() + 1);
    let mut allow_all = allow_all_shortcut.then(allow_all_option);
    for option in options {
        let is_reject = option
            .kind
            .trim()
            .to_ascii_lowercase()
            .starts_with("reject");
        if is_reject && let Some(allow_all) = allow_all.take() {
            out.push(allow_all);
        }
        out.push(ApprovalOption {
            label: Cow::Owned(option.name.clone()),
            preview: String::new(),
            action: ApprovalAction::ExternalOption {
                option_id: option.option_id.clone(),
                kind: option.kind.clone(),
            },
        });
    }
    out.extend(allow_all);
    out
}

/// URL 确认固定三项；`Host` 作为 `Open in browser` 的预览行。
fn url_confirm_options(host: &str) -> Vec<ApprovalOption> {
    vec![
        ApprovalOption {
            label: text::LX_EXTERNAL_URL_OPT_OPEN.into(),
            preview: host.to_string(),
            action: ApprovalAction::ExternalUrl(ExternalUrlDecision::Accept),
        },
        ApprovalOption {
            label: text::LX_EXTERNAL_URL_OPT_DECLINE.into(),
            preview: String::new(),
            action: ApprovalAction::ExternalUrl(ExternalUrlDecision::Decline),
        },
        ApprovalOption {
            label: text::LX_EXTERNAL_URL_OPT_CANCEL.into(),
            preview: String::new(),
            action: ApprovalAction::ExternalUrl(ExternalUrlDecision::Cancel),
        },
    ]
}

fn allow_all_option() -> ApprovalOption {
    ApprovalOption {
        label: text::LX_APPROVAL_OPT_ALLOW_ALL.into(),
        preview: text::LX_APPROVAL_OPT_MEMORY_ONLY_PREVIEW.to_string(),
        action: ApprovalAction::AllowAllForSession,
    }
}

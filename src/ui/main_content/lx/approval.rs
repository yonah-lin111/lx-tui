//! 输入框上方的沙箱审批命令面板：复用 `CommandPanelView`，与 `/model` 同款样式与交互。
//!
//! 纯渲染与命中：只读 `Lx`，不写状态；裁决键位与点击由 `app::update::chat::approval` 处理。
//!
//! 三种载荷共用一套面板：
//! - lx 本地沙箱审批（`external == None`）：命令 / 原因 / cwd，选项为固定沙箱动作；
//! - 外部 ACP 原生权限（`ExternalApprovalKind::Permission`）：选项与 `optionId` 来自外部
//!   Agent，上下文补 `Description` 与 `Diff`，右上角显示 `provider · title`；
//! - 外部 ACP URL 确认（`ExternalApprovalKind::Url`）：显式 `Message` / `Host` / `URL`，
//!   让用户在点 `Open in browser` 前能核对域名。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::state::{ApprovalOption, ApprovalState, ExternalApprovalKind, Lx, TaskTab};
use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};
use crate::ui::text;
use crate::ui::widgets::command_panel::{
    self, CommandItem, CommandPanelView, PanelContextLine, PanelLayout, PanelPlacement,
};

use super::mention;

/// 当前是否展示审批命令面板：主对话页或 `TaskTab::External` 页就地弹出；其它后台页不抢焦点。
pub(crate) fn visible(lx: &Lx) -> bool {
    lx.task
        .as_ref()
        .is_none_or(|page| page.tab == TaskTab::External)
        && !lx.approvals.is_empty()
}

/// 审批面板锚点矩形：输入框 > 挂起的 `ask` 面板 > External 页底部实例列表上沿。
fn anchor_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    if let Some(rect) = super::input_rect(area, lx).or_else(|| super::ask_rect(area, lx)) {
        return Some(rect);
    }
    // External 页就地弹出（无 ask）：面板压在实例列表上沿，上方详情保持可见可滚动。
    super::task_rects(area, lx)
        .filter(|_| lx.is_external_tab())
        .map(|rects| rects.list)
}

/// 审批面板布局（贴输入框或 ask 上沿、与底部容器等宽）；未激活或空间不足返回 None。
pub(crate) fn layout(area: Rect, lx: &Lx) -> Option<PanelLayout> {
    if !visible(lx) {
        return None;
    }
    let front = lx.approvals.front()?;
    let anchor = anchor_rect(area, lx)?;
    let options = front.options();
    let additional = additional_summary(front);
    let prepared = PreparedApproval::new(
        front,
        &options,
        additional.as_deref(),
        lx.approvals.len(),
        anchor,
        area,
    );
    let view = prepared.view(front.window.active);
    command_panel::layout(prepared.panel_area, &view)
}

/// 审批面板条目命中：返回被点/悬停的选项索引；未打开或未命中返回 None。
pub(crate) fn item_at(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<usize> {
    if !visible(lx) {
        return None;
    }
    let front = lx.approvals.front()?;
    let anchor = anchor_rect(area, lx)?;
    let options = front.options();
    let additional = additional_summary(front);
    let prepared = PreparedApproval::new(
        front,
        &options,
        additional.as_deref(),
        lx.approvals.len(),
        anchor,
        area,
    );
    let view = prepared.view(front.window.active);
    let lay = command_panel::layout(prepared.panel_area, &view)?;
    command_panel::item_at(&lay, &prepared.items, column, row)
}

/// 底栏键位提示：审批面板接管按键时由任务页底行显示（避免残留列表键位）。
pub(crate) fn footer_hint(lx: &Lx) -> Option<&'static str> {
    if !visible(lx) {
        return None;
    }
    let front = lx.approvals.front()?;
    Some(footer_for(front))
}

/// 绘制审批命令面板（锚定输入框 / ask 上沿 / External 列表上沿，复用无边框命令面板）。
pub(super) fn render(area: Rect, buf: &mut Buffer, lx: &Lx) {
    if !visible(lx) {
        return;
    }
    let Some(front) = lx.approvals.front() else {
        return;
    };
    let Some(anchor) = anchor_rect(area, lx) else {
        return;
    };
    let options = front.options();
    let additional = additional_summary(front);
    let prepared = PreparedApproval::new(
        front,
        &options,
        additional.as_deref(),
        lx.approvals.len(),
        anchor,
        area,
    );
    let view = prepared.view(front.window.active);
    command_panel::render(prepared.panel_area, buf, &view);
}

/// 面板底栏提示：外部原生载荷用外部专用键位，本地面板沿用沙箱文案。
fn footer_for(front: &ApprovalState) -> &'static str {
    match &front.external {
        Some(ExternalApprovalKind::Permission { .. }) => text::LX_EXTERNAL_APPROVAL_FOOTER,
        Some(ExternalApprovalKind::Url { .. }) => text::LX_EXTERNAL_URL_FOOTER,
        None => sandbox_footer_for(&front.request),
    }
}

/// 本地沙箱审批底栏（按是否支持会话级与是否重试区分快捷键）。
fn sandbox_footer_for(request: &SandboxApprovalRequest) -> &'static str {
    match request.kind {
        SandboxApprovalKind::Retry => text::LX_APPROVAL_FOOTER_RETRY,
        SandboxApprovalKind::Escalation | SandboxApprovalKind::Rule
            if request.can_approve_for_session() =>
        {
            text::LX_APPROVAL_FOOTER_ESCALATION
        }
        SandboxApprovalKind::Escalation
        | SandboxApprovalKind::Rule
        | SandboxApprovalKind::ChangeDirectory => text::LX_APPROVAL_FOOTER_ONCE,
    }
}

/// `request.additional` 的申请摘要（`summary()` 是临时值，由调用方持有以借进上下文行）。
fn additional_summary(front: &ApprovalState) -> Option<String> {
    front
        .request
        .additional
        .as_ref()
        .map(|item| item.summary())
        .filter(|summary| !summary.is_empty())
}

/// 外部载荷右上角：`provider · title`，队列多于一条时补 ` · 1/N`。
fn external_right_title(source: Option<&str>, queue_len: usize) -> Option<String> {
    let source = source.map(str::trim).filter(|source| !source.is_empty());
    let counter = (queue_len > 1).then(|| format!("1/{queue_len}"));
    match (source, counter) {
        (Some(source), Some(counter)) => Some(format!(
            "{source}{}{counter}",
            text::LX_EXTERNAL_SOURCE_SEPARATOR
        )),
        (Some(source), None) => Some(source.to_string()),
        (None, counter) => counter,
    }
}

/// 把任意 Agent 文本压成单行：`\r` / `\n` / `\t` 与其它控制字符转空格，
/// 连续空格折叠，去掉首尾空白。上下文行是单行面板，多行原文直接写入会撑破几何。
fn sanitize_single_line(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch == ' ' || ch.is_control() {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(ch);
    }
    out
}

/// 外部原生权限上下文：命令 / 工具标题、描述、`diff` 前两行与 cwd。
fn permission_context<'a>(
    request: &'a SandboxApprovalRequest,
    description: Option<&'a str>,
    diff_preview: Option<&'a str>,
) -> Vec<PanelContextLine<'a>> {
    let mut out = Vec::with_capacity(5);
    let command = sanitize_single_line(&request.command);
    out.push(PanelContextLine::new(
        text::LX_APPROVAL_COMMAND_LABEL,
        command.clone(),
    ));
    if let Some(description) = description {
        let description = sanitize_single_line(description);
        if !description.is_empty() && description != command {
            out.push(PanelContextLine::new(
                text::LX_EXTERNAL_APPROVAL_DESCRIPTION_LABEL,
                description,
            ));
        }
    }
    if let Some(diff) = diff_preview {
        let lines = diff
            .lines()
            .map(sanitize_single_line)
            .filter(|line| !line.is_empty())
            .take(2)
            .enumerate();
        for (index, line) in lines {
            let label = if index == 0 {
                text::LX_EXTERNAL_APPROVAL_DIFF_LABEL
            } else {
                ""
            };
            out.push(PanelContextLine::new(label, line));
        }
    }
    let cwd = sanitize_single_line(&request.cwd);
    if !cwd.is_empty() {
        out.push(PanelContextLine::new(text::agent::CWD_PREFIX, cwd));
    }
    out
}

/// 外部 URL 确认上下文：`Message`（为什么要求打开）、突出的 `Host`、完整 `URL` 与 cwd。
///
/// 顺序即裁剪优先级：高度紧张时从尾部丢弃非强调行，因此先掉 cwd，再掉 `Message`，
/// 最后才掉 `URL`；突出的 `Host` 永远保留到最后。
fn url_context<'a>(
    request: &'a SandboxApprovalRequest,
    host: &'a str,
    url: &'a str,
    message: &'a str,
) -> Vec<PanelContextLine<'a>> {
    let mut out = Vec::with_capacity(4);
    let message = sanitize_single_line(message);
    if !message.is_empty() {
        out.push(PanelContextLine::new(
            text::LX_EXTERNAL_APPROVAL_MESSAGE_LABEL,
            message,
        ));
    }
    out.push(PanelContextLine::emphasized(
        text::LX_EXTERNAL_APPROVAL_HOST_LABEL,
        sanitize_single_line(host),
    ));
    out.push(PanelContextLine::new(
        text::LX_EXTERNAL_APPROVAL_URL_LABEL,
        sanitize_single_line(url),
    ));
    let cwd = sanitize_single_line(&request.cwd);
    if !cwd.is_empty() {
        out.push(PanelContextLine::new(text::agent::CWD_PREFIX, cwd));
    }
    out
}

struct PreparedApproval<'a> {
    panel_area: Rect,
    title: &'static str,
    right_title: Option<String>,
    footer: &'static str,
    context_lines: Vec<PanelContextLine<'a>>,
    items: Vec<CommandItem<'a>>,
    cap: u16,
    above: u16,
    width: u16,
}

impl<'a> PreparedApproval<'a> {
    fn new(
        front: &'a ApprovalState,
        options: &'a [ApprovalOption],
        additional_summary: Option<&'a str>,
        queue_len: usize,
        input: Rect,
        area: Rect,
    ) -> Self {
        let request = &front.request;
        let (title, mut context_lines) = match &front.external {
            Some(ExternalApprovalKind::Permission {
                description,
                diff_preview,
                ..
            }) => (
                text::LX_EXTERNAL_APPROVAL_TITLE,
                permission_context(request, description.as_deref(), diff_preview.as_deref()),
            ),
            Some(ExternalApprovalKind::Url {
                host, url, message, ..
            }) => (
                text::LX_EXTERNAL_URL_TITLE,
                url_context(request, host, url, message),
            ),
            None => (
                sandbox_title(request),
                sandbox_context(request, additional_summary),
            ),
        };
        let footer = footer_for(front);
        let subagent_source = request
            .source
            .as_deref()
            .map(str::trim)
            .filter(|source| !source.is_empty());

        let above = input.y.saturating_sub(area.y);
        // 极矮窗格空间不足时按优先级从尾部逐行省略上下文行（先丢低优先信息，
        // 外部 URL 的 `Host:` 这类强调行留到最后），保证全部选项仍可显示与选择。
        let base_rows = u16::try_from(options.len())
            .unwrap_or(u16::MAX)
            .saturating_add(5);
        let max_context = usize::from(above.saturating_sub(base_rows));
        while context_lines.len() > max_context {
            match context_lines.iter().rposition(|line| !line.emphasized) {
                Some(index) => {
                    context_lines.remove(index);
                }
                None => {
                    context_lines.pop();
                }
            }
        }
        let items: Vec<CommandItem<'a>> = options
            .iter()
            .map(|option| CommandItem::Inline {
                label: option.label.as_ref(),
                preview: option.preview.as_str(),
                tag: "",
            })
            .collect();
        let cap = above.min(
            mention::MAX_POPUP_ROWS
                .saturating_add(mention::PANEL_BORDER_ROWS)
                .saturating_add(mention::PANEL_FOOTER_ROWS)
                .saturating_add(5),
        );
        Self {
            panel_area: Rect::new(input.x, area.y, input.width, above),
            title,
            right_title: match front.external {
                Some(_) => external_right_title(request.source.as_deref(), queue_len),
                None => text::approval_right_title(
                    subagent_source.is_some(),
                    queue_len.saturating_sub(1),
                ),
            },
            footer,
            context_lines,
            items,
            cap,
            above,
            width: input.width,
        }
    }

    fn view(&'a self, active: usize) -> CommandPanelView<'a> {
        CommandPanelView {
            items: &self.items,
            active,
            current: None,
            window_anchor: Some(active),
            window_start: None,
            anchor_row: self.above,
            max_height: Some(self.cap),
            fixed_height: false,
            title: Some(self.title),
            tabs: None,
            right_title: self.right_title.as_deref(),
            footer: Some(self.footer),
            width: Some(self.width),
            placement: PanelPlacement::Above,
            borderless: true,
            hide_active_marker: false,
            disabled: None,
            disabled_label_style: None,
            context_lines: &self.context_lines,
        }
    }
}

/// 本地沙箱审批标题。
fn sandbox_title(request: &SandboxApprovalRequest) -> &'static str {
    match request.kind {
        SandboxApprovalKind::Escalation => text::LX_APPROVAL_ESCALATION,
        SandboxApprovalKind::Retry => text::LX_APPROVAL_RETRY,
        SandboxApprovalKind::Rule => text::LX_APPROVAL_RULE,
        SandboxApprovalKind::ChangeDirectory => text::LX_APPROVAL_CHANGE_DIR,
    }
}

/// 外部工作目录切换审批上下文：`From:` / `To:`（突出保留） / `Reason:`。
fn change_directory_context<'a>(request: &'a SandboxApprovalRequest) -> Vec<PanelContextLine<'a>> {
    let mut context_lines = Vec::with_capacity(3);
    if let Some(from_cwd) = request.from_cwd.as_deref() {
        let from_cwd = sanitize_single_line(from_cwd);
        if !from_cwd.is_empty() {
            context_lines.push(PanelContextLine::new(
                text::LX_APPROVAL_FROM_LABEL,
                from_cwd,
            ));
        }
    }
    let to_cwd = sanitize_single_line(&request.cwd);
    context_lines.push(PanelContextLine::emphasized(
        text::LX_APPROVAL_TO_LABEL,
        to_cwd,
    ));
    let reason = sanitize_single_line(&request.justification);
    if !reason.is_empty() {
        context_lines.push(PanelContextLine::new(
            text::LX_APPROVAL_REASON_LABEL,
            reason,
        ));
    }
    context_lines
}

/// 本地沙箱审批上下文：子 agent 来源 / 原因 / 命令 / 附加摘要（保持既有渲染不变）。
fn sandbox_context<'a>(
    request: &'a SandboxApprovalRequest,
    additional_summary: Option<&'a str>,
) -> Vec<PanelContextLine<'a>> {
    if request.kind == SandboxApprovalKind::ChangeDirectory {
        return change_directory_context(request);
    }
    let mut context_lines = Vec::with_capacity(4);
    let subagent_source = request
        .source
        .as_deref()
        .map(str::trim)
        .filter(|source| !source.is_empty());
    if let Some(source) = subagent_source {
        context_lines.push(PanelContextLine::emphasized(
            text::LX_APPROVAL_SUBAGENT_LABEL,
            source,
        ));
    }
    let reason_label = if request.kind == SandboxApprovalKind::Retry {
        text::LX_APPROVAL_BLOCKED_LABEL
    } else {
        text::LX_APPROVAL_REASON_LABEL
    };
    let reason_value = match request.kind {
        SandboxApprovalKind::Escalation | SandboxApprovalKind::Rule => {
            request.justification.as_str()
        }
        SandboxApprovalKind::Retry => request
            .denial_excerpt
            .as_deref()
            .unwrap_or(text::LX_APPROVAL_DENIED_FALLBACK),
        SandboxApprovalKind::ChangeDirectory => "",
    };
    if !reason_value.trim().is_empty() {
        context_lines.push(PanelContextLine::new(reason_label, reason_value));
    }
    context_lines.push(PanelContextLine::new(
        text::LX_APPROVAL_COMMAND_LABEL,
        request.command.as_str(),
    ));
    if let Some(summary) = additional_summary {
        context_lines.push(PanelContextLine::new(
            text::LX_APPROVAL_REQUESTED_LABEL,
            summary,
        ));
    }
    context_lines
}

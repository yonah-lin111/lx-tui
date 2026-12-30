//! 聊天步骤视图：一条 assistant 消息的**唯一有序时间线**（正文 / 思考 / 工具调用）。
//!
//! 每轮只有一条 assistant 消息；`steps` 的 `position` 由 app 层在内存中按
//! 「已有最大 position + 1」分配，DB 的 `agent_message_part` 与 `agent_tool_call`
//! 两表共用同一消息内编号。UI、鼠标命中、滚动几何与上下文回放都以本时间线为
//! 唯一顺序来源，不得再按时间戳二次排序。

use crate::chat::events::PartKind;

mod summary;
pub use summary::ToolSummary;

/// 一个展示用内容块（消息内的有序 part）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatPartView {
    /// `text` / `reasoning`。
    pub kind: PartKind,
    pub content: String,
    /// 供应商元数据 JSON（如 Anthropic signature）。
    pub provider_metadata_json: Option<String>,
    /// 该 part 首个增量到达时刻（毫秒）；本轮流式写入，历史加载时从 DB 恢复。
    pub started_at_ms: Option<i64>,
    /// 该 part 最后一个增量到达时刻（毫秒）；None 表示未知（思考耗时不显示）。
    /// 注意它不是「已完成」：思考完成看 [`ChatPartView::completed_at_ms`]。
    pub ended_at_ms: Option<i64>,
    /// 该 part 独立完成时刻（毫秒）；仅 reasoning 使用，None 表示尚未完成或非思考块。
    pub completed_at_ms: Option<i64>,
}

impl ChatPartView {
    /// 存储用稳定 kind 字符串。
    pub fn kind_str(&self) -> &'static str {
        self.kind.as_str()
    }

    /// 是否是一个**仍开放**的思考块（独立完成字段为准，不看消息状态）。
    pub fn reasoning_open(&self) -> bool {
        self.kind == PartKind::Reasoning && self.completed_at_ms.is_none()
    }
}

/// 工具调用状态（UI 语义）。
///
/// 状态机 `input_streaming -> pending -> running -> completed | failed | cancelled`，
/// 另有异常恢复写入的 `interrupted`。`InputStreaming` 只存在于内存（参数未完整接收，
/// 尚无副作用）；`Pending` 必须已入库（DB 由 agent loop 阶段保证）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    /// 正在接收参数（不可执行）。
    InputStreaming,
    /// 参数完整且已（或即将）入库，等待执行。
    Pending,
    /// 执行中。
    Running,
    /// 成功完成。
    Completed,
    /// 执行失败（工具级错误）。
    Failed,
    /// 用户取消（尚未开始执行）。
    Cancelled,
    /// 异常中断（崩溃/连接断开后恢复；结果未知）。
    Interrupted,
}

impl ToolStatus {
    /// DB 状态字符串 → 视图状态；未知值返回 None（调用方按 `interrupted` 保守处理）。
    pub fn from_stored(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            "interrupted" => Some(Self::Interrupted),
            _ => None,
        }
    }

    /// 是否终态（不再变化）。
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Interrupted
        )
    }

    /// 是否仍未进入终态。
    pub fn is_open(self) -> bool {
        !self.is_terminal()
    }

    /// 存储用稳定值（与 DB `agent_tool_call.status` 同一口径）。
    ///
    /// `input_streaming` 只存在于内存（参数未完整、尚未入库），DB 不会出现该值；
    /// 上下文回放只认 `completed` / `failed`，其余状态即使出现也不会伪造结果。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InputStreaming => "input_streaming",
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }
}

/// 一次工具调用的展示数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallView {
    /// 供应商 call ID（无原生 ID 时由传输层合成的稳定内部 ID）；同一会话内唯一。
    pub call_id: String,
    /// 工具名（`read` / `search` / `edit` / `write`）。
    pub name: String,
    /// 该步骤在 assistant 时间线内的位置（与 part 共用编号空间）。
    pub position: i64,
    /// 已接收的参数 JSON（`InputStreaming` 期间可能是半截内容）。
    pub arguments_json: String,
    pub status: ToolStatus,
    /// UI 摘要（路径/行范围/增删计数等），不装完整文件内容。
    ///
    /// 装箱：摘要有十余个可选字段，直接内联会让整个工具步骤（以及步骤枚举的
    /// 最大变体）膨胀到 300+ 字节，而摘要本身通常很小甚至为 None。
    pub summary: Option<Box<ToolSummary>>,
    /// 失败/中断原因（稳定错误码）；仅 `Failed` / `Interrupted` 等有值。
    pub error: Option<String>,
    /// 落库的结果体原文（规范化 JSON）；仅历史加载与结算后填充。
    ///
    /// 上下文回放需要它把「本轮已发生的调用/结果」与历史同源重建；UI 只按需读取摘要，
    /// 绝不把本字段铺进历史正文。
    pub result_json: Option<String>,
    /// 进程/计划工具的**类型化展示数据**；文件工具为 None（沿用 `summary`）。
    ///
    /// 由事件层在结算与重载两条路径上从同一条结果 JSON 生成，渲染层只读、不解析。
    /// 装箱是为了不让单个工具步骤把整个步骤时间线撑大（卡片数据远大于文件摘要）。
    pub detail: Option<Box<super::tool_view::ToolDetailView>>,
    /// 模型可见的工具输出文本（`format_for_model` + 64 KiB 裁剪）；跨轮回放单一事实来源。
    pub model_output: Option<String>,
}

impl ToolCallView {
    /// 新建一个正在接收参数的工具步骤。
    ///
    /// MCP 的身份（server / tool）只由工具名决定，参数还没到也能先建身份卡：
    /// 否则流式早期会退回通用工具卡，短暂显示旧的 `server · tool` 标题甚至参数。
    pub fn new(call_id: impl Into<String>, name: impl Into<String>, position: i64) -> Self {
        let name = name.into();
        let detail = crate::mcp::is_mcp_or_resource_tool(&name)
            .then(|| super::tool_view::McpDetailView::from_arguments(&name, ""))
            .flatten()
            .map(super::tool_view::ToolDetailView::Mcp)
            .map(Box::new);
        Self {
            call_id: call_id.into(),
            name,
            position,
            arguments_json: String::new(),
            status: ToolStatus::InputStreaming,
            summary: None,
            error: None,
            result_json: None,
            detail,
            model_output: None,
        }
    }

    /// 参数接收完成：仅接受合法 JSON 对象，写入完整 JSON 并转 `Pending`；
    /// 非法或非对象 JSON 立即归一为 `"{}"` 并返回 false（调用方记为失败）。
    pub fn accept_arguments(&mut self, arguments_json: String) -> bool {
        if !serde_json::from_str::<serde_json::Value>(&arguments_json)
            .is_ok_and(|value| value.is_object())
        {
            self.arguments_json = "{}".to_string();
            return false;
        }
        self.arguments_json = arguments_json;
        self.summary = Some(Box::new(ToolSummary::from_arguments(&self.arguments_json)));
        if self.name == crate::chat::tools::web_search::WEB_SEARCH_TOOL {
            self.detail =
                super::tool_view::WebSearchDetailView::from_arguments(&self.arguments_json)
                    .map(super::tool_view::ToolDetailView::WebSearch)
                    .map(Box::new);
        } else if crate::chat::tools::SUBAGENT_TOOL_NAMES.contains(&self.name.as_str()) {
            self.detail = super::tool_view::SubagentDetailView::from_arguments(
                &self.name,
                &self.arguments_json,
            )
            .map(super::tool_view::ToolDetailView::Subagent)
            .map(Box::new);
        } else if self.name == crate::chat::hybrid::HYBRID_TOOL_NAME {
            self.detail =
                super::tool_view::HybridToolDetailView::from_arguments(&self.arguments_json)
                    .map(super::tool_view::ToolDetailView::Hybrid)
                    .map(Box::new);
        } else if crate::mcp::is_mcp_or_resource_tool(&self.name) {
            self.detail =
                super::tool_view::McpDetailView::from_arguments(&self.name, &self.arguments_json)
                    .map(super::tool_view::ToolDetailView::Mcp)
                    .map(Box::new);
        } else if self.name == "read" {
            self.detail = super::tool_view::SkillDetailView::from_arguments(&self.arguments_json)
                .map(super::tool_view::ToolDetailView::Skill)
                .map(Box::new);
        }
        self.status = ToolStatus::Pending;
        true
    }

    /// 命令卡片视图（仅 `exec_command` 有）。
    pub fn command_view(&self) -> Option<&super::tool_view::CommandView> {
        match self.detail.as_deref()? {
            super::tool_view::ToolDetailView::Command(view) => Some(view),
            _ => None,
        }
    }

    /// 该工具步骤关联的**进程会话 ID**（进程类卡片才有）。
    ///
    /// `[open]` 点击时用它把后台任务面板的高亮定位到这条任务；文件工具与计划
    /// 卡片返回 None（它们没有可打开的后台进程）。
    pub fn process_session_id(&self) -> Option<u64> {
        match self.detail.as_deref()? {
            super::tool_view::ToolDetailView::Command(view) => view.process_session_id,
            super::tool_view::ToolDetailView::Interaction(view) => Some(view.process_session_id),
            super::tool_view::ToolDetailView::Plan(_)
            | super::tool_view::ToolDetailView::File(_)
            | super::tool_view::ToolDetailView::Ask(_)
            | super::tool_view::ToolDetailView::Subagent(_)
            | super::tool_view::ToolDetailView::Hybrid(_)
            | super::tool_view::ToolDetailView::External(_)
            | super::tool_view::ToolDetailView::Search(_)
            | super::tool_view::ToolDetailView::Mcp(_)
            | super::tool_view::ToolDetailView::Skill(_)
            | super::tool_view::ToolDetailView::WebSearch(_)
            | super::tool_view::ToolDetailView::Cwd(_)
            | super::tool_view::ToolDetailView::WorkMode(_) => None,
        }
    }

    /// 命令卡片视图（可变）。
    pub fn command_view_mut(&mut self) -> Option<&mut super::tool_view::CommandView> {
        match self.detail.as_deref_mut()? {
            super::tool_view::ToolDetailView::Command(view) => Some(view),
            _ => None,
        }
    }

    /// 交互卡片视图（仅 `write_stdin` 有）。
    pub fn interaction_view(&self) -> Option<&super::tool_view::ProcessInteractionView> {
        match self.detail.as_deref()? {
            super::tool_view::ToolDetailView::Interaction(view) => Some(view),
            _ => None,
        }
    }

    /// 计划卡片视图（仅 `update_plan` 有）。
    pub fn plan_view(&self) -> Option<&super::tool_view::PlanSnapshotView> {
        match self.detail.as_deref()? {
            super::tool_view::ToolDetailView::Plan(view) => Some(view),
            _ => None,
        }
    }

    /// 文件工具的类型化差异详情。
    pub fn file_view(&self) -> Option<&super::file_diff::FileDiffDetailView> {
        match self.detail.as_deref()? {
            super::tool_view::ToolDetailView::File(view) => Some(view),
            _ => None,
        }
    }

    /// 是否带可展开的类型化详情（进程 / 计划 / 文件卡片）。
    pub fn has_detail(&self) -> bool {
        self.detail.is_some()
    }

    /// 记为失败（参数超限/非法、执行失败等）。
    pub fn fail(&mut self, error: impl Into<String>) {
        self.status = ToolStatus::Failed;
        self.error = Some(error.into());
    }

    /// 结算为终态（不伪造结果：只写状态与原因）。
    pub fn settle(&mut self, status: ToolStatus, error: Option<String>) {
        self.status = status;
        self.error = error;
    }

    /// 将工具卡片展示路径（摘要路径、文件差异路径、搜索命中路径）收短为相对当前项目根目录 `project_root` 的路径。
    ///
    /// 非当前项目下的路径保持完整路径（参考 codex `display_path_for`）。
    pub fn relativize_paths(&mut self, project_root: &std::path::Path) -> bool {
        let mut changed = false;
        if self.name != "change_directory"
            && let Some(summary) = self.summary.as_deref_mut()
            && let Some(path) = summary.path.as_mut()
        {
            let next = relativize_project_path(path, project_root);
            if *path != next {
                *path = next;
                changed = true;
            }
        }
        match self.detail.as_deref_mut() {
            Some(super::tool_view::ToolDetailView::File(view)) => {
                for file in &mut view.files {
                    let next = relativize_project_path(&file.path, project_root);
                    if file.path != next {
                        file.path = next;
                        changed = true;
                    }
                    if let Some(to) = file.to.as_mut() {
                        let next = relativize_project_path(to, project_root);
                        if *to != next {
                            *to = next;
                            changed = true;
                        }
                    }
                }
            }
            Some(super::tool_view::ToolDetailView::Search(view)) => {
                for hit in &mut view.matches {
                    let next = relativize_project_path(&hit.path, project_root);
                    if hit.path != next {
                        hit.path = next;
                        changed = true;
                    }
                }
            }
            _ => {}
        }
        changed
    }
    /// 当项目根目录从旧值切换到新值时，先从原始 `arguments_json` / `result_json` 还原未剥离的路径，
    /// 再按新的 `project_root` 重新计算相对路径，避免原地覆盖导致的前缀丢失。
    pub fn rebuild_paths(&mut self, project_root: &std::path::Path) -> bool {
        if let Some(summary) = self.summary.as_deref_mut() {
            let restored = ToolSummary::from_arguments(&self.arguments_json)
                .absorb_result_json(self.result_json.as_deref());
            if restored.path.is_some() {
                summary.path = restored.path;
            }
        }
        if let Some(result_json) = self.result_json.as_deref() {
            match self.detail.as_deref() {
                Some(super::tool_view::ToolDetailView::File(_)) => {
                    if let Some(detail) =
                        super::tool_view::ToolDetailView::file_detail(Some(result_json))
                    {
                        self.detail = Some(Box::new(detail));
                    }
                }
                Some(super::tool_view::ToolDetailView::Search(_)) => {
                    if let Some(detail) =
                        super::tool_view::ToolDetailView::from_result_json(Some(result_json))
                    {
                        self.detail = Some(Box::new(detail));
                    }
                }
                _ => {}
            }
        }
        self.relativize_paths(project_root)
    }
}

/// 将路径收短为相对当前项目根目录 `project_root` 的路径（参考 codex `display_path_for`）：
/// - 已是相对路径 → 剥离冗余前导 `./` 后返回；
/// - 位于 `project_root` 下 → 剥离项目根前缀（恰等于项目根时返回 `.`）；
/// - 不在当前项目下 → 保持完整路径。
pub fn relativize_project_path(raw: &str, project_root: &std::path::Path) -> String {
    let path = std::path::Path::new(raw);
    if path.is_relative() {
        let mut trimmed = raw;
        while let Some(rest) = trimmed.strip_prefix("./") {
            trimmed = rest;
        }
        return if trimmed.is_empty() {
            ".".to_string()
        } else {
            trimmed.to_string()
        };
    }
    if project_root.as_os_str().is_empty() {
        return raw.to_string();
    }
    if let Ok(stripped) = path.strip_prefix(project_root) {
        if stripped.as_os_str().is_empty() {
            return ".".to_string();
        }
        return stripped.display().to_string();
    }
    raw.to_string()
}

/// assistant 时间线中的一个步骤：内容块、工具调用、内联运行时 Hook 或轮中上下文注入（按 `position` 唯一有序）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssistantStepView {
    Part {
        position: i64,
        part: ChatPartView,
    },
    Tool {
        position: i64,
        call: ToolCallView,
    },
    Hook {
        position: i64,
        event: super::super::HookEventView,
    },
    ContextInjection {
        position: i64,
        id: String,
        content: String,
    },
}

impl AssistantStepView {
    /// 时间线位置（跨 part/tool/hook/context_injection 共用的消息内编号）。
    pub fn position(&self) -> i64 {
        match self {
            Self::Part { position, .. }
            | Self::Tool { position, .. }
            | Self::Hook { position, .. }
            | Self::ContextInjection { position, .. } => *position,
        }
    }

    /// 内容块视图（非内容块步骤为 None）。
    pub fn part(&self) -> Option<&ChatPartView> {
        match self {
            Self::Part { part, .. } => Some(part),
            Self::Tool { .. } | Self::Hook { .. } | Self::ContextInjection { .. } => None,
        }
    }

    /// 可变内容块视图（非内容块步骤为 None）。
    pub fn part_mut(&mut self) -> Option<&mut ChatPartView> {
        match self {
            Self::Part { part, .. } => Some(part),
            Self::Tool { .. } | Self::Hook { .. } | Self::ContextInjection { .. } => None,
        }
    }

    /// 工具调用视图（非工具步骤为 None）。
    pub fn tool(&self) -> Option<&ToolCallView> {
        match self {
            Self::Tool { call, .. } => Some(call),
            Self::Part { .. } | Self::Hook { .. } | Self::ContextInjection { .. } => None,
        }
    }

    /// 可变工具调用视图（非工具步骤为 None）。
    pub fn tool_mut(&mut self) -> Option<&mut ToolCallView> {
        match self {
            Self::Tool { call, .. } => Some(call),
            Self::Part { .. } | Self::Hook { .. } | Self::ContextInjection { .. } => None,
        }
    }

    /// 内联运行时 Hook 视图（非 Hook 步骤为 None）。
    pub fn hook(&self) -> Option<&super::super::HookEventView> {
        match self {
            Self::Hook { event, .. } => Some(event),
            Self::Part { .. } | Self::Tool { .. } | Self::ContextInjection { .. } => None,
        }
    }
}

/// 一条展示用消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessageView {
    pub id: String,
    /// 会话时间线显示序号（与独立撤销提示共用编号空间）。
    pub sequence: i64,
    /// `chat` / `user_shell`（数据库 `agent_message.kind`）。
    pub kind: String,
    /// `user` / `assistant`。
    pub role: String,
    /// `complete` / `streaming` / `interrupted` / `failed`。
    pub status: String,
    pub turn_index: i64,
    /// 用户 shell 命令记录（仅 `kind == "user_shell"`）。
    pub shell: Option<super::shell::UserShellView>,
    /// 有序步骤时间线（用户消息只有单个 text part；assistant 可含思考与工具）。
    pub steps: Vec<AssistantStepView>,
    /// 该轮实际模型展示名（assistant 行）。
    pub model_label: Option<String>,
    /// 失败原因码（如 `http 503`、`timeout`）；仅 `failed` 时有值，用于历史行提示。
    pub error_code: Option<String>,
    /// 该轮供应商报的输入 / 输出 / 缓存读取 token（未知为 None，不写 0 冒充）。
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    /// 整轮累计输出（含思考）；旧历史为 None，页脚回退 `output_tokens`。
    pub turn_output_tokens: Option<i64>,
    /// 整轮纯生成耗时（毫秒）；None 表示旧历史，不显示 tok/s。
    pub decode_ms: Option<i64>,
    /// 该轮耗时（毫秒；未完成或时间戳缺失为 None）。
    pub duration_ms: Option<i64>,
    /// 子 agent 汇报（仅报告行非空；损坏 JSON 按空集合处理）。
    pub reports: Vec<crate::chat::agent::SubagentReportView>,
    /// 用户消息的附件元数据列表（仅用户消息有效）。
    pub attachments: Vec<crate::db::chat::MessageAttachmentMeta>,
    /// 本轮冻结的环境/运行时增量上下文（仅用户消息有效；`view_map` 跨轮回放透传）。
    pub turn_context: Option<String>,
}

impl ChatMessageView {
    /// 是否用户本地命令记录（不是普通聊天用户消息）。
    pub fn is_user_shell(&self) -> bool {
        self.kind == "user_shell" || self.shell.is_some()
    }

    /// 是否为 Plan 批准切 Build 的系统注入消息（展示为「用户正文 + `◆ Build approved` 系统卡片」，仍保留合成消息限制）。
    pub fn is_build_approved(&self) -> bool {
        self.role == "user"
            && self.shell.is_none()
            && self.reports.is_empty()
            && crate::chat::work_mode::is_build_approved_prompt(&self.text())
    }

    /// 纯展示投影：若为合法 Build 批准交接消息，返回附言与去附言后的卡片正文；普通消息返回 `None`。
    pub fn build_approved_display(&self) -> Option<crate::chat::work_mode::BuildApprovedDisplay> {
        if self.role != "user" || self.shell.is_some() || !self.reports.is_empty() {
            return None;
        }
        crate::chat::work_mode::project_build_approved_display(&self.text())
    }

    /// 供复制与置顶等展示侧读取的用户可见正文：Build 交接轮返回真实附言或英文默认短句，普通消息返回原文。
    pub fn user_visible_text(&self) -> String {
        if let Some(display) = self.build_approved_display() {
            display
                .display_note_or_default(
                    crate::ui::text::work_mode::LX_BUILD_DEFAULT_IMPLEMENT_NOTE,
                )
                .to_string()
        } else {
            self.text()
        }
    }

    /// 是否为异步提问答案的系统注入消息（以 `◆ Async answer` 系统卡片渲染，非普通用户气泡）。
    pub fn is_async_answer(&self) -> bool {
        self.role == "user"
            && self.shell.is_none()
            && self.reports.is_empty()
            && crate::ui::main_content::lx::history::async_answer::is_async_answer_envelope(
                &self.text(),
            )
    }

    /// 全部内容块（按时间线顺序；不含工具步骤）。
    pub fn parts(&self) -> impl Iterator<Item = &ChatPartView> {
        self.steps.iter().filter_map(AssistantStepView::part)
    }

    /// 正文内容块。
    pub fn text_parts(&self) -> impl Iterator<Item = &ChatPartView> {
        self.parts().filter(|part| part.kind == PartKind::Text)
    }

    /// 思考内容块。
    pub fn reasoning_parts(&self) -> impl Iterator<Item = &ChatPartView> {
        self.parts().filter(|part| part.kind == PartKind::Reasoning)
    }

    /// 全部工具步骤。
    pub fn tools(&self) -> impl Iterator<Item = &ToolCallView> {
        self.steps.iter().filter_map(AssistantStepView::tool)
    }

    /// 指定索引的步骤（索引即时间线下标，也是 UI 命中用的 `step_index`）。
    pub fn step_at(&self, index: usize) -> Option<&AssistantStepView> {
        self.steps.get(index)
    }

    /// 拼接全部正文（不含思考与工具）。
    pub fn text(&self) -> String {
        self.text_parts()
            .map(|part| part.content.as_str())
            .collect()
    }

    /// 消息内已分配的最大时间线位置；空消息为 None。
    pub fn max_position(&self) -> Option<i64> {
        self.steps.iter().map(AssistantStepView::position).max()
    }

    /// 下一个可分配的时间线位置（已有最大 + 1）。
    pub fn next_position(&self) -> i64 {
        self.max_position()
            .map_or(0, |position| position.saturating_add(1))
    }

    /// 按 call ID 查找工具步骤。
    pub fn tool(&self, call_id: &str) -> Option<&ToolCallView> {
        self.tools().find(|call| call.call_id == call_id)
    }

    /// 按 call ID 查找可变工具步骤。
    pub fn tool_mut(&mut self, call_id: &str) -> Option<&mut ToolCallView> {
        self.steps
            .iter_mut()
            .filter_map(AssistantStepView::tool_mut)
            .find(|call| call.call_id == call_id)
    }

    /// 追加一个内容块步骤，返回分配的 position。
    pub fn push_part(&mut self, part: ChatPartView) -> i64 {
        let position = self.next_position();
        self.steps.push(AssistantStepView::Part { position, part });
        position
    }

    /// 追加一个工具步骤，返回分配的 position（`call.position` 以分配值为准）。
    pub fn push_tool(&mut self, mut call: ToolCallView) -> i64 {
        let position = self.next_position();
        call.position = position;
        self.steps.push(AssistantStepView::Tool { position, call });
        position
    }

    /// 按已持久化 position 插入工具步骤并保持 `steps` 按 `position` 升序排列。
    pub fn push_tool_at(&mut self, position: i64, mut call: ToolCallView) -> i64 {
        call.position = position;
        self.steps.push(AssistantStepView::Tool { position, call });
        self.steps.sort_by_key(AssistantStepView::position);
        position
    }

    /// 同步更新已存在工具步骤的持久化 position（冲突顺延后对齐 DB 与内存时间线）。
    pub fn sync_tool_position(&mut self, call_id: &str, new_position: i64) -> bool {
        let mut updated = false;
        for step in &mut self.steps {
            if let AssistantStepView::Tool { position, call } = step
                && call.call_id == call_id
            {
                if *position == new_position && call.position == new_position {
                    return false;
                }
                *position = new_position;
                call.position = new_position;
                updated = true;
                break;
            }
        }
        if updated {
            self.steps.sort_by_key(AssistantStepView::position);
        }
        updated
    }

    /// 插入或更新一条轮中上下文注入步骤（按 `position` 升序排列）。
    pub fn upsert_context_injection(&mut self, position: i64, id: String, content: String) -> bool {
        if let Some(existing) = self.steps.iter_mut().find_map(|step| match step {
            AssistantStepView::ContextInjection {
                id: current_id,
                content: current_content,
                ..
            } if *current_id == id => Some(current_content),
            _ => None,
        }) {
            if *existing == content {
                return false;
            }
            *existing = content;
            return true;
        }
        self.steps.push(AssistantStepView::ContextInjection {
            position,
            id,
            content,
        });
        self.steps.sort_by_key(AssistantStepView::position);
        true
    }

    /// 插入或更新一条内联 Hook 步骤（按 `position` 升序排列）。
    pub fn upsert_hook(&mut self, position: i64, event: super::super::HookEventView) -> bool {
        if let Some(existing) = self.steps.iter_mut().find_map(|step| match step {
            AssistantStepView::Hook { event: current, .. } if current.id == event.id => {
                Some(current)
            }
            _ => None,
        }) {
            if *existing == event {
                return false;
            }
            *existing = event;
            return true;
        }
        self.steps.push(AssistantStepView::Hook { position, event });
        self.steps.sort_by_key(AssistantStepView::position);
        true
    }

    /// 消息内是否包含指定 ID 的内联 Hook 步骤。
    pub fn has_hook(&self, event_id: &str) -> bool {
        self.steps.iter().any(|step| match step {
            AssistantStepView::Hook { event, .. } => event.visible && event.id == event_id,
            _ => false,
        })
    }

    /// 指定工具调用是否挂有可见的 `PreToolUse` / `PermissionRequest` / `PostToolUse` Hook。
    pub fn has_visible_tool_hooks(&self, call_id: &str) -> bool {
        !call_id.is_empty()
            && self.steps.iter().any(|step| match step {
                AssistantStepView::Hook { event, .. } => {
                    event.visible && event.tool_call_id.as_deref() == Some(call_id)
                }
                _ => false,
            })
    }

    /// 返回挂载在指定 `tool_call_id` 上的所有可见工具 Hook（按 `PreToolUse -> PermissionRequest -> PostToolUse` 与 `position` 排序）。
    pub fn visible_tool_hooks(&self, call_id: &str) -> Vec<&super::super::HookEventView> {
        if call_id.is_empty() {
            return Vec::new();
        }
        let mut hooks: Vec<(u8, i64, &super::super::HookEventView)> = self
            .steps
            .iter()
            .filter_map(|step| match step {
                AssistantStepView::Hook { position, event }
                    if event.visible && event.tool_call_id.as_deref() == Some(call_id) =>
                {
                    let phase = match event.event_name {
                        crate::config::hooks::HookEventName::PreToolUse => 0,
                        crate::config::hooks::HookEventName::PermissionRequest => 1,
                        crate::config::hooks::HookEventName::PostToolUse => 2,
                        _ => 3,
                    };
                    Some((phase, *position, event))
                }
                _ => None,
            })
            .collect();
        hooks.sort_by_key(|(phase, pos, _)| (*phase, *pos));
        hooks.into_iter().map(|(_, _, event)| event).collect()
    }

    /// 指定工具调用是否挂载了异常态（`Blocked` / `Failed` / `Stopped`）可见 Hook。
    pub fn has_anomalous_tool_hooks(&self, call_id: &str) -> bool {
        self.visible_tool_hooks(call_id)
            .into_iter()
            .any(super::super::HookEventView::is_anomalous)
    }

    /// 该内联 Hook 步骤是否挂载在当前消息的某个工具调用上（由对应工具卡片承接渲染）。
    pub fn is_attached_tool_hook(&self, event: &super::super::HookEventView) -> bool {
        event.visible
            && event
                .tool_call_id
                .as_deref()
                .is_some_and(|cid| !cid.is_empty() && self.tool(cid).is_some())
    }

    /// 展示顺序索引：将关联 `tool_call_id` 的 `PreToolUse`/`PermissionRequest` 紧贴在对应工具前，
    /// 写前自动目录切换（`auto-cd:<cid>`）紧贴在对应工具之前，`PostToolUse` 紧贴在对应工具后，并跳过不可见 Hook。
    pub fn display_step_indices(&self) -> Vec<usize> {
        use std::collections::HashMap;
        let mut tool_present: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for step in &self.steps {
            if let AssistantStepView::Tool { call, .. } = step {
                tool_present.insert(call.call_id.as_str());
            }
        }
        let mut pre_map: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut post_map: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut auto_cd_map: HashMap<&str, Vec<usize>> = HashMap::new();
        for (idx, step) in self.steps.iter().enumerate() {
            match step {
                AssistantStepView::Hook { event, .. } => {
                    if !event.visible {
                        continue;
                    }
                    let Some(cid) = event.tool_call_id.as_deref() else {
                        continue;
                    };
                    if !tool_present.contains(cid) {
                        continue;
                    }
                    match event.event_name {
                        crate::config::hooks::HookEventName::PreToolUse
                        | crate::config::hooks::HookEventName::PermissionRequest => {
                            pre_map.entry(cid).or_default().push(idx);
                        }
                        crate::config::hooks::HookEventName::PostToolUse => {
                            post_map.entry(cid).or_default().push(idx);
                        }
                        _ => {}
                    }
                }
                AssistantStepView::Tool { call, .. } => {
                    if let Some(parent_cid) =
                        crate::chat::tools::cwd::auto_switch_parent_call_id(&call.call_id)
                        && tool_present.contains(parent_cid)
                    {
                        auto_cd_map.entry(parent_cid).or_default().push(idx);
                    }
                }
                AssistantStepView::Part { .. } | AssistantStepView::ContextInjection { .. } => {}
            }
        }
        let mut out = Vec::with_capacity(self.steps.len());
        for (idx, step) in self.steps.iter().enumerate() {
            match step {
                AssistantStepView::Hook { event, .. } => {
                    if !event.visible {
                        continue;
                    }
                    if let Some(cid) = event.tool_call_id.as_deref()
                        && tool_present.contains(cid)
                        && matches!(
                            event.event_name,
                            crate::config::hooks::HookEventName::PreToolUse
                                | crate::config::hooks::HookEventName::PermissionRequest
                                | crate::config::hooks::HookEventName::PostToolUse
                        )
                    {
                        continue;
                    }
                    out.push(idx);
                }
                AssistantStepView::Tool { call, .. } => {
                    if let Some(parent_cid) =
                        crate::chat::tools::cwd::auto_switch_parent_call_id(&call.call_id)
                        && tool_present.contains(parent_cid)
                    {
                        continue;
                    }
                    if let Some(pre) = pre_map.get(call.call_id.as_str()) {
                        out.extend_from_slice(pre);
                    }
                    if let Some(auto_cds) = auto_cd_map.get(call.call_id.as_str()) {
                        out.extend_from_slice(auto_cds);
                    }
                    out.push(idx);
                    if let Some(post) = post_map.get(call.call_id.as_str()) {
                        out.extend_from_slice(post);
                    }
                }
                AssistantStepView::Part { .. } | AssistantStepView::ContextInjection { .. } => {
                    out.push(idx)
                }
            }
        }
        out
    }

    /// 最后一个步骤若是**未完成**的思考块则返回其可变引用（当前唯一「开放」定义）。
    pub fn open_reasoning_mut(&mut self) -> Option<&mut ChatPartView> {
        match self.steps.last_mut() {
            Some(AssistantStepView::Part { part, .. }) if part.reasoning_open() => Some(part),
            _ => None,
        }
    }

    /// 最后一个步骤若是工具步骤则返回其可变引用。
    pub fn last_tool_mut(&mut self) -> Option<&mut ToolCallView> {
        match self.steps.last_mut() {
            Some(AssistantStepView::Tool { call, .. }) => Some(call),
            _ => None,
        }
    }

    /// 将本条消息内所有工具步骤的展示路径收短为相对 `project_root` 的路径。
    pub fn relativize_paths(&mut self, project_root: &std::path::Path) -> bool {
        let mut changed = false;
        for step in &mut self.steps {
            if let AssistantStepView::Tool { call, .. } = step {
                changed |= call.relativize_paths(project_root);
            }
        }
        changed
    }

    /// 项目根从旧值切换到新值时，先从原始 JSON 还原再按新根重算相对路径。
    pub fn rebuild_paths(&mut self, project_root: &std::path::Path) -> bool {
        let mut changed = false;
        for step in &mut self.steps {
            if let AssistantStepView::Tool { call, .. } = step {
                changed |= call.rebuild_paths(project_root);
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests;

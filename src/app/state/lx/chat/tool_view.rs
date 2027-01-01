//! 进程 / 计划工具的**类型化展示视图**（纯数据，渲染层只读）。
//!
//! 为什么不复用 [`super::steps::ToolSummary`]：文件摘要只描述“哪个路径、多少行、几个
//! 命中”，进程工具真正要表达的是「命令、cwd、运行状态、退出码、尾部输出」，计划工具
//! 要表达的是「步骤三态与完成计数」。把进程 ID 塞进 `path`、把步骤数塞进 `matches`
//! 会让渲染层被迫按工具名分支解析，且无法区分「模型列出的待办」与「已经执行的动作」。
//!
//! 这些类型由事件层在**结算与重载**两条路径上从同一条规范化结果 JSON 生成，
//! 渲染层不做 JSON 解析、不读数据库、不读进程。

use serde_json::Value;

use crate::chat::plan::{PlanSnapshot, PlanStepStatus};
use crate::chat::process::{ProcessResult, ProcessResultKind, ProcessState};

/// 视图快照保留的输出尾部窗口行数（变化检测用）。
///
/// 渲染实际用的是 `output_tail`（按卡片宽度现场切行）：运行中的卡片根本不铺输出，
/// 终态输出区按首 3 + 尾 2 行折叠。这个窗口只服务于「快照是否变化」的比较。
pub const COMMAND_PREVIEW_LINES: usize = 3;

/// 进程状态（UI 语义；未知值按 `Interrupted` 保守处理，不伪装成功）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessStateView {
    Starting,
    Running,
    Exited { code: Option<i32> },
    Stopped,
    TimedOut,
    Interrupted,
    Failed,
}

impl From<ProcessState> for ProcessStateView {
    fn from(state: ProcessState) -> Self {
        match state {
            ProcessState::Starting => Self::Starting,
            ProcessState::Running => Self::Running,
            ProcessState::Exited { code } => Self::Exited { code },
            ProcessState::Stopped => Self::Stopped,
            ProcessState::TimedOut => Self::TimedOut,
            ProcessState::Interrupted => Self::Interrupted,
            ProcessState::Failed { .. } => Self::Failed,
        }
    }
}

impl ProcessStateView {
    /// 是否仍在运行（决定卡片是否呼吸、以及“Running”优先于任何结果文案）。
    pub fn is_running(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }

    /// 是否已到终态（进程不会再产生新输出，标题上的时长必须停住）。
    ///
    /// 卡片只有在**非终态**时才把 `started_at_ms` 换算成「已经跑了多久」；
    /// 一旦终态就只显示结果（`Exited 0` / `exit 1` / `Stopped`），这正是
    /// 「关掉之后还在涨时间」那个 bug 的判据。
    pub fn is_terminal(self) -> bool {
        !self.is_running()
    }

    /// 进程是否仍在后台存活（终态为 false）。
    pub fn is_alive(self) -> bool {
        self.is_running()
    }

    /// 是否为**进程级**失败：超时 / 被中断 / 启动失败。
    ///
    /// **不含"命令以非零码退出"**。非零退出经常是正常结果（`grep` 无匹配 = 1、
    /// `diff` 有差异 = 1、`test` 条件不成立 = 1），把它当失败会让界面把一次成功的
    /// 查询标成红叉。退出码本身仍会在标题行上显示（`exit 1`），信息不丢失。
    pub fn is_process_failure(self) -> bool {
        matches!(self, Self::TimedOut | Self::Interrupted | Self::Failed)
    }

    /// 命令是否以非零码退出（跑完了，但退出码不是 0）。
    ///
    /// 与 [`Self::is_process_failure`] 分开：它驱动的只是"用中性色显示退出码"，
    /// 不驱动红色失败标记。
    pub fn is_nonzero_exit(self) -> bool {
        matches!(self, Self::Exited { code } if code.is_some_and(|code| code != 0))
    }

    /// 退出码（只有 `Exited`）。
    pub fn exit_code(self) -> Option<i32> {
        match self {
            Self::Exited { code } => code,
            _ => None,
        }
    }

    /// 稳定状态字符串（与结果 JSON 的 `process_state` 一致）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Exited { .. } => "exited",
            Self::Stopped => "stopped",
            Self::TimedOut => "timed_out",
            Self::Interrupted => "interrupted",
            Self::Failed => "failed",
        }
    }

    /// 由 `agent_process.state` 的稳定字符串还原（历史重载用）。
    ///
    /// 未知值按 [`Self::Interrupted`] 保守处理：宁可显示「结果未知」，
    /// 也不把一条来历不明的记录伪装成正常跑完。
    pub fn from_stored(state: &str, exit_code: Option<i32>) -> Self {
        match state {
            "starting" => Self::Starting,
            "running" => Self::Running,
            "exited" => Self::Exited { code: exit_code },
            "stopped" => Self::Stopped,
            "timed_out" => Self::TimedOut,
            "failed" => Self::Failed,
            "interrupted" => Self::Interrupted,
            _ => Self::Interrupted,
        }
    }
}

/// `exec_command` 的展示视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandView {
    /// 模型见到的进程会话 ID（技术 ID 只在详情里出现，不做卡片标题）。
    pub process_session_id: Option<u64>,
    pub command: String,
    pub cwd: String,
    pub tty: bool,
    pub state: ProcessStateView,
    /// 本次调用已停住的耗时（毫秒）；运行中或旧记录为 None。
    pub duration_ms: Option<u64>,
    /// 尾部输出窗口（最近 [`COMMAND_PREVIEW_LINES`] 行；变化检测用，不直接渲染）。
    pub output_preview: Vec<String>,
    /// 是否还有更多保留输出（展开可见）。
    pub truncated: bool,
    /// 被淘汰的字节数（> 0 时明确提示 Earlier output discarded）。
    pub dropped_bytes: u64,
    /// 保留的完整尾部输出（详情展开用）。
    pub output_tail: String,
    /// 起止时刻（毫秒；时长由事件 tick 提供 now_ms 计算，渲染层不取时钟）。
    pub started_at_ms: Option<i64>,
    pub ended_at_ms: Option<i64>,
}

/// `write_stdin` 本次调用的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractionAction {
    /// 空 `chars`：只读取后续输出。
    ReadOutput,
    /// 非空 `chars`：写入 stdin。
    SendInput,
    /// `terminate: true`：显式停止进程。
    StopCommand,
}

impl InteractionAction {
    /// 稳定动作值（结果 JSON / 视觉判断共用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOutput => "read",
            Self::SendInput => "send",
            Self::StopCommand => "stop",
        }
    }
}

/// `write_stdin` 的展示视图：**该次调用**的快照，不随最新进程缓冲变化。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInteractionView {
    pub action: InteractionAction,
    pub process_session_id: u64,
    /// 关联的原命令（来自本次结果）。
    pub command: String,
    /// 输入预览（已限长、换行已转义）；空写为 None。
    pub input_preview: Option<String>,
    /// 本次返回的输出（原始文本，行切分在渲染层按宽度做）。
    pub output: String,
    pub state: ProcessStateView,
    pub exit_code: Option<i32>,
    /// 本次调用已停住的耗时（毫秒）；旧记录缺失为 None。
    pub duration_ms: Option<u64>,
    pub truncated: bool,
    pub dropped_bytes: u64,
}

/// 计划步骤的展示状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStepView {
    Pending,
    InProgress,
    Completed,
}

impl From<PlanStepStatus> for PlanStepView {
    fn from(status: PlanStepStatus) -> Self {
        match status {
            PlanStepStatus::Pending => Self::Pending,
            PlanStepStatus::InProgress => Self::InProgress,
            PlanStepStatus::Completed => Self::Completed,
        }
    }
}

/// `update_todo` 的展示视图：该次提交的快照（历史卡片不倒改成最新计划）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSnapshotView {
    /// 本次提交的修订号。
    pub revision: u64,
    pub explanation: Option<String>,
    pub steps: Vec<(String, PlanStepView)>,
}

impl PlanSnapshotView {
    /// 已完成步骤数（只认 completed）。
    pub fn completed(&self) -> usize {
        self.steps
            .iter()
            .filter(|(_, status)| *status == PlanStepView::Completed)
            .count()
    }

    /// 是否为空计划（清空语义）。
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// 由规范化快照构造（结算与重载共用）。
    pub fn from_snapshot(snapshot: &PlanSnapshot) -> Self {
        Self {
            revision: snapshot.revision,
            explanation: snapshot.explanation.clone(),
            steps: snapshot
                .steps
                .iter()
                .map(|step| (step.step.clone(), PlanStepView::from(step.status)))
                .collect(),
        }
    }
}

/// 一道题的作答展示数据（`ask` 卡片；不含选项与 preview）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskAnsweredView {
    /// 题目稳定 id（用于按 id 回填答案）。
    pub id: String,
    /// 题目标签（短标题）。
    pub header: String,
    /// 完整题干。
    pub question: String,
    /// 勾选项在前、手写文本在最后（已去重）。
    pub answers: Vec<String>,
    /// Submit Tab 中为该题填写的可选备注。
    pub note: Option<String>,
}

/// `ask` 的展示视图：该次提问的题面与答案（自包含，卡片不需要再读参数）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskDetailView {
    /// 按提问顺序的作答记录。
    pub questions: Vec<AskAnsweredView>,
    /// 异步提问（`ask_async`）且尚未作答时为 true。
    pub pending: bool,
    /// 本轮 QA 底部的可选总备注。
    pub overall_note: Option<String>,
}

impl AskDetailView {
    /// 由工具的作答结果构造（实时结算路径）。
    pub fn from_answered(questions: &[crate::chat::tools::AnsweredQuestion]) -> Self {
        Self {
            questions: questions
                .iter()
                .map(|question| AskAnsweredView {
                    id: question.id.clone(),
                    header: question.header.clone(),
                    question: question.question.clone(),
                    answers: question.answers.clone(),
                    note: question.note.clone(),
                })
                .collect(),
            pending: false,
            overall_note: None,
        }
    }

    /// 由完整 `ask` 结果构造（实时结算路径，含总备注）。
    pub fn from_result(result: &crate::chat::tools::AskResult) -> Self {
        let mut view = Self::from_answered(&result.questions);
        view.overall_note = result.overall_note.clone();
        view
    }

    /// 由 `ask_async` 已登记题目构造待答视图（刚调用时 answers 为空、pending=true）。
    pub fn from_async_questions(questions: &[crate::chat::tools::ask::AskQuestion]) -> Self {
        Self {
            questions: questions
                .iter()
                .map(|question| AskAnsweredView {
                    id: question.id.clone(),
                    header: question.header.clone(),
                    question: question.question.clone(),
                    answers: Vec::new(),
                    note: None,
                })
                .collect(),
            pending: true,
            overall_note: None,
        }
    }

    /// 用户已作答并注入：把 pending 标为 false，保留题目顺序。
    pub fn mark_answered(&mut self) -> bool {
        if !self.pending {
            return false;
        }
        self.pending = false;
        true
    }

    /// 按 id 写回结构化答案（保持题目原序；未答的题保留空数组）。
    pub fn apply_answers(&mut self, answers: &crate::chat::tools::AskAnswers) -> bool {
        self.apply_submission(&crate::chat::tools::AskSubmission::from_answers(
            answers.clone(),
        ))
    }

    /// 写回完整作答载荷（每题答案、备注与总备注），并标记已作答。
    pub fn apply_submission(&mut self, submission: &crate::chat::tools::AskSubmission) -> bool {
        let mut changed = self.pending;
        for question in &mut self.questions {
            if let Some(found) = submission.answers.get(&question.id)
                && question.answers != *found
            {
                question.answers = found.clone();
                changed = true;
            }
            let note = submission
                .notes
                .get(&question.id)
                .map(|note| note.trim())
                .filter(|note| !note.is_empty())
                .map(str::to_string);
            if question.note != note {
                question.note = note;
                changed = true;
            }
        }
        let overall_note = submission
            .overall_note
            .as_deref()
            .map(str::trim)
            .filter(|note| !note.is_empty())
            .map(str::to_string);
        if self.overall_note != overall_note {
            self.overall_note = overall_note;
            changed = true;
        }
        self.pending = false;
        changed
    }

    /// 由落库结果 JSON 还原；非 `ask` 结果或字段缺失返回 None（沿用旧记录兜底策略）。
    pub fn from_result_json(result_json: Option<&str>) -> Option<Self> {
        let value: Value = serde_json::from_str(result_json?).ok()?;
        Self::from_value(&value)
    }

    /// 由已解析的结果 JSON 构造（`ToolDetailView::from_result_json` 共用）。
    fn from_value(value: &Value) -> Option<Self> {
        let tool = value.get("tool").and_then(Value::as_str)?;
        if tool != "ask" && tool != crate::chat::tools::ask::ASK_ASYNC_TOOL {
            return None;
        }
        let entries = value.get("questions")?.as_array()?;
        let pending = value.get("tool").and_then(Value::as_str) == Some("ask_async");
        let mut questions = Vec::with_capacity(entries.len());
        for entry in entries {
            let answers = entry
                .get("answers")?
                .as_array()?
                .iter()
                .map(|answer| answer.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()?;
            questions.push(AskAnsweredView {
                id: entry
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                header: entry.get("header")?.as_str()?.to_string(),
                question: entry.get("question")?.as_str()?.to_string(),
                answers,
                note: entry
                    .get("note")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
        Some(Self {
            questions,
            pending,
            overall_note: value
                .get("overall_note")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }
}

mod mcp;
mod skill;
mod web_search;
pub use mcp::{McpDetailView, McpImageView};
pub use skill::SkillDetailView;
pub use web_search::{MAX_RESULT_LINE_CHARS, WebSearchDetailView};

/// `change_directory` 工具的展示视图（实时结算与历史重载共用同一解码口径）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CwdToolDetailView {
    pub from: String,
    pub to: String,
    pub changed: bool,
    pub reason: Option<String>,
    /// 显式 `change_directory` 实际返回给模型的目录反馈片段（仅 `changed=true` 且非合成步骤有值）。
    pub context_update_text: Option<String>,
}

/// 从父写工具 `result_json` 解析写前自动切目录确认随模型反馈送达的关联片段 `(synthetic_call_id, text)`。
pub fn parse_auto_cwd_update(result_json: Option<&str>) -> Option<(String, String)> {
    let raw = result_json?;
    if !raw.contains("auto_cwd_update") {
        return None;
    }
    let value = serde_json::from_str::<Value>(raw).ok()?;
    let obj = value.get("auto_cwd_update")?.as_object()?;
    let synthetic_call_id = obj.get("synthetic_call_id")?.as_str()?.trim().to_string();
    let text = obj.get("text")?.as_str()?.trim().to_string();
    if synthetic_call_id.is_empty() || text.is_empty() {
        return None;
    }
    Some((synthetic_call_id, text))
}

impl CwdToolDetailView {
    /// 由已解析的结果 JSON 构造（`ToolDetailView::from_result_json` 共用）。
    pub fn from_value(value: &Value) -> Option<Self> {
        if value.get("tool").and_then(Value::as_str)? != "change_directory" {
            return None;
        }
        let from = value.get("from")?.as_str()?.to_string();
        let to = value.get("to")?.as_str()?.to_string();
        let changed = value
            .get("changed")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| from != to);
        let reason = value
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        let context_update_text = value
            .get("context_update_text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        Some(Self {
            from,
            to,
            changed,
            reason,
            context_update_text,
        })
    }
}

/// `enter_plan` / `request_build` 系统工具的展示视图（实时结算与历史重载共用同一解码口径）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkModeToolDetailView {
    EnterPlan {
        bound_docs: Vec<String>,
        reason: Option<String>,
    },
    RequestBuild {
        title: String,
        files: Vec<String>,
        proposal: Option<String>,
        content_version: Option<String>,
    },
}

impl WorkModeToolDetailView {
    /// 从结果 JSON 还原；仅识别 `enter_plan` / `request_build`。
    pub fn from_value(value: &Value) -> Option<Self> {
        let tool = value.get("tool").and_then(Value::as_str)?;
        let str_list = |key: &str| -> Vec<String> {
            value
                .get(key)
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        let opt_str = |key: &str| -> Option<String> {
            value
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        match tool {
            crate::chat::work_mode::ENTER_PLAN_TOOL
            | crate::chat::work_mode::BIND_PLAN_DOCS_TOOL => {
                // 仅当结果 JSON 包含结构化字段时解码；旧历史仅有 `summary` 时返回 None，
                // 让渲染器从 `arguments_json` 抽取 `bound_docs`/`reason` 兜底。
                if value.get("bound_docs").is_none() && value.get("reason").is_none() {
                    return None;
                }
                Some(Self::EnterPlan {
                    bound_docs: str_list("bound_docs"),
                    reason: opt_str("reason"),
                })
            }
            crate::chat::work_mode::REQUEST_BUILD_TOOL => {
                if value.get("title").is_none()
                    && value.get("files").is_none()
                    && value.get("proposal").is_none()
                {
                    return None;
                }
                Some(Self::RequestBuild {
                    title: opt_str("title").unwrap_or_default(),
                    files: str_list("files"),
                    proposal: opt_str("proposal"),
                    content_version: opt_str("content_version"),
                })
            }
            _ => None,
        }
    }
}

/// 工具详情视图：进程/计划/提问走各自快照，文件工具走**已解码的差异**，
/// `search` 走可复制的命中行，`web_search` 走查询词与结果窗口。
///
/// 文件分支与摘要并存：摘要回答"哪个文件、多少行"，详情回答"哪几行变成什么"；
/// `search` 的摘要回答搜了什么/命中多少，详情回答具体命中行。
// `ToolCallView.detail` 已是 `Option<Box<ToolDetailView>>`，外层已装箱，内层变体无需二次堆分配。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolDetailView {
    Command(CommandView),
    Interaction(ProcessInteractionView),
    Plan(PlanSnapshotView),
    File(super::file_diff::FileDiffDetailView),
    Ask(AskDetailView),
    Subagent(SubagentDetailView),
    Hybrid(HybridToolDetailView),
    External(ExternalToolDetailView),
    Search(SearchDetailView),
    Mcp(McpDetailView),
    Skill(SkillDetailView),
    WebSearch(WebSearchDetailView),
    Cwd(CwdToolDetailView),
    WorkMode(WorkModeToolDetailView),
}

/// `search` 的单条命中：文件、1-based 行号与命中行文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatchView {
    pub path: String,
    pub line: usize,
    pub text: String,
    /// 该行是否因超长被搜索层截断（末尾补 `…` 提示）。
    pub line_truncated: bool,
}

/// `search` 的结果详情：命中行列表与结果级截断标记。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchDetailView {
    pub matches: Vec<SearchMatchView>,
    pub truncated: bool,
    pub files_scanned: usize,
}

impl SearchDetailView {
    /// 由落库结果 JSON 还原；不是 search 结果或缺少 `matches` 数组时返回 None。
    pub fn from_value(value: &Value) -> Option<Self> {
        if value.get("tool").and_then(Value::as_str)? != "search" {
            return None;
        }
        let entries = value.get("matches")?.as_array()?;
        let mut matches = Vec::with_capacity(entries.len());
        for entry in entries {
            matches.push(SearchMatchView {
                path: entry.get("path")?.as_str()?.to_string(),
                line: usize::try_from(entry.get("line")?.as_u64()?).ok()?,
                text: entry
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                line_truncated: entry
                    .get("line_truncated")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });
        }
        Some(Self {
            matches,
            truncated: value
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            files_scanned: value
                .get("files_scanned")
                .and_then(Value::as_u64)
                .map_or(0, |count| usize::try_from(count).unwrap_or(usize::MAX)),
        })
    }
}

pub use super::hybrid_view::HybridToolDetailView;
/// 外部 ACP Agent 自己发起的工具调用（`ToolCall` transcript item）的展示视图。
///
/// 外部 Agent 的工具名、参数与输出由 ACP 给出，不是 lx 的原生工具；这里只保留
/// 标题、工具类别、状态与输出，渲染层按主历史的工具卡片规则排版。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalToolDetailView {
    /// ACP `tool_call.title`（如 `Edit src/lib.rs`）。
    pub title: String,
    /// ACP `tool_call.kind`（`read` / `edit` / `execute` / `search` / ...）。
    pub kind: Option<String>,
    /// ACP `tool_call.status` 原文。
    pub status: String,
    /// 已累积的工具输出；None 表示尚未输出。
    pub output: Option<String>,
}

pub use super::subagent_view::SubagentDetailView;

impl ToolDetailView {
    /// 参数阶段即生成的卡片详情（MCP / Skill / 子 agent / Hybrid / 联网搜索）：
    /// 当工具因失败或取消而未产出结算详情（`detail == None`）时，保留已有视图以继续展示入参。
    pub const fn preserves_on_empty_settle(&self) -> bool {
        matches!(
            self,
            Self::Mcp(_)
                | Self::Skill(_)
                | Self::Subagent(_)
                | Self::Hybrid(_)
                | Self::WebSearch(_)
        )
    }

    /// 由进程结果构造（`exec_command` 与 `write_stdin` 共用同一份形状解析）。
    pub fn from_process(result: &ProcessResult) -> Self {
        let state = ProcessStateView::from(result.state.clone());
        match result.kind {
            ProcessResultKind::ExecCommand => Self::Command(CommandView {
                process_session_id: Some(result.session_id),
                command: result.command.clone(),
                cwd: result.cwd.clone(),
                tty: result.tty,
                state,
                duration_ms: Some(result.wall_time_ms),
                output_preview: preview_lines(&result.output),
                truncated: result.truncated,
                dropped_bytes: result.dropped_bytes,
                output_tail: result.output.clone(),
                started_at_ms: None,
                ended_at_ms: None,
            }),
            ProcessResultKind::WriteStdin => {
                let action = if result.terminate {
                    InteractionAction::StopCommand
                } else if result.wrote_input {
                    InteractionAction::SendInput
                } else {
                    InteractionAction::ReadOutput
                };
                Self::Interaction(ProcessInteractionView {
                    action,
                    process_session_id: result.session_id,
                    command: result.command.clone(),
                    input_preview: result.input.clone(),
                    output: result.output.clone(),
                    state,
                    exit_code: result.exit_code,
                    duration_ms: Some(result.wall_time_ms),
                    truncated: result.truncated,
                    dropped_bytes: result.dropped_bytes,
                })
            }
        }
    }

    /// 工具结果 + 调用参数（MCP、Skill、Hybrid 与联网搜索卡片需要两者；其余工具只看结果体）。
    pub fn from_tool(result_json: Option<&str>, arguments_json: &str) -> Option<Self> {
        McpDetailView::from_parts(result_json, arguments_json)
            .map(Self::Mcp)
            .or_else(|| {
                result_json
                    .and_then(|json| SkillDetailView::from_result_json(json, arguments_json))
                    .map(Self::Skill)
            })
            .or_else(|| {
                WebSearchDetailView::from_parts(result_json, arguments_json).map(Self::WebSearch)
            })
            .or_else(|| {
                Self::from_result_json(result_json).map(|detail| match detail {
                    Self::Hybrid(mut view) => {
                        view.merge_arguments(arguments_json);
                        Self::Hybrid(view)
                    }
                    other => other,
                })
            })
    }

    /// 由落库结果 JSON 还原（历史重载路径；形状不符返回 None）。
    pub fn from_result_json(result_json: Option<&str>) -> Option<Self> {
        let value: Value = serde_json::from_str(result_json?).ok()?;
        if value.get("kind").and_then(Value::as_str) == Some("mcp") {
            return McpDetailView::from_parts(Some(result_json?), "").map(Self::Mcp);
        }
        match value.get("tool").and_then(Value::as_str)? {
            tool if crate::chat::plan::is_todo_tool_name(tool) => {
                let snapshot = PlanSnapshot::from_json(&value)?;
                Some(Self::Plan(PlanSnapshotView::from_snapshot(&snapshot)))
            }
            "exec_command" => Some(Self::Command(CommandView {
                process_session_id: value.get("session_id").and_then(Value::as_u64),
                command: value.get("command")?.as_str()?.to_string(),
                cwd: value
                    .get("cwd")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                tty: value.get("tty").and_then(Value::as_bool).unwrap_or(false),
                state: state_view_of(&value),
                duration_ms: wall_time_ms(&value),
                output_preview: preview_lines(
                    value.get("output").and_then(Value::as_str).unwrap_or(""),
                ),
                truncated: value
                    .get("truncated")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                dropped_bytes: value
                    .get("dropped_bytes")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                output_tail: value
                    .get("output")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                started_at_ms: None,
                ended_at_ms: None,
            })),
            "write_stdin" => {
                let terminate = value
                    .get("terminate")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let input = value
                    .get("input")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                    .map(str::to_string);
                let action = if terminate {
                    InteractionAction::StopCommand
                } else if input.is_some() {
                    InteractionAction::SendInput
                } else {
                    InteractionAction::ReadOutput
                };
                Some(Self::Interaction(ProcessInteractionView {
                    action,
                    process_session_id: value.get("session_id").and_then(Value::as_u64)?,
                    command: value
                        .get("command")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    input_preview: input,
                    output: value
                        .get("output")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    state: state_view_of(&value),
                    exit_code: value
                        .get("exit_code")
                        .and_then(Value::as_i64)
                        .and_then(|code| i32::try_from(code).ok()),
                    duration_ms: wall_time_ms(&value),
                    truncated: value
                        .get("truncated")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    dropped_bytes: value
                        .get("dropped_bytes")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                }))
            }
            "ask" | "ask_async" => Some(Self::Ask(AskDetailView::from_value(&value)?)),
            "spawn_agent" | "send_input" | "interrupt_agent" | "resume_agent" | "wait_agent"
            | "close_agent" | "list_agents" | "cancel_agent_input" => Some(Self::Subagent(
                SubagentDetailView::from_outcome_value(&value)?,
            )),
            crate::chat::hybrid::HYBRID_TOOL_NAME => Some(Self::Hybrid(
                HybridToolDetailView::from_outcome_value(&value)?,
            )),
            "search" => Some(Self::Search(SearchDetailView::from_value(&value)?)),
            "glob" => {
                let paths = value.get("paths").and_then(Value::as_array)?;
                let matches = paths
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|p| SearchMatchView {
                        path: p.to_string(),
                        line: 0,
                        text: String::new(),
                        line_truncated: false,
                    })
                    .collect();
                Some(Self::Search(SearchDetailView {
                    matches,
                    truncated: value
                        .get("truncated")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    files_scanned: value
                        .get("files_scanned")
                        .and_then(Value::as_u64)
                        .and_then(|n| usize::try_from(n).ok())
                        .unwrap_or(0),
                }))
            }
            "read" => SkillDetailView::from_result_json(result_json?, "{}").map(Self::Skill),
            "web_search" => Some(Self::WebSearch(WebSearchDetailView::from_parts(
                Some(result_json?),
                "{}",
            )?)),
            "change_directory" => Some(Self::Cwd(CwdToolDetailView::from_value(&value)?)),
            crate::chat::work_mode::ENTER_PLAN_TOOL
            | crate::chat::work_mode::BIND_PLAN_DOCS_TOOL
            | crate::chat::work_mode::REQUEST_BUILD_TOOL => {
                Some(Self::WorkMode(WorkModeToolDetailView::from_value(&value)?))
            }
            _ => None,
        }
    }

    /// 文件工具的差异详情（结算与重载共用同一解码入口）。
    ///
    /// 坏文件详情在解码内部局部降级为 `Unavailable`，只有**完全**不是文件结果时才返回
    /// None（此时调用方沿用原两行摘要）。
    pub fn file_detail(result_json: Option<&str>) -> Option<Self> {
        let value: Value = serde_json::from_str(result_json?).ok()?;
        if !super::file_diff::has_file_detail(&value) {
            return None;
        }
        super::file_diff::FileDiffDetailView::from_result_json(Some(result_json?)).map(Self::File)
    }
}

/// 结果 JSON 的 `process_state` → 视图状态（未知按 Interrupted）。
fn state_view_of(value: &Value) -> ProcessStateView {
    match value.get("process_state").and_then(Value::as_str) {
        Some("starting") => ProcessStateView::Starting,
        Some("running") => ProcessStateView::Running,
        Some("exited") => ProcessStateView::Exited {
            code: value
                .get("exit_code")
                .and_then(Value::as_i64)
                .and_then(|code| i32::try_from(code).ok()),
        },
        Some("stopped") => ProcessStateView::Stopped,
        Some("timed_out") => ProcessStateView::TimedOut,
        Some("failed") => ProcessStateView::Failed,
        _ => ProcessStateView::Interrupted,
    }
}

/// 结果 JSON 的 `wall_time_seconds` → 毫秒（旧记录缺失为 None）。
fn wall_time_ms(value: &Value) -> Option<u64> {
    value
        .get("wall_time_seconds")
        .and_then(Value::as_f64)
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .map(|seconds| (seconds * 1_000.0).round() as u64)
}

/// 尾部输出预览：最近 [`COMMAND_PREVIEW_LINES`] 个非末尾空行。
pub fn preview_lines(output: &str) -> Vec<String> {
    let mut lines: Vec<String> = output
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect();
    // 末尾换行会产生一个空行：去掉它，避免预览少显示一行真实内容。
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let start = lines.len().saturating_sub(COMMAND_PREVIEW_LINES);
    lines.split_off(start)
}

#[cfg(test)]
mod tests;

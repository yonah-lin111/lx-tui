//! 输入框上方那一行：动态任务/阶段文案（含 token 计数）/ 「回到底部」控件。
//!
//! 纯渲染 + 纯几何：布局、绘制与命中共享同一矩形口径；只读 `Lx`、只写 lx 页网格。
//! 该行贴在输入框上沿、与输入框同宽；没有内容时整行不占位。
//!
//! **优先级：loading > 回到底部**（`↓ jump to bottom` 在被挤出时让位——用户此刻
//! 视线在输入框）。提示类反馈已全部改走 main content 的 toast（见
//! `app::update::chat::show_lx_hint`），这一行不再承载临时提示。
//!
//! **loading 文案**：由 [`activity_label`] 只读派生——会话计划有 `in_progress` 步骤时
//! 显示该步骤原文；否则按当前 assistant 的真实阶段显示 `Thinking...` /
//! `Running tools...` / `Waiting for agents...` / `Working...`。`wait_agent` 的
//! Pending/Running 工具优先显示等待子 agent，而不是泛化的 Running tools。
//! 文案带**从左到右的扫描高亮**：窗口外的字符用次要色（dim），3 字符宽的窗口内
//! 用当前帧色（按 Native 标签的 4 档渐变 `218 → 182 → 153 → 117` 循环，每
//! `LOADING_FRAME_INTERVAL` 换一档），走出末尾后从左侧重新进入。
//!
//! **统计优先**：括号里的统计先占位（`(3s · ↓320 tok)`，静态 dim、不参与扫描），
//! 文字只用剩余宽度并在尾部加 `…`；因此长 todo 永远不会挤掉耗时/token。统计自身
//! 都放不下时（W<S）文字整体隐藏、统计按列裁切可见前缀，绝不越界或换行。

use ratatui::layout::Rect;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::{
    AssistantStepView, ChatMessageView, Lx, LxChat, PlanStepView, RequestState, ToolDetailView,
    ToolStatus,
};
use crate::ui::{style, text};

use super::Grid;

/// 聊天栏高度（一行）。
pub(crate) const HEIGHT: u16 = 1;
/// 右侧控件与栏右缘之间的空档（列）。
const RIGHT_PAD: u16 = 1;
/// 箭头与说明文字之间的空档（列）。
const HINT_GAP: u16 = 1;
/// 扫描高亮窗口宽度（字符）。
const SCAN_WINDOW: usize = 3;
/// loading 文案与括号统计之间的空档（列）。
const STATS_GAP: u16 = 1;

/// 是否显示聊天栏：流中/压缩中（loading）、上滚未跟随底部，或后台任务面板的内容区
/// 未处于底部（回到底部控件）。
///
/// **后台任务面板打开时只画「回到底部」**：这一行属于上方内容区（`Processes` 输出 /
/// `Agents` 详情），loading 与消息列表无关，因此面板打开时不再显示 loading。
pub(super) fn visible(lx: &Lx) -> bool {
    if lx.task.is_some() {
        return task_loading(lx).is_some() || jump_visible(lx);
    }
    if !super::history::has_history(lx) {
        return false;
    }
    loading_visible(lx) || !lx.chat.follow_bottom
}

/// 后台面板编辑态 / 压缩态的 loading：文案、呼吸帧与可选的本次耗时。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TaskLoading {
    pub label: String,
    pub frame: usize,
    /// 详情压缩的本次耗时（毫秒）；其它 loading 为 None。
    pub elapsed_ms: Option<i64>,
}

/// 后台面板目标的 loading：BTW 当前线程 / Agents 当前子 agent。
///
/// 压缩中在**列表态与编辑态都显示**：目标就是上方正在展示的详情，不会出现
/// “没有指代”的加载行；其余任务 loading 仍只在编辑态显示。
pub(super) fn task_loading(lx: &Lx) -> Option<TaskLoading> {
    if lx.is_btw_tab()
        && let Some(thread) = lx.btw.active_thread()
        && thread.compact.is_running()
    {
        return Some(TaskLoading {
            label: if thread.compact.running_report {
                text::chat::REPORTING_LABEL
            } else {
                text::chat::COMPACTING_LABEL
            }
            .to_string(),
            frame: thread.chat.loading_frame,
            elapsed_ms: thread.compact.elapsed_ms,
        });
    }
    if let Some(run) = lx
        .task
        .as_ref()
        .filter(|page| page.tab == crate::app::state::TaskTab::Agents)
        .and_then(|page| page.detail_agent_index(&lx.agents))
        .and_then(|index| lx.agents.runs.get(index))
        && run.compact.is_running()
    {
        return Some(TaskLoading {
            label: if run.compact.running_report {
                text::chat::REPORTING_LABEL
            } else {
                text::chat::COMPACTING_LABEL
            }
            .to_string(),
            frame: run.chat.loading_frame,
            elapsed_ms: run.compact.elapsed_ms,
        });
    }
    if lx.btw_editing()
        && let Some(thread) = lx.btw.active_thread()
        && thread.is_loading()
    {
        return Some(TaskLoading {
            label: activity_label_for_chat(&thread.chat).text(),
            frame: thread.chat.loading_frame,
            elapsed_ms: None,
        });
    }
    if lx.agents_editing()
        && let Some(run) = lx
            .agent_edit_id()
            .and_then(|agent_id| lx.agents.by_agent(agent_id))
        && run.is_running()
    {
        return Some(TaskLoading {
            label: activity_label_for_chat(&run.chat).text(),
            frame: run.chat.loading_frame,
            elapsed_ms: None,
        });
    }
    None
}

/// 是否需要画 loading 段：主轮次在途（提交/流式/收尾）或 `/compact` 正在执行。
///
/// 压缩期间聊天请求是空闲的（没有 assistant 流），但它同样是一个要等几秒以上的
/// 后台动作；用户要求这一行必须给出可见反馈，因此与流中同档显示。
///
/// **`ask` 等待作答 / 后台任务面板打开时一律不画**：前者是用户在思考（计时与
/// loading 都该冻结），后者这一行只承载「回到底部」。
///
/// **后台任务 / 子 agent 单独运行**时，只要主 agent 不是被用户显式停止，
/// 就继续显示等待 loading；用户按 Esc 停止主 agent 后不再显示（它们仍在底部状态行计数）。
/// 外部 ACP agent 仍在跑时始终保留 loading 与 Esc 停止提示。
fn loading_visible(lx: &Lx) -> bool {
    if lx.ask.is_some() || lx.task.is_some() {
        return false;
    }
    if lx.compact.is_running() {
        return true;
    }
    if lx.external_agents.running_count() > 0 {
        return true;
    }
    if lx.chat.main_stopped {
        return false;
    }
    lx.chat.status.streaming || lx.chat.request.is_busy() || has_running_agents(lx)
}

/// 本会话仍有子 agent 在跑。
fn has_running_agents(lx: &Lx) -> bool {
    lx.agents.runs.iter().any(|run| run.is_running())
}

/// 是否需要画「回到底部」控件。
///
/// 后台任务面板打开时按**当前页签的上方内容区**是否触底判定（`Processes` 输出偏移 /
/// `Agents` 详情 `follow`）；否则要求有历史且上滚未跟随底部。
fn jump_visible(lx: &Lx) -> bool {
    if let Some(page) = lx.task.as_ref() {
        return !page.is_at_bottom(lx);
    }
    super::history::has_history(lx) && !lx.chat.follow_bottom
}

/// 由输入框矩形推导聊天栏矩形（贴其上沿）；上方空间不足时 None。
pub(super) fn rect(area: Rect, input: Rect) -> Option<Rect> {
    (input.y >= area.y.saturating_add(HEIGHT))
        .then(|| Rect::new(input.x, input.y - HEIGHT, input.width, HEIGHT))
}

/// 回到底部控件矩形（未跟随底部、**无临时提示**且空间足够时）；供命中与测试。
pub(crate) fn jump_bottom_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    // 控件不画时命中区也必须一起消失，否则会出现"看不见却能点"的穿透。
    if !jump_visible(lx) {
        return None;
    }
    jump_rect(bar_rect(area, lx)?)
}

/// 聊天栏所在行矩形：贴输入框上沿；`ask` 面板激活时贴面板上沿（`layout().input`
/// 此时为 None，只有 `ask` 矩形）。
fn bar_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    let layout = super::layout(area, lx);
    rect(area, layout.input.or(layout.ask).or(layout.task_list)?)
}

/// 栏内「回到底部」控件矩形（整体右对齐）。
///
/// 优先「箭头 + 空档 + 说明」；宽度只够箭头时退回纯箭头；再窄返回 None。
fn jump_rect(bar: Rect) -> Option<Rect> {
    let arrow = u16::try_from(text::LX_JUMP_BOTTOM.width()).unwrap_or(u16::MAX);
    let hint = u16::try_from(text::LX_JUMP_BOTTOM_HINT.width()).unwrap_or(u16::MAX);
    let width = arrow
        .saturating_add(HINT_GAP)
        .saturating_add(hint)
        .saturating_add(RIGHT_PAD);
    if bar.width >= width {
        let inner = arrow.saturating_add(HINT_GAP).saturating_add(hint);
        return Some(Rect::new(bar.right() - RIGHT_PAD - inner, bar.y, inner, 1));
    }
    (bar.width > arrow + RIGHT_PAD)
        .then(|| Rect::new(bar.right() - RIGHT_PAD - arrow, bar.y, arrow, 1))
}

/// 输入框上方那一行的展示文案（只读派生，不缓存）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ActivityLabel<'a> {
    /// `/compact` 正在执行：摘要请求没有流式输出，优先级最高（此时聊天必然空闲）。
    Compacting,
    /// 当前流式请求正在退避重试（优先级高于 Todo/Thinking/Working）。
    Reconnecting(String),
    /// 当前计划里第一个 `in_progress` 步骤的（已净化的）原文。
    Todo(&'a str),
    /// 当前 assistant 最后一步是开放思考块。
    Thinking,
    /// 联网搜索进行中；已解析出查询词时带现成文案（否则只有阶段词）。
    SearchingWeb(Option<String>),
    /// 当前 assistant 有 Pending/Running 工具。
    RunningTools,
    /// 子 agent 仍在后台运行（主轮次可能已经 idle）。
    WaitingAgents,
    /// 外部 ACP agent 仍在后台运行（含运行数）。
    RunningExternal(usize),
    /// 子 agent 与外部 ACP agent 同时运行（主轮次已 idle）。
    WaitingAgentsWithExternal(usize),
    /// 阶段不明确或尚未开始。
    Working,
}

impl ActivityLabel<'_> {
    /// 实际显示的文字；固定短语来自 `ui::text`，不在此硬编码。
    fn text(&self) -> String {
        match self {
            Self::Compacting => text::chat::COMPACTING_LABEL.to_string(),
            Self::Reconnecting(label) => label.clone(),
            Self::Todo(todo) => (*todo).to_string(),
            Self::Thinking => text::chat::THINKING_LABEL.to_string(),
            Self::SearchingWeb(label) => label
                .clone()
                .unwrap_or_else(|| text::chat::SEARCHING_WEB_LABEL.to_string()),
            Self::RunningTools => text::chat::RUNNING_TOOLS_LABEL.to_string(),
            Self::WaitingAgents => text::chat::WAITING_AGENTS_LABEL.to_string(),
            Self::RunningExternal(count) => {
                if *count <= 1 {
                    "Running 1 external agent...".to_string()
                } else {
                    format!("Running {count} external agents...")
                }
            }
            Self::WaitingAgentsWithExternal(count) => {
                format!("{} ({count} external)", text::chat::WAITING_AGENTS_LABEL)
            }
            Self::Working => text::chat::LOADING_LABEL.to_string(),
        }
    }
}

/// 只读派生当前要显示的任务/阶段文案。
///
/// 优先级：`/compact` 执行中 > 会话计划里的 `in_progress` 步骤 > 当前 assistant 的
/// Pending/Running 工具 > 当前 assistant 最后一步的开放思考块 > `Working...`。
/// 当前 assistant 严格按 [`RequestState::Streaming`] 的 `assistant_id` 定位——本地命令
/// 记录会追加在流式 assistant 之后，不能用 `messages.last()`。`Committing`/`Finishing`
/// 没有当前消息，因此不会读出上一轮的思考或工具阶段。
fn activity_label<'a>(lx: &'a Lx, plan_text: Option<&'a str>) -> ActivityLabel<'a> {
    if lx.compact.is_running() {
        return ActivityLabel::Compacting;
    }
    activity_label_from_chat(
        &lx.chat,
        plan_text,
        has_running_agents(lx),
        lx.external_agents.running_count(),
    )
}

/// 从任意 `LxChat` 派生阶段文案；主聊天与详情目标共用同一套判定。
fn activity_label_from_chat<'a>(
    chat: &'a LxChat,
    plan_text: Option<&'a str>,
    running_agents: bool,
    running_external: usize,
) -> ActivityLabel<'a> {
    if let Some(retry) = &chat.retry {
        return ActivityLabel::Reconnecting(text::chat::reconnecting_label(
            retry.attempt,
            retry.max_attempts,
            &retry.code,
            retry.delay_ms,
        ));
    }
    if let Some(todo) = plan_text {
        return ActivityLabel::Todo(todo);
    }
    let Some(message) = current_streaming_message(chat) else {
        return match (running_agents, running_external) {
            (true, 0) => ActivityLabel::WaitingAgents,
            (true, ext) => ActivityLabel::WaitingAgentsWithExternal(ext),
            (false, ext) if ext > 0 => ActivityLabel::RunningExternal(ext),
            (false, _) => ActivityLabel::Working,
        };
    };
    if message.tools().any(|call| {
        matches!(call.status, ToolStatus::Pending | ToolStatus::Running)
            && call.name == "wait_agent"
    }) {
        return ActivityLabel::WaitingAgents;
    }
    if running_external > 0
        && message.tools().any(|call| {
            matches!(call.status, ToolStatus::Pending | ToolStatus::Running)
                && matches!(
                    call.detail.as_deref(),
                    Some(ToolDetailView::Hybrid(view)) if view.action == "wait"
                )
        })
    {
        return ActivityLabel::RunningExternal(running_external);
    }
    // 联网搜索在跑时先报「在搜什么」：泛化的 Running tools 会丢掉这条最有用的信息。
    if let Some(call) = message.tools().find(|call| {
        matches!(call.status, ToolStatus::Pending | ToolStatus::Running)
            && call.name == crate::chat::tools::web_search::WEB_SEARCH_TOOL
    }) {
        let label = web_search_label(call);
        return ActivityLabel::SearchingWeb(label);
    }
    if message
        .tools()
        .any(|call| matches!(call.status, ToolStatus::Pending | ToolStatus::Running))
    {
        return ActivityLabel::RunningTools;
    }
    if running_agents && running_external > 0 {
        return ActivityLabel::WaitingAgentsWithExternal(running_external);
    }
    if running_agents {
        return ActivityLabel::WaitingAgents;
    }
    if running_external > 0 {
        return ActivityLabel::RunningExternal(running_external);
    }
    match message.steps.last() {
        Some(AssistantStepView::Part { part, .. }) if part.reasoning_open() => {
            ActivityLabel::Thinking
        }
        _ => ActivityLabel::Working,
    }
}

/// 目标详情 loading 的文案：不读主聊天的计划/子 agent，只看目标自身的消息流。
fn activity_label_for_chat(chat: &LxChat) -> ActivityLabel<'_> {
    activity_label_from_chat(chat, None, false, 0)
}

/// 联网搜索阶段的文案：取第一条查询词（净化后），其余条数折算成 `(+N more)`。
fn web_search_label(call: &crate::app::state::ToolCallView) -> Option<String> {
    let Some(ToolDetailView::WebSearch(view)) = call.detail.as_deref() else {
        return None;
    };
    let query = view.queries.first()?;
    Some(text::chat::searching_web_query_label(
        &text::chat::single_line_label(query),
        view.queries.len().saturating_sub(1),
    ))
}

/// 当前仍在流转的 assistant 消息。
///
/// 主聊天用 `request` 定位；BTW 线程与部分子 agent 只维护 `stream_assistant` /
/// 消息状态，没有 `RequestState::Streaming`，因此必须回退到这两处。
fn current_streaming_message(chat: &crate::app::state::LxChat) -> Option<&ChatMessageView> {
    let assistant_id = match &chat.request {
        RequestState::Streaming { assistant_id, .. } => Some(assistant_id.as_str()),
        // BTW 线程没有 request；Idle 时按 stream_assistant / 消息状态回退。
        RequestState::Idle => chat.stream_assistant.as_deref(),
        // Committing / Finishing 是本地收尾，不得回放上一轮 assistant 的阶段。
        RequestState::Committing { .. } | RequestState::Finishing { .. } => return None,
    };
    if let Some(assistant_id) = assistant_id
        && let Some(message) = chat
            .messages
            .iter()
            .find(|message| message.id == assistant_id && message.role == "assistant")
    {
        return Some(message);
    }
    if matches!(chat.request, RequestState::Idle) {
        return chat
            .messages
            .iter()
            .rev()
            .find(|message| message.role == "assistant" && message.status == "streaming");
    }
    None
}

/// 计划里第一个 `in_progress` 步骤的原文（会话级快照，跨轮保留）。
fn plan_todo(plan: Option<&crate::app::state::PlanSnapshotView>) -> Option<&str> {
    plan?
        .steps
        .iter()
        .find(|(_, status)| *status == PlanStepView::InProgress)
        .map(|(step, _)| step.as_str())
}

/// 统计优先的宽度预算（设计 §6.2/§6.3/§6.4）：返回**文字可用列数**。
///
/// - 有统计时先预留完整统计宽度 S，文字只用 `W - S - G`；
/// - 文字预算为 0 时整段不画，也不留多余间隔（统计从起点开始）；
/// - 统计自身都放不下（W<S）时文字让位，统计按剩余列裁切可见前缀；
/// - 没有统计时全部可用宽度归文字。
/// - 唯一例外是 Esc 待命：最短停止提示与完整统计不能共存时停止反馈优先，
///   文字拿到全部可用宽度，统计在剩余列安全裁切（普通 todo 不走这条路径）。
fn title_budget(available: u16, stats_width: Option<u16>, stop_armed: bool) -> u16 {
    let Some(stats_w) = stats_width else {
        return available;
    };
    let budget = available.saturating_sub(stats_w).saturating_sub(STATS_GAP);
    // 唯一例外（设计 §6.4）：Esc 待命时最短停止提示与完整统计不能共存，停止反馈优先；
    // 统计由调用方按文字尾部的剩余列安全裁切。普通 todo 不走这条路径。
    if stop_armed && budget < stop_shortest_width() {
        return available;
    }
    if available < stats_w {
        // 极窄：连统计自身都放不下，文字先完全隐藏。
        return 0;
    }
    budget
}

/// 绘制聊天栏：loading（含 token 计数）> 回到底部。
pub(super) fn draw(grid: &mut Grid, bar: Option<Rect>, lx: &Lx) {
    let Some(bar) = bar else {
        return;
    };
    if bar.width == 0 {
        return;
    }
    // 优先级：loading > 回到底部。先绘制 loading 并记录实际占用的右边界（独占），
    // 只有剩余空间能完整容纳「回到底部」控件时才绘制它，防止被挤出时残余半截文案（如 `ottom`）。
    let loading_end = if let Some(loading) = task_loading(lx) {
        Some(draw_task_loading(grid, bar, &loading))
    } else if loading_visible(lx) {
        // 计划原文先净化成单行副本（模型给的换行/Tab/控制字符不能进终端）。
        let todo = plan_todo(lx.chat.plan.as_ref()).map(text::chat::single_line_label);
        let label = activity_label(lx, todo.as_deref());
        // 统计静态 dim、不参与扫描：它回答「这轮跑了多久、大概用了多少 token」，
        // 与左侧的进行中动画是两种信息，不能一起闪。Esc 待命时同样保留（空间够时），
        // 极窄才让停止反馈优先。
        //
        // 压缩期间统计换成**本次压缩耗时**：此时聊天请求空闲，`turn_elapsed_ms` 与
        // 输出 token 都是上一轮的陈旧值，必须整段不显示（`None`）。
        let stats = if lx.compact.is_running() {
            text::chat::stream_stats_label(lx.compact.elapsed_ms, None)
        } else if lx.chat.status.streaming {
            text::chat::stream_stats_label(lx.chat.turn_elapsed_ms, lx.chat.stream_output_tokens())
        } else {
            // 主轮次 idle、只剩子 agent 在跑：上一轮的耗时/token 不能冒充本轮等待。
            None
        };
        // 压缩不能被 Esc 打断（关掉当前轮次也一样）：待命提示只在真正的流中出现。
        let stop_armed = !lx.compact.is_running() && lx.chat.stop_armed_at.is_some();
        Some(draw_loading(
            grid,
            bar,
            lx.chat.loading_frame,
            stop_armed,
            &label.text(),
            stats.as_deref(),
        ))
    } else {
        None
    };
    // 回到底部控件（仅未跟随底部且未被 loading 挤占时）。
    if jump_visible(lx)
        && let Some(button) = jump_rect(bar)
        && loading_end.is_none_or(|end| end < button.x)
    {
        let jump_style = style::chat_jump_bottom(lx.chat.jump_bottom_hover);
        grid.put_clipped(
            button.x,
            button.y,
            text::LX_JUMP_BOTTOM,
            jump_style,
            button.width,
        );
        // 说明文字在箭头右侧（宽度只够箭头时跳过）。
        let arrow = u16::try_from(text::LX_JUMP_BOTTOM.width()).unwrap_or(u16::MAX);
        let hint_x = button.x.saturating_add(arrow).saturating_add(HINT_GAP);
        if hint_x < button.right() {
            grid.put_clipped(
                hint_x,
                bar.y,
                text::LX_JUMP_BOTTOM_HINT,
                jump_style,
                button.right() - hint_x,
            );
        }
    }
}

/// 画一行 loading：扫描高亮文字 + 静态统计，各自在自己的预算内绘制；返回实际绘制结束列（独占）。
///
/// 顺序不可交换：先按统计优先算出文字预算并绘制文字，统计再紧贴**实际文字尾部**
/// 落位。这样长 todo 只会自己截断，不可能挤掉统计；也不会把短文案右对齐。
fn draw_loading(
    grid: &mut Grid,
    bar: Rect,
    loading_frame: usize,
    stop_armed: bool,
    activity: &str,
    stats: Option<&str>,
) -> u16 {
    // 左右各留 1 列空档（既有口径：左侧起点、右侧不贴边）。
    let x = bar.x.saturating_add(1);
    let limit = bar.right().saturating_sub(1);
    if x >= limit {
        return x;
    }
    let available = limit.saturating_sub(x);
    let stats_width = stats.map(|stats| u16::try_from(stats.width()).unwrap_or(u16::MAX));
    let budget = title_budget(available, stats_width, stop_armed);
    // Esc 待命：提示「再按一次停止」（按文字预算取第一条放得下的短语，对齐 opencode）；
    // 待命提示同样走扫描高亮（它也是「进行中」的提示，观感保持一致）。
    let text = if stop_armed {
        stop_phrase(budget)
    } else {
        activity
    };
    // 文字天然短于预算时不补空格：统计紧贴实际尾部（设计 §6.2 第 4 条）。
    let text_end = if budget > 0 {
        draw_scanned_label(
            grid,
            x,
            bar.y,
            x.saturating_add(budget),
            text,
            loading_frame,
        )
    } else {
        x
    };
    let Some(stats) = stats else {
        return text_end;
    };
    // 文字被整体隐藏时统计从起点开始，不留无意义的前导间隔。
    let stats_x = if text_end > x {
        text_end.saturating_add(STATS_GAP)
    } else {
        x
    };
    if stats_x >= limit {
        return text_end;
    }
    let stats_avail = limit.saturating_sub(stats_x);
    grid.put_clipped(
        stats_x,
        bar.y,
        stats,
        style::chat_loading_label(),
        stats_avail,
    );
    let stats_w = u16::try_from(stats.width()).unwrap_or(u16::MAX);
    stats_x.saturating_add(stats_w.min(stats_avail))
}

/// 按显示列宽把文案裁到 `budget` 列（尾部 `…`，`budget == 0` 返回空串）。
///
/// 复用共享的 [`crate::ui::text::truncate_to_width`]，不另造第二套截断器。
fn clip_label(label: &str, budget: u16) -> String {
    crate::ui::text::truncate_to_width(label, usize::from(budget))
}

/// 画扫描高亮文案，返回**文案结束后的列**（供紧随其后的统计段定位）。
///
/// 先按显示列宽裁切（中文不会被拆半），再用裁切后的可见文字计算扫描周期：
/// 长 todo 被截断后高亮不会因为按原文长度推进而长时间消失。
fn draw_scanned_label(
    grid: &mut Grid,
    x: u16,
    y: u16,
    limit: u16,
    label: &str,
    loading_frame: usize,
) -> u16 {
    draw_scanned_label_styled(
        grid,
        x,
        y,
        limit,
        label,
        loading_frame,
        style::chat_loading_label(),
        style::chat_loading_scan(loading_frame),
    )
}

/// 后台面板目标 loading：与主聊天同一扫描窗口，但只用默认前景色（base dim / 窗口 bold）；
/// 返回实际绘制结束列（独占）。
fn draw_task_loading(grid: &mut Grid, bar: Rect, loading: &TaskLoading) -> u16 {
    let x = bar.x.saturating_add(1);
    let limit = bar.right().saturating_sub(1);
    if x >= limit {
        return x;
    }
    // 压缩耗时与主聊天 `/compact` 同款括号统计：静态 dim，不参与扫描。
    let stats = loading
        .elapsed_ms
        .and_then(|elapsed| text::chat::stream_stats_label(Some(elapsed), None));
    let stats_width = stats
        .as_ref()
        .map(|stats| u16::try_from(stats.width()).unwrap_or(u16::MAX));
    let text_limit = match stats_width {
        Some(width) => limit.saturating_sub(width).saturating_sub(STATS_GAP),
        None => limit,
    };
    let text_end = draw_scanned_label_styled(
        grid,
        x,
        bar.y,
        text_limit.max(x),
        &loading.label,
        loading.frame,
        style::task_loading_base(),
        style::task_loading_scan(),
    );
    let Some(stats) = stats else {
        return text_end;
    };
    let stats_x = if text_end > x {
        text_end.saturating_add(STATS_GAP)
    } else {
        x
    };
    if stats_x >= limit {
        return text_end;
    }
    let stats_avail = limit.saturating_sub(stats_x);
    grid.put_clipped(
        stats_x,
        bar.y,
        &stats,
        style::task_loading_base(),
        stats_avail,
    );
    let stats_w = u16::try_from(stats.width()).unwrap_or(u16::MAX);
    stats_x.saturating_add(stats_w.min(stats_avail))
}

/// 扫描文案的通用绘制：调用方给定窗口外/窗口内样式。
fn draw_scanned_label_styled(
    grid: &mut Grid,
    x: u16,
    y: u16,
    limit: u16,
    label: &str,
    loading_frame: usize,
    base: ratatui::style::Style,
    scan: ratatui::style::Style,
) -> u16 {
    let budget = limit.saturating_sub(x);
    if budget == 0 {
        return x;
    }
    let visible = clip_label(label, budget);
    // 扫描位置：每帧前进 1 个**字符**，走出末尾后从左侧重新进入。
    let chars: Vec<char> = visible.chars().collect();
    if chars.is_empty() {
        return x;
    }
    let span = chars.len() + SCAN_WINDOW;
    let head = loading_frame % span;
    let mut cell_x = x;
    for (index, ch) in chars.iter().enumerate() {
        // 零宽字符不占列：跳过（不写入、也不推进光标）。
        let Some(cell_width) = ch.width().filter(|width| *width > 0) else {
            continue;
        };
        let cell_width = u16::try_from(cell_width).unwrap_or(u16::MAX);
        // 落笔前测宽：宽字符不能半写、也不能侵入统计区。
        if cell_x.saturating_add(cell_width) > limit {
            break;
        }
        // 窗口内：`head - SCAN_WINDOW < index <= head`（head 为窗口右端）。
        let in_window = index + SCAN_WINDOW >= head && index < head;
        let cell_style = if in_window { scan } else { base };
        grid.put_char(cell_x, y, *ch, cell_style);
        cell_x = cell_x.saturating_add(cell_width);
    }
    cell_x
}

/// Esc 待命提示短语：从长到短取第一条放得下的；都放不下时用最短的（由调用方裁剪）。
fn stop_phrase(width: u16) -> &'static str {
    let width = usize::from(width);
    text::LX_CHAT_STOP_PHRASES
        .iter()
        .find(|phrase| phrase.width() <= width)
        .copied()
        .unwrap_or_else(|| text::LX_CHAT_STOP_PHRASES[text::LX_CHAT_STOP_PHRASES.len() - 1])
}

/// 最短停止提示的显示列宽（极窄时停止反馈优先的判定阈值）。
fn stop_shortest_width() -> u16 {
    text::LX_CHAT_STOP_PHRASES
        .iter()
        .map(|phrase| u16::try_from(phrase.width()).unwrap_or(u16::MAX))
        .min()
        .unwrap_or(0)
}

/// 命中「回到底部」控件的窗格；无控件或未命中返回 None。
pub fn jump_bottom_hit(
    rects: &[(crate::tiling::PaneId, Rect)],
    state: &crate::app::state::AppState,
    column: u16,
    row: u16,
) -> Option<crate::tiling::PaneId> {
    rects.iter().find_map(|(id, rect)| {
        let target = state
            .pane_anywhere(*id)
            .filter(|pane| pane.view == crate::app::state::PaneView::Lx)?;
        let inner = state.pane_inner(*rect);
        jump_bottom_rect(inner, &target.lx)
            .filter(|area| area.contains((column, row).into()))
            .map(|_| *id)
    })
}

#[cfg(test)]
mod web_search_tests {
    use super::*;
    use crate::app::state::{
        ChatPartView, RequestKey, ToolCallView, ToolSummary, WebSearchDetailView,
    };
    use crate::chat::events::PartKind;
    use crate::tiling::PaneId;

    /// 只带一个工具步骤的流中 lx。
    fn streaming_lx(call: ToolCallView) -> Lx {
        let message = ChatMessageView {
            id: "assistant".into(),
            sequence: 0,
            kind: "chat".into(),
            role: "assistant".into(),
            status: "streaming".into(),
            turn_index: 0,
            shell: None,
            steps: vec![AssistantStepView::Tool { position: 0, call }],
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
        };
        let mut lx = Lx::new();
        lx.chat.messages.push(message);
        lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane: PaneId::alloc(),
                session: "session".into(),
                generation: 1,
            },
            assistant_id: "assistant".into(),
        };
        lx.chat.status.streaming = true;
        lx
    }

    /// 带查询词的 `web_search` 工具步骤。
    fn search_call(status: ToolStatus, queries: &[&str]) -> ToolCallView {
        ToolCallView {
            call_id: "call-web".into(),
            name: "web_search".into(),
            position: 0,
            arguments_json: "{}".into(),
            status,
            summary: Some(Box::new(ToolSummary::default())),
            error: None,
            result_json: None,
            detail: Some(Box::new(ToolDetailView::WebSearch(WebSearchDetailView {
                queries: queries.iter().map(|query| (*query).to_string()).collect(),
                search_type: "auto".into(),
                num_results: 8,
                provider: None,
                result: Vec::new(),
                result_more: 0,
                duration_ms: None,
                truncated: false,
            }))),
            model_output: None,
        }
    }

    #[test]
    fn running_web_search_wins_over_the_generic_running_tools_label() {
        let lx = streaming_lx(search_call(
            ToolStatus::Running,
            &["ratatui 0.29", "tokio 1.40"],
        ));
        assert_eq!(
            activity_label(&lx, None).text(),
            "Searching the web: \"ratatui 0.29\" (+1 more)"
        );
        let lx = streaming_lx(search_call(ToolStatus::Pending, &["ratatui 0.29"]));
        assert_eq!(
            activity_label(&lx, None).text(),
            "Searching the web: \"ratatui 0.29\""
        );
    }

    #[test]
    fn web_search_without_parsed_queries_falls_back_to_the_plain_label() {
        let mut call = search_call(ToolStatus::Running, &[]);
        call.detail = None;
        let lx = streaming_lx(call);
        assert_eq!(
            activity_label(&lx, None).text(),
            text::chat::SEARCHING_WEB_LABEL
        );
    }

    #[test]
    fn finished_web_search_does_not_claim_the_status_bar() {
        let mut lx = streaming_lx(search_call(ToolStatus::Completed, &["ratatui 0.29"]));
        if let Some(message) = lx.chat.messages.last_mut() {
            message.steps.push(AssistantStepView::Part {
                position: 1,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: String::new(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            });
        }
        assert_eq!(
            activity_label(&lx, None).text(),
            text::chat::LOADING_LABEL,
            "工具已结算：不再显示联网搜索文案"
        );
    }
}

#[cfg(test)]
mod external_tests {
    use super::*;
    use crate::app::state::ExternalAgentRunView;
    use crate::chat::hybrid::ExternalAgentStatus;

    fn external_run(id: &str, status: ExternalAgentStatus) -> ExternalAgentRunView {
        ExternalAgentRunView {
            agent_id: id.into(),
            provider: "opencode".into(),
            acp_session_id: format!("ses_{id}"),
            title: "Task".into(),
            cwd: "/tmp".into(),
            model: None,
            status,
            started_at_ms: 0,
            completed_at_ms: None,
            live_activity: None,
            last_report: None,
            error_message: None,
            chat: crate::app::state::LxChat::new(),
            available_models: Vec::new(),
        }
    }

    #[test]
    fn idle_main_with_running_external_agents_shows_count_and_esc_stop_hint() {
        let mut lx = Lx::new();
        lx.external_agents
            .runs
            .push(external_run("ext_1", ExternalAgentStatus::Running));
        assert!(loading_visible(&lx));

        let bar = Rect::new(0, 0, 60, HEIGHT);
        let mut grid = Grid::new(bar);
        draw(&mut grid, Some(bar), &lx);
        let row: String = (bar.x..bar.right())
            .map(|x| grid.cell(x, bar.y).ch)
            .collect();
        assert!(row.contains("Running 1 external agent..."), "{row:?}");

        lx.external_agents
            .runs
            .push(external_run("ext_2", ExternalAgentStatus::Running));
        let mut grid = Grid::new(bar);
        draw(&mut grid, Some(bar), &lx);
        let row: String = (bar.x..bar.right())
            .map(|x| grid.cell(x, bar.y).ch)
            .collect();
        assert!(row.contains("Running 2 external agents..."), "{row:?}");

        lx.chat.main_stopped = true;
        lx.chat.stop_armed_at = Some(std::time::Instant::now());
        assert!(loading_visible(&lx));
        let mut grid = Grid::new(bar);
        draw(&mut grid, Some(bar), &lx);
        let row: String = (bar.x..bar.right())
            .map(|x| grid.cell(x, bar.y).ch)
            .collect();
        assert!(row.contains(text::LX_CHAT_STOP_PHRASES[0]), "{row:?}");
    }
}

#[cfg(test)]
mod tests;

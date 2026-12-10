//! 输入框上方那一行：动态任务/阶段文案（含 token 计数）/ 「回到底部」控件。
//!
//! 纯渲染 + 纯几何：布局、绘制与命中共享同一矩形口径；只读 `Lx`、只写 lx 页网格。
//! 该行贴在输入框上沿、与输入框同宽；没有内容时整行不占位。
//!
//! **布局协同**：未跟随底部时回到底部按钮永不隐藏——空间充足显示完整 `↓ jump to bottom`，
//! 与 loading 冲突或窄宽度下自动降级为紧凑 `↓` 并反向约束左侧 loading 预算；绘制与
//! `jump_bottom_rect` 共享 [`resolve_bar_layout`]。提示类反馈已全部改走 main content
//! 的 toast（见 `app::update::chat::show_lx_hint`），这一行不再承载临时提示。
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

use crate::app::state::lx::chat::LoadingPhase;
use crate::app::state::{Lx, LxChat, PlanStepView};
use crate::ui::{style, text};

use super::Grid;

/// 聊天栏高度（一行）。
pub(crate) const HEIGHT: u16 = 1;
/// 左侧 loading 与栏左缘之间的空档（列）。
const LEFT_PAD: u16 = 1;
/// 右侧控件与栏右缘之间的空档（列）。
const RIGHT_PAD: u16 = 1;
/// loading 尾部与右侧回到底部按钮之间的最小空档（列）。
const JUMP_GAP: u16 = 1;
/// 箭头与说明文字之间的空档（列）。
const HINT_GAP: u16 = 1;
/// 扫描高亮窗口宽度（字符）。
const SCAN_WINDOW: usize = 3;
/// loading 文案与括号统计之间的空档（列）。
const STATS_GAP: u16 = 1;

/// loading 整块（动画文案 + 括号统计）允许占用的最大列宽：不超过容器宽度的 3/4。
fn loading_max_width(bar_width: u16) -> u16 {
    u16::try_from(usize::from(bar_width).saturating_mul(3) / 4).unwrap_or(u16::MAX)
}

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
    if lx.compact.is_running() || lx.web_report.is_some() {
        return true;
    }
    if lx.hooks.active_status_message().is_some() {
        return true;
    }
    if lx.external_agents.running_count() > 0 || lx.chat.has_running_shell() {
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

/// 回到底部控件矩形（与绘制共享同一几何求解器）；供命中与测试。
pub(crate) fn jump_bottom_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    let bar = bar_rect(area, lx)?;
    resolve_bar_layout(bar, lx).jump_rect
}

/// 聊天栏所在行矩形：贴输入框上沿；`ask` 面板激活时贴面板上沿（`layout().input`
/// 此时为 None，只有 `ask` 矩形）。
fn bar_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    let layout = super::layout(area, lx);
    rect(area, layout.input.or(layout.ask).or(layout.task_list)?)
}

/// 聊天栏单行排布结果（绘制与点击命中唯一事实来源）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BarLayout {
    /// 左侧 loading 允许占用的最大列宽（已为右侧回到底部按钮预留安全空间）；0 表示不画 loading。
    loading_budget: u16,
    /// 右侧回到底部按钮矩形（`None` 仅当不需要显示或 `bar.width == 0`）。
    jump_rect: Option<Rect>,
    /// 回到底部按钮是否显示完整文案（`↓ jump to bottom`）；`false` 时为紧凑箭头 `↓`。
    jump_show_hint: bool,
}

/// 主聊天 loading 内容（文案、统计与 Esc 待命状态），供布局测宽与绘制共用。
struct MainLoading {
    label: String,
    stats: Option<String>,
    stop_armed: bool,
}

/// 单行 loading 绘制参数（主聊天与后台任务面板共用同一绘制路径）。
struct LoadingDrawSpec<'a> {
    label: &'a str,
    stats: Option<&'a str>,
    frame: usize,
    stop_armed: bool,
    base_style: ratatui::style::Style,
    scan_style: ratatui::style::Style,
    max_width: u16,
}

/// 派生主聊天 loading 内容；无需显示时返回 `None`。
fn main_loading(lx: &Lx) -> Option<MainLoading> {
    if !loading_visible(lx) {
        return None;
    }
    // 计划原文先净化成单行副本（模型给的换行/Tab/控制字符不能进终端）。
    let todo = plan_todo(lx.chat.plan.as_ref()).map(text::chat::single_line_label);
    let label = activity_label(lx, todo.as_deref()).text();
    // 统计静态 dim、不参与扫描；压缩期间换成本次压缩耗时，主轮次 idle 只剩子 agent 时不显示陈旧统计。
    let mut stats = if lx.compact.is_running() {
        text::chat::stream_stats_label(lx.compact.elapsed_ms, None)
    } else if let Some(report) = lx.web_report.as_ref() {
        text::chat::stream_stats_label(report.elapsed_ms, None)
    } else if lx.chat.status.streaming {
        text::chat::stream_stats_label(
            lx.chat.turn_elapsed_ms,
            lx.chat.loading_display.sampled_output_tokens,
        )
    } else {
        None
    };
    if !lx.compact.is_running()
        && lx.web_report.is_none()
        && (lx.chat.has_running_exec_command() || lx.chat.has_running_shell())
    {
        stats = Some(match stats {
            Some(existing) => format!("{existing} · {}", text::agent::CTRL_B_BACKGROUND_HINT),
            None => text::agent::CTRL_B_BACKGROUND_HINT.to_string(),
        });
    }
    // 压缩与 Web 报告生成不能被 Esc 打断：待命提示只在真正的流中出现。
    let stop_armed =
        !lx.compact.is_running() && lx.web_report.is_none() && lx.chat.stop_armed_at.is_some();
    Some(MainLoading {
        label,
        stats,
        stop_armed,
    })
}

/// 计算 loading 文案 + 可选统计所需的完整显示列宽。
fn measure_loading_parts(label: &str, stats: Option<&str>, stop_armed: bool) -> u16 {
    let text_w = if stop_armed {
        let first = text::LX_CHAT_STOP_PHRASES.first().copied().unwrap_or("");
        u16::try_from(first.width()).unwrap_or(u16::MAX)
    } else {
        u16::try_from(label.width()).unwrap_or(u16::MAX)
    };
    match stats {
        Some(stats) => {
            let stats_w = u16::try_from(stats.width()).unwrap_or(u16::MAX);
            if text_w == 0 {
                stats_w
            } else {
                text_w.saturating_add(STATS_GAP).saturating_add(stats_w)
            }
        }
        None => text_w,
    }
}

/// 估算当前 lx 实际 loading 内容所需的完整显示列宽；无 loading 时返回 `None`。
fn measure_loading_width(lx: &Lx) -> Option<u16> {
    if let Some(loading) = task_loading(lx) {
        let stats = loading
            .elapsed_ms
            .and_then(|elapsed| text::chat::stream_stats_label(Some(elapsed), None));
        return Some(measure_loading_parts(
            &loading.label,
            stats.as_deref(),
            false,
        ));
    }
    let loading = main_loading(lx)?;
    Some(measure_loading_parts(
        &loading.label,
        loading.stats.as_deref(),
        loading.stop_armed,
    ))
}

/// 紧凑箭头 `↓` 保底布局：优先右侧留 1 列，`bar.width == 1` 时贴 `bar.x` 保底。
fn compact_jump_rect(bar: Rect, arrow_w: u16) -> Option<Rect> {
    if bar.width >= arrow_w.saturating_add(RIGHT_PAD) {
        let x = bar.right().saturating_sub(RIGHT_PAD + arrow_w);
        Some(Rect::new(x, bar.y, arrow_w, 1))
    } else if bar.width >= arrow_w {
        Some(Rect::new(bar.x, bar.y, arrow_w, 1))
    } else {
        None
    }
}

/// 统一纯几何布局求解器：同时决定左侧 loading 宽度预算与右侧回到底部按钮形态/矩形。
fn resolve_bar_layout(bar: Rect, lx: &Lx) -> BarLayout {
    if bar.width == 0 {
        return BarLayout {
            loading_budget: 0,
            jump_rect: None,
            jump_show_hint: false,
        };
    }
    let max_loading = loading_max_width(bar.width);
    if !jump_visible(lx) {
        return BarLayout {
            loading_budget: max_loading,
            jump_rect: None,
            jump_show_hint: false,
        };
    }
    let arrow = u16::try_from(text::LX_JUMP_BOTTOM.width()).unwrap_or(u16::MAX);
    let hint = u16::try_from(text::LX_JUMP_BOTTOM_HINT.width()).unwrap_or(u16::MAX);
    let full_inner = arrow.saturating_add(HINT_GAP).saturating_add(hint);
    let full_needed = full_inner.saturating_add(RIGHT_PAD);
    let loading_start = bar.x.saturating_add(LEFT_PAD);

    match measure_loading_width(lx) {
        None => {
            if bar.width >= full_needed {
                let x = bar.right().saturating_sub(full_needed);
                BarLayout {
                    loading_budget: 0,
                    jump_rect: Some(Rect::new(x, bar.y, full_inner, 1)),
                    jump_show_hint: true,
                }
            } else {
                BarLayout {
                    loading_budget: 0,
                    jump_rect: compact_jump_rect(bar, arrow),
                    jump_show_hint: false,
                }
            }
        }
        Some(needed) => {
            if bar.width >= full_needed {
                let full_x = bar.right().saturating_sub(full_needed);
                let room_for_full = full_x.saturating_sub(loading_start.saturating_add(JUMP_GAP));
                if room_for_full >= needed.min(max_loading) {
                    return BarLayout {
                        loading_budget: room_for_full.min(max_loading),
                        jump_rect: Some(Rect::new(full_x, bar.y, full_inner, 1)),
                        jump_show_hint: true,
                    };
                }
            }
            let jump_rect = compact_jump_rect(bar, arrow);
            let loading_budget = jump_rect
                .map(|rect| {
                    rect.x
                        .saturating_sub(loading_start.saturating_add(JUMP_GAP))
                        .min(max_loading)
                })
                .unwrap_or(0);
            BarLayout {
                loading_budget,
                jump_rect,
                jump_show_hint: false,
            }
        }
    }
}

/// 输入框上方那一行的展示文案（只读派生，不缓存）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ActivityLabel<'a> {
    /// `/compact` 正在执行：摘要请求没有流式输出，优先级最高（此时聊天必然空闲）。
    Compacting,
    /// AI Web `/report` 正在生成一次性报告。
    WebReporting,
    /// 同步 Hook 正在执行（展示 `statusMessage` 或默认提示）。
    RunningHook(String),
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
            Self::WebReporting => text::detail::LX_REPORT_GENERATING.to_string(),
            Self::RunningHook(msg) => text::chat::single_line_label(msg).into_owned(),
            Self::Reconnecting(label) => label.clone(),
            Self::Todo(todo) => (*todo).to_string(),
            Self::Thinking => text::chat::THINKING_LABEL.to_string(),
            Self::SearchingWeb(label) => label
                .clone()
                .unwrap_or_else(|| text::chat::SEARCHING_WEB_LABEL.to_string()),
            Self::RunningTools => text::chat::RUNNING_TOOLS_LABEL.to_string(),
            Self::WaitingAgents => text::chat::WAITING_AGENTS_LABEL.to_string(),
            Self::RunningExternal(count) => text::hybrid::running_external_agents(*count),
            Self::WaitingAgentsWithExternal(count) => {
                text::hybrid::waiting_agents_with_external(*count)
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
    if lx.web_report.is_some() {
        return ActivityLabel::WebReporting;
    }
    if let Some(msg) = lx.hooks.active_status_message() {
        return ActivityLabel::RunningHook(msg);
    }
    activity_label_from_chat(
        &lx.chat,
        plan_text,
        has_running_agents(lx),
        lx.external_agents.running_count(),
    )
}

/// 从任意 `LxChat` 派生阶段文案；主聊天与详情目标共用同一套判定。
///
/// 高优态（`Reconnecting` / `Todo`）直出不受防抖冷却限制；
/// 普通阶段优先读取事件循环按最小驻留时长更新的 `loading_display.phase`，
/// 未经过首次 tick 时回退瞬时派生。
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
    let phase = chat
        .loading_display
        .phase
        .clone()
        .unwrap_or_else(|| chat.derive_loading_phase(running_agents, running_external));
    phase_to_activity_label(phase)
}

/// 将领域层 `LoadingPhase` 映射为渲染层 `ActivityLabel`（联网搜索文案在此统一净化拼接）。
fn phase_to_activity_label(phase: LoadingPhase) -> ActivityLabel<'static> {
    match phase {
        LoadingPhase::Thinking => ActivityLabel::Thinking,
        LoadingPhase::SearchingWeb(query) => {
            ActivityLabel::SearchingWeb(query.map(|(first, extra)| {
                text::chat::searching_web_query_label(&text::chat::single_line_label(&first), extra)
            }))
        }
        LoadingPhase::RunningTools => ActivityLabel::RunningTools,
        LoadingPhase::WaitingAgents => ActivityLabel::WaitingAgents,
        LoadingPhase::RunningExternal(count) => ActivityLabel::RunningExternal(count),
        LoadingPhase::WaitingAgentsWithExternal(count) => {
            ActivityLabel::WaitingAgentsWithExternal(count)
        }
        LoadingPhase::Working => ActivityLabel::Working,
    }
}

/// 目标详情 loading 的文案：不读主聊天的计划/子 agent，只看目标自身的消息流。
fn activity_label_for_chat(chat: &LxChat) -> ActivityLabel<'_> {
    activity_label_from_chat(chat, None, false, 0)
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

/// 绘制聊天栏：经 [`resolve_bar_layout`] 统一排布 loading 与回到底部控件。
pub(super) fn draw(grid: &mut Grid, bar: Option<Rect>, lx: &Lx) {
    let Some(bar) = bar else {
        return;
    };
    if bar.width == 0 {
        return;
    }
    let layout = resolve_bar_layout(bar, lx);
    if layout.loading_budget > 0 {
        if let Some(loading) = task_loading(lx) {
            draw_task_loading(grid, bar, &loading, layout.loading_budget);
        } else if let Some(loading) = main_loading(lx) {
            draw_loading(
                grid,
                bar,
                lx.chat.loading_frame,
                loading.stop_armed,
                &loading.label,
                loading.stats.as_deref(),
                layout.loading_budget,
            );
        }
    }
    if let Some(button) = layout.jump_rect {
        let jump_style = style::chat_jump_bottom(lx.chat.jump_bottom_hover);
        grid.put_clipped(
            button.x,
            button.y,
            text::LX_JUMP_BOTTOM,
            jump_style,
            button.width,
        );
        if layout.jump_show_hint {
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
    max_width: u16,
) -> u16 {
    draw_loading_with_style(
        grid,
        bar,
        &LoadingDrawSpec {
            label: activity,
            stats,
            frame: loading_frame,
            stop_armed,
            base_style: style::chat_loading_label(),
            scan_style: style::chat_loading_scan(loading_frame),
            max_width,
        },
    )
}

/// 后台面板目标 loading：与主聊天同一扫描窗口，但只用默认前景色（base dim / 窗口 bold）；
/// 返回实际绘制结束列（独占）。
fn draw_task_loading(grid: &mut Grid, bar: Rect, loading: &TaskLoading, max_width: u16) -> u16 {
    let stats = loading
        .elapsed_ms
        .and_then(|elapsed| text::chat::stream_stats_label(Some(elapsed), None));
    draw_loading_with_style(
        grid,
        bar,
        &LoadingDrawSpec {
            label: &loading.label,
            stats: stats.as_deref(),
            frame: loading.frame,
            stop_armed: false,
            base_style: style::task_loading_base(),
            scan_style: style::task_loading_scan(),
            max_width,
        },
    )
}

/// 通用 loading 绘制核心：左侧留 1 列，总宽受 `spec.max_width` 严格约束。
fn draw_loading_with_style(grid: &mut Grid, bar: Rect, spec: &LoadingDrawSpec<'_>) -> u16 {
    if spec.max_width == 0 {
        return bar.x.saturating_add(LEFT_PAD);
    }
    let x = bar.x.saturating_add(LEFT_PAD);
    let bar_limit = bar.right().saturating_sub(RIGHT_PAD);
    if x >= bar_limit {
        return x;
    }
    let available = bar_limit.saturating_sub(x).min(spec.max_width);
    if available == 0 {
        return x;
    }
    let limit = x.saturating_add(available);
    let stats_width = spec
        .stats
        .map(|stats| u16::try_from(stats.width()).unwrap_or(u16::MAX));
    let budget = title_budget(available, stats_width, spec.stop_armed);
    // Esc 待命：提示「再按一次停止」（按文字预算取第一条放得下的短语，对齐 opencode）；
    // 待命提示同样走扫描高亮（它也是「进行中」的提示，观感保持一致）。
    let text = if spec.stop_armed {
        stop_phrase(budget)
    } else {
        spec.label
    };
    // 文字天然短于预算时不补空格：统计紧贴实际尾部（设计 §6.2 第 4 条）。
    let text_end = if budget > 0 {
        draw_scanned_label_styled(
            grid,
            x,
            bar.y,
            x.saturating_add(budget),
            text,
            spec.frame,
            spec.base_style,
            spec.scan_style,
        )
    } else {
        x
    };
    let Some(stats) = spec.stats else {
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
    grid.put_clipped(stats_x, bar.y, stats, spec.base_style, stats_avail);
    let stats_w = u16::try_from(stats.width()).unwrap_or(u16::MAX);
    stats_x.saturating_add(stats_w.min(stats_avail))
}

/// 按显示列宽把文案裁到 `budget` 列（尾部 `…`，`budget == 0` 返回空串）。
///
/// 复用共享的 [`crate::ui::text::truncate_to_width`]，不另造第二套截断器。
fn clip_label(label: &str, budget: u16) -> String {
    crate::ui::text::truncate_to_width(label, usize::from(budget))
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
mod tests;

//! lx 聊天会话状态：每窗格的会话引用、请求状态机与消息展示数据。
//!
//! 仅存纯数据（DB connection/HTTP handle 不进 `AppState`）；
//! 请求状态机按 `RequestState` 约束合法状态转换。
//! 消息展示用**单一有序步骤时间线**（[`AssistantStepView`]），正文/思考/工具调用共用
//! 同一 `position` 编号空间；流事件的状态转换见 [`stream`]。

use crate::config::ai::ModelSelection;
use crate::db::chat::Usage;

mod cards;
pub mod file_diff;
pub mod hybrid_view;
mod image;
mod loading;
pub mod private;
mod queries;
pub mod shell;
pub mod steer;
mod steps;
mod stream;
pub mod subagent_view;
pub mod tool_view;
mod usage;

pub use cards::{CardSection, CardTarget, SHELL_SLOT, StickyTargetSurface};
pub use file_diff::{DiffHunkView, DiffLineView, FileChangeView, FileDiffDetailView, FileDiffView};
pub use image::{GeneratedImageOriginal, OriginalImageDownloadState};
pub use loading::{
    LOADING_LABEL_MIN_DWELL_MS, LOADING_TOKEN_SAMPLE_INTERVAL_MS, LoadingDisplayState, LoadingPhase,
};
pub use queries::{
    SUMMARY_SLOT_PREFIX, SummaryGroupSpan, is_context_update_cwd_call,
    is_summary_collapsible_tool_name, is_write_tool_name, summary_anchor_key, summary_slot,
};
pub use shell::{PendingShell, QueuedSubmission, UserShellView};
pub use steer::{PendingAsyncAnswer, PendingSteer, SteerBatch, build_batch};
pub use steps::{
    AssistantStepView, ChatMessageView, ChatPartView, ToolCallView, ToolStatus, ToolSummary,
    relativize_project_path,
};
pub use tool_view::{
    AskAnsweredView, AskDetailView, CommandView, CwdToolDetailView, ExternalToolDetailView,
    HybridToolDetailView, InteractionAction, McpDetailView, McpImageView, PlanSnapshotView,
    PlanStepView, ProcessInteractionView, ProcessStateView, SearchDetailView, SearchMatchView,
    SkillDetailView, SubagentDetailView, ToolDetailView, WebSearchDetailView,
    WorkModeToolDetailView,
};

mod models;
pub use models::{MODEL_RECENT_LIMIT, ModelsSnapshot};

/// 一轮请求的归属键：窗格 + 会话 + 代次。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RequestKey {
    pub pane: crate::tiling::PaneId,
    pub session: String,
    pub generation: u64,
}

/// 发送时冻结的模型快照（写入该轮 assistant message）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenModel {
    pub provider: String,
    pub model: String,
    pub variant: Option<String>,
    /// 有效 transport（模型级覆盖优先）。
    pub transport: String,
    /// base URL。
    pub base_url: String,
    /// API Key（只在内存与冻结快照中，不落库）。
    pub api_key: String,
    /// 上下文/输出上限。
    pub context_limit: Option<u64>,
    pub output_limit: Option<u64>,
    /// 思考等级参数对象。
    pub variant_params: Option<serde_json::Value>,
    /// 流式空闲超时毫秒。
    pub idle_timeout_ms: u64,
    /// 该模型是否支持图像输入模态。
    pub supports_image_input: bool,
}

impl FrozenModel {
    /// 从快照与选择构造发送快照；provider/模型无效或缺 Key 返回 None。
    pub fn resolve(models: &ModelsSnapshot, selection: &ModelSelection) -> Option<Self> {
        let transport = models.transport_of(selection)?;
        let (base_url, api_key) = models.endpoint_of(selection)?;
        let (context_limit, output_limit) = models.limits_of(selection);
        let supports_image_input = models.supports_image_input_of(selection);
        Some(Self {
            provider: selection.provider.clone(),
            model: selection.model.clone(),
            variant: selection.variant.clone(),
            transport,
            base_url,
            api_key,
            context_limit,
            output_limit,
            variant_params: models.variant_params_of(selection),
            idle_timeout_ms: models.idle_timeout_ms(),
            supports_image_input,
        })
    }
}

/// 请求状态机：Idle → Committing → Streaming → Finishing → Idle。
#[derive(Debug, Clone, PartialEq)]
pub enum RequestState {
    Idle,
    /// 草稿已冻结、DB 写入在途。
    Committing {
        generation: u64,
        draft: String,
        /// 该轮是否允许在 DB ack 后写入全局 prompt_history；合成唤醒/汇报轮为 false。
        record_history: bool,
    },
    /// 网络流在途；`assistant_id` 为该轮 checkpoint/finish 的 DB 目标。
    Streaming {
        key: RequestKey,
        assistant_id: String,
    },
    /// 终态 DB 写入在途。
    Finishing {
        key: RequestKey,
        reason: crate::chat::events::StopReason,
    },
}

impl RequestState {
    /// 是否允许新一轮发送（同窗格同时只有一轮）。
    pub fn can_send(&self) -> bool {
        matches!(self, Self::Idle)
    }

    /// 是否正在生成（含提交/流式/收尾；Enter 不重复发送）。
    pub fn is_busy(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    /// 在途请求是否属于当前窗格已绑定的会话（或首次提交前的 `Committing`）。
    ///
    /// 当执行 `/new`、删除会话、跨模式/跨站点重置或切换到其它会话后，
    /// 旧会话的 `Streaming` / `Finishing` 请求仍在后台收尾，但其 `key.session`
    /// 已与当前 `session_id` 不一致，不应将当前空白页或新会话判定为运行中。
    pub fn is_busy_for_session(&self, session_id: Option<&str>) -> bool {
        match self {
            Self::Idle => false,
            Self::Committing { .. } => true,
            Self::Streaming { key, .. } | Self::Finishing { key, .. } => {
                session_id == Some(key.session.as_str())
            }
        }
    }

    /// 在途请求的 session 与 generation（取消/删除竞争用）。
    pub fn active(&self) -> Option<(&str, u64)> {
        match self {
            Self::Committing { .. } => None,
            Self::Streaming { key, .. } | Self::Finishing { key, .. } => {
                Some((key.session.as_str(), key.generation))
            }
            _ => None,
        }
    }
}

/// 单个费用来源桶（Main / Subagents / BTW）的状态投影（micro-USD，保持 `ChatStatus` 的 `Eq`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CostBucketStatus {
    pub cost_micro_usd: u64,
    pub total_requests: u64,
    pub priced_requests: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
}

/// 会话族按来源拆分的费用状态投影（供底栏金额与 hover tooltip 同源读取）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionCostBreakdownStatus {
    pub main: CostBucketStatus,
    pub subagents: CostBucketStatus,
    pub btw: CostBucketStatus,
}

/// 状态行展示数据：由 app 层按当前选择/usage 刷新，`ui/` 只读。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatStatus {
    /// 模型展示名（模型 `name`，缺失回退模型 id）。
    pub model_name: Option<String>,
    /// 供应商展示名。
    pub provider_name: Option<String>,
    /// 思考等级（variant 原始 key，如 `high`）；模型无 variants 时为 None（整段不显示）。
    pub variant: Option<String>,
    /// 当前模型上下文上限（未知为 None → 不显示上下文占用）。
    pub context_limit: Option<u64>,
    /// 上下文占用分子：最近一次同模型请求的输入 + 输出 token（未知为 None）。
    pub input_tokens: Option<u64>,
    /// 是否正在生成（决定 loading 行与 Esc 停止待命是否生效）。
    pub streaming: bool,
    /// 上下文裁剪省略提示（一次性）。
    pub omitted_turns: Option<usize>,
    /// 阻塞（队首输入校验失败）的子 agent 数（底部状态行异常提醒）。
    pub blocked_subagents: usize,
    /// 当前会话族（主会话 + 递归 Subagent + BTW）累计费用（micro-USD，0 = 隐藏或需结合覆盖率判断）。
    pub session_cost_micro_usd: u64,
    /// 当前会话族总请求数（用于区分无数据、全部未定价与部分定价）。
    pub session_cost_total_requests: u64,
    /// 当前会话族已定价请求数。
    pub session_cost_priced_requests: u64,
    /// 按来源（Main / Subagents / BTW）拆分的费用构成（hover tooltip 数据源）。
    pub session_cost_breakdown: SessionCostBreakdownStatus,
    /// 最近有效同一步模型请求的实测用量与结构化输入估算（Native / Hybrid 主会话悬停 tooltip 数据源）。
    pub context_usage: Option<crate::db::chat::ContextUsageView>,
}

/// 当前流式请求正在退避重试的实时状态（收到有效内容或流结束时自动清空）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryStatus {
    pub attempt: u32,
    pub max_attempts: u32,
    pub code: String,
    pub delay_ms: u64,
}

/// 置顶用户消息行的抑制记忆（对齐 codex `suppressed_prompt_header`）。
///
/// 非跟随时，若"视口 + 顶行位置"与记忆一致，则整帧跳过置顶行重判——避免
/// "让位一行 → 重判不再需要 → 撤销让位" 的往返抖动。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StickySuppression {
    /// 未让位时的历史整区（位置或尺寸一变记忆即失效）。
    pub viewport: ratatui::layout::Rect,
    /// 顶行所属消息索引。
    pub message: usize,
    /// 该消息内的行偏移。
    pub row: usize,
}

/// 反馈提示的语义级别；决定 toast 的边框与标题色。
///
/// 提示本身已改为 toast（见 `app::update::chat::show_lx_hint`），这里只剩级别——
/// 颜色映射在 `ui::toast` 的 `ToastKind` 上，状态层不再保存提示正文与到期时刻
/// （toast 自己管这两个）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputHintLevel {
    /// 失败：红色（danger）。
    Error,
    /// 需要留意但不算失败：黄色（warning）。
    Warning,
}

/// 独立时间线上下文注入展示视图（空闲或轮末立即落盘，按 `sequence` 排序）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandaloneContextInjectionView {
    pub id: String,
    pub sequence: i64,
    pub content: String,
}

impl From<&crate::db::chat::StandaloneContextInjectionRecord> for StandaloneContextInjectionView {
    fn from(rec: &crate::db::chat::StandaloneContextInjectionRecord) -> Self {
        Self {
            id: rec.id.clone(),
            sequence: rec.sequence,
            content: rec.content.clone(),
        }
    }
}

/// 单窗格的聊天状态：会话引用、历史视图与请求状态机。
/// 会话首轮冻结的静态系统提示尾段（`instructions` / `skills` / `mcp`）。
///
/// 后续轮次沿用此基线维持 Prompt Cache 前缀逐字节一致；若中途有新连上的 MCP 或新目录指引变化，
/// 仅将增量更新追加到对话尾部 `<turn_context>`，绝不改写开头 `system_prompt`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenSystemTail {
    /// 绑定键：`(provider, model, variant, active_checkpoint_id)`；切换模型或新检查点生效时重新冻结。
    pub binding_key: (String, String, Option<String>, Option<String>),
    pub instructions: Option<String>,
    pub skills: Option<String>,
    pub mcp: Option<String>,
    pub last_announced_instructions: Option<String>,
    pub last_announced_skills: Option<String>,
    pub last_announced_mcp: Option<String>,
}

/// 本窗格直接发送的当前轮次来源与冻结草稿（供未答双击 Esc 快速撤回核验）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectTurnCandidate {
    pub local_generation: u64,
    pub frozen_draft: String,
    pub frozen_spans: crate::app::markdown::TrackedSpans,
    pub session_id: Option<String>,
    pub user_message_id: Option<String>,
    pub assistant_message_id: Option<String>,
    pub daemon_generation: Option<u64>,
}

/// 已触发的未答轮快速撤回一次性意图（等待取消确认与中断结算后执行受保护 DB 事务）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTakeBack {
    pub local_generation: u64,
    pub session_id: Option<String>,
    pub user_message_id: Option<String>,
    pub assistant_message_id: Option<String>,
    pub daemon_generation: Option<u64>,
    pub expected_revision: Option<u64>,
    pub frozen_draft: String,
    pub frozen_spans: crate::app::markdown::TrackedSpans,
    pub cancel_acked: bool,
    pub settled_interrupted: bool,
}

/// 当前会话族按来源（Main / Subagents / BTW）拆分的费用快照。
#[derive(Debug, Clone)]
pub struct LxChat {
    /// 绑定的会话 external id；None 为尚未发送的空白草稿（不写库）。
    pub session_id: Option<String>,
    /// 当前轮选择（`/model` 改这里；下一轮生效）。
    pub selection: Option<ModelSelection>,
    /// 展示用消息列表（含流中 partial；DB 恢复时重建）。
    pub messages: Vec<ChatMessageView>,
    /// 消息创建时刻（message_id → UTC 毫秒）；供 `/fork` 面板时间列使用，加载会话时整体重建。
    pub message_times: std::collections::HashMap<String, i64>,
    /// AI Web 助手生成图片的原图下载元数据与状态（attachment_id → 原图信息）。
    pub image_originals: std::collections::HashMap<String, GeneratedImageOriginal>,
    /// 独立持久化的撤销提示（不进入 messages / 模型上下文）。
    pub notices: Vec<super::rewind::RewindNoticeView>,
    /// 空闲/轮末独立持久化的上下文注入卡片（按 `sequence` 排序，与 `notices` 同级）。
    pub standalone_context_injections: Vec<StandaloneContextInjectionView>,
    /// 会话 revision（撤销预检与迟到结果防护）。
    pub revision: u64,
    /// 请求状态机。
    pub request: RequestState,
    /// `RequestState::Committing` 期间冻结的草稿高亮区间（提交确认后写入提示词历史）。
    pub committing_spans: crate::app::markdown::TrackedSpans,
    /// 历史视图滚动：是否跟随底部（用户上滚后暂停）。
    pub follow_bottom: bool,
    /// 上下文占用分子：最近一次**同模型**请求的输入 + 输出 token；None 表示未知（整段隐藏）。
    pub context_tokens: Option<u64>,
    /// 最近一次有效同一步模型请求的权威上下文快照（实测输入/输出 + 对应结构化输入估算）。
    pub context_usage: crate::db::chat::ContextUsageView,
    /// 当前 `context_tokens` 是否来自压缩后估算（而非服务端实测 usage）；用于禁止状态投影冒充实测 `Input`。
    pub context_is_estimated: bool,
    /// 当前在途逻辑模型步的待绑定估算（仅 `begin_step` 写入，收到有效 usage 后才提升为 `context_usage`）。
    pub pending_step_estimate: Option<crate::db::chat::ContextInputEstimate>,
    /// 各助手消息持久化/最新确认的结构化输入估算（按 `message_id` 索引，重载与 `/compact` 边界重算共用）。
    pub message_context_estimates:
        std::collections::HashMap<String, crate::db::chat::ContextInputEstimate>,
    /// 该占用分子对应模型（切换模型时分子清空）。
    pub last_tokens_model: Option<String>,
    /// 当前流式模型响应内分帧到达的 usage 聚合槽（`ResponseFinished` 时重置）：
    /// Anthropic 的 input 在 `message_start`、output 在 `message_delta`，必须同一步合并。
    pub step_usage: Usage,
    /// 上下文裁剪省略提示（一次性显示；读取后清除）。
    pub omitted_turns_notice: Option<usize>,
    /// 窗格内请求代号计数器（单调递增）。
    pub generation_counter: u64,
    /// 状态行展示数据。
    pub status: ChatStatus,
    /// 当前流式请求退避重试状态（`None` = 未在重试）。
    pub retry: Option<RetryStatus>,
    /// 用户显式切换过的 thinking 块（消息索引, part 索引, 是否展开）；覆盖流中自动展开。
    pub thinking_toggled: Vec<(usize, usize, bool)>,
    /// 当前轮开始时刻（毫秒；来自 `begin_turn` 落库时间），用于在线计算本轮耗时。
    pub turn_started_at_ms: Option<i64>,
    /// 历史视图滚动偏移（跟随底部时忽略）。
    pub history_scroll: usize,
    /// 上一帧实际绘制的**顶部内容行号**（事件循环每次绘制前写入，渲染层只读）。
    /// 跟随时 `history_scroll` 是过期值（顶部行由 `total - height` 现算），而切换展开
    /// 状态必须知道用户当前正看着哪一行才能原地展开；与置顶抑制记忆同一套做法。
    pub viewport_top: Option<usize>,
    /// loading 转轮帧序号（按时间推进，仅流中递增）。
    pub loading_frame: usize,
    /// 鼠标悬停的可折叠块；None 表示不在任何卡片上。渲染层只读：只有思考块用它
    /// 把压暗的头部恢复品红（工具卡片与本地命令卡片不随悬停变色）。
    pub hover: Option<CardTarget>,
    /// 本轮已耗时（毫秒），由事件循环在流中每帧刷新：渲染层不取时钟（纯渲染），
    /// 时钟只在 `advance_lx_loading` 里读一次；loading 行据此显示 `(2.7s · ↑1.6k ↓320 tok)`。
    pub turn_elapsed_ms: Option<i64>,
    /// loading 栏阶段文案防抖与输出 token 定时采样缓存（由 `advance_lx_loading` 维护，渲染层只读）。
    pub loading_display: LoadingDisplayState,
    /// 鼠标是否悬停在「回到底部」按钮上（决定其高亮）。
    pub jump_bottom_hover: bool,
    /// Esc 停止待命时刻：流中首次按 Esc 只待命并显示提示，窗口内再按一次才真正停止
    /// （对齐 opencode 的双击停止）；超时或流结束清除。
    pub stop_armed_at: Option<std::time::Instant>,
    /// 主轮是否被用户显式停止（Esc 双击）：停止后常驻后台的子 agent 不撑 loading，
    /// 仍在底部状态行计数；下一次用户发送或自动报告轮开始时清为 false。
    pub main_stopped: bool,
    /// 置顶行抑制记忆（跨帧状态，唯一必须落库到 app 侧的部分）；见 [`StickySuppression`]。
    /// 由事件循环每轮 `resolve_lx_history` 写入，渲染层只读（渲染不改状态）。
    pub suppressed_prompt_header: Option<StickySuppression>,
    /// 卡片展开状态：(message_id, slot, 区域, 是否展开)。用稳定 ID 而不是数组下标
    /// 定位，历史增删/重载/切会话都不会把状态误挂到别的卡片上；`slot` 是工具调用的
    /// call_id（本地命令卡片固定为 [`SHELL_SLOT`]），命令参数与输出各占一条记录。
    pub detail_expanded: Vec<(String, String, CardSection, bool)>,
    /// 用户消息正文展开状态（按 message ID 记录，默认折叠）。
    pub expanded_user_messages: std::collections::HashSet<String>,
    /// 流中 steer 插入的用户消息 ID 集合（用于与普通用户消息区分底色；切会话/重载时同步）。
    pub steered_user_messages: std::collections::HashSet<String>,
    /// 子 agent 面板私聊追问产生的用户消息 ID 集合（仅详情渲染着色；主会话为空）。
    pub private_user_messages: std::collections::HashSet<String>,
    /// 子 agent 汇报块已追加的展开批次：每批固定行数，点 `… N more lines` 递增。
    /// 键与汇报块展开状态同口径 `(message_id, "report:<agent_id>")`。
    pub report_expand_steps: Vec<(String, String, usize)>,
    /// 当前计划快照（最近一次**成功提交**的 update_todo）；失败/中断不覆盖。
    pub plan: Option<PlanSnapshotView>,
    /// 已提交、尚未收到 spawn 回执的本地命令（按提交顺序）。
    pub pending_shells: Vec<PendingShell>,
    /// 忙时排队、空闲后按 FIFO 分派的提交（只保存在内存，重启不执行）。
    pub queue: Vec<QueuedSubmission>,
    /// 已提交、尚未注入当前轮的 steer（按提交顺序；只存在内存）。
    pub pending_steers: Vec<PendingSteer>,
    /// 已作答、等待注入的异步提问答案（与 `pending_steers` 分离，避免被 Esc 撤回/进输入历史）。
    pub pending_async_answers: std::collections::VecDeque<PendingAsyncAnswer>,
    /// 正常结束后正在提升为下一轮的 pending 条数；`on_turn_committed` 据此消费。
    pub promoting_steers: usize,
    /// Daemon 模式下已由共享 Daemon 确认接收（`SteerAccepted`）的 `pending_steers` 数量。
    pub daemon_accepted_steers: usize,
    /// 与 `pending_steers` 一一对应的客户端/Daemon `steer_id`（用于 `Esc` 精准撤销尚未消费的 steer）。
    pub daemon_steer_ids: Vec<Option<String>>,
    /// 当前所属项目根目录（用于剥离工具卡片里的当前项目绝对路径前缀）。
    pub project_root: Option<std::path::PathBuf>,
    /// 绑定展示历史里的哪条 assistant 作为流目标（`None` = 当前唯一在途消息）。
    ///
    /// 仅旁路问答的多目标并行流使用：两个 recipient 可能同时 streaming，
    /// 不能靠 `request` 里的单一 assistant ID 定位。
    pub stream_assistant: Option<String>,
    /// 当前会话在输入框顶边框右上角展示的标题胶囊文本（自动生成完成、手动 `/rename` 或 `/resume` 恢复时写入）。
    pub session_title: Option<String>,
    /// 当前会话标题胶囊锁定的配色槽位（`0..SESSION_TITLE_PALETTE_COUNT`），同一会话跨帧重绘保持稳定。
    pub session_title_palette: u8,
    /// `/resume` 选中会话后，历史消息是否仍在后台拉取中。
    pub loading_session: bool,
    /// 启动/打开工作区时仅恢复了 `session_id`、尚未读消息表；查看该 `lx-native` 窗格时后台懒加载。
    pub pending_lazy_load: bool,
    /// 当前会话族（主会话 + 递归 Subagent + BTW）累计总费用（USD）；底部状态栏右侧投影源。
    pub session_cost_usd: f64,
    /// 当前会话族累计请求总数（定价覆盖率分母）。
    pub session_cost_total_requests: u64,
    /// 当前会话族已定价请求数（定价覆盖率分子）。
    pub session_cost_priced_requests: u64,
    /// 当前会话族按来源（Main / Subagents / BTW）拆分的费用快照。
    pub session_cost_breakdown: crate::db::chat::SessionCostBreakdown,
    /// 本窗格直接发送的当前轮次候选（非直接发送/切会话/完成后清空）。
    pub direct_turn_candidate: Option<DirectTurnCandidate>,
    /// 已武装的未答快速撤回意图（仅发起窗格持有，一次性消费）。
    pub pending_take_back: Option<PendingTakeBack>,
}

pub use crate::ui::style::SESSION_TITLE_PALETTE_COUNT;

/// 为会话选取一个与上一次不同的确定性配色槽位（不依赖时钟，且保证连续会话不撞色）。
fn next_title_palette(session_id: Option<&str>) -> u8 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    static LAST_PALETTE: AtomicU64 = AtomicU64::new(u64::MAX);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    if let Some(id) = session_id {
        for byte in id.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    } else {
        hash ^= seq.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    hash = (hash ^ (hash >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash = (hash ^ (hash >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    hash ^= hash >> 31;
    let count = u64::from(SESSION_TITLE_PALETTE_COUNT);
    let mut chosen = hash % count;
    let prev = LAST_PALETTE.load(Ordering::Relaxed);
    if chosen == prev && count > 1 {
        let step = 1 + ((hash >> 8) % (count - 1));
        chosen = (chosen + step) % count;
    }
    LAST_PALETTE.store(chosen, Ordering::Relaxed);
    chosen as u8
}

fn normalize_session_title(raw: &str) -> Option<String> {
    let mut cleaned = String::new();
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() || ch.is_control() {
            if !cleaned.is_empty() && !prev_space {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
    }
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

impl Default for LxChat {
    fn default() -> Self {
        Self::new()
    }
}

impl LxChat {
    /// 主动发送消息时恢复跟底，并清除「回到底部」按钮悬停态。
    pub fn snap_follow_bottom(&mut self) {
        self.follow_bottom = true;
        self.jump_bottom_hover = false;
    }

    pub fn new() -> Self {
        Self {
            session_id: None,
            selection: None,
            messages: Vec::new(),
            message_times: std::collections::HashMap::new(),
            image_originals: std::collections::HashMap::new(),
            notices: Vec::new(),
            standalone_context_injections: Vec::new(),
            revision: 0,
            request: RequestState::Idle,
            committing_spans: crate::app::markdown::TrackedSpans::default(),
            follow_bottom: true,
            context_tokens: None,
            context_usage: crate::db::chat::ContextUsageView::default(),
            context_is_estimated: false,
            pending_step_estimate: None,
            message_context_estimates: std::collections::HashMap::new(),
            last_tokens_model: None,
            step_usage: Usage::default(),
            omitted_turns_notice: None,
            generation_counter: 0,
            status: ChatStatus::default(),
            retry: None,
            thinking_toggled: Vec::new(),
            turn_started_at_ms: None,
            history_scroll: 0,
            viewport_top: None,
            loading_frame: 0,
            hover: None,
            turn_elapsed_ms: None,
            loading_display: LoadingDisplayState::default(),
            jump_bottom_hover: false,
            stop_armed_at: None,
            main_stopped: false,
            suppressed_prompt_header: None,
            detail_expanded: Vec::new(),
            expanded_user_messages: std::collections::HashSet::new(),
            steered_user_messages: std::collections::HashSet::new(),
            private_user_messages: std::collections::HashSet::new(),
            report_expand_steps: Vec::new(),
            plan: None,
            pending_shells: Vec::new(),
            queue: Vec::new(),
            pending_steers: Vec::new(),
            pending_async_answers: std::collections::VecDeque::new(),
            promoting_steers: 0,
            daemon_accepted_steers: 0,
            daemon_steer_ids: Vec::new(),
            project_root: None,
            stream_assistant: None,
            session_title: None,
            session_title_palette: 0,
            loading_session: false,
            pending_lazy_load: false,
            session_cost_usd: 0.0,
            session_cost_total_requests: 0,
            session_cost_priced_requests: 0,
            session_cost_breakdown: crate::db::chat::SessionCostBreakdown::default(),
            direct_turn_candidate: None,
            pending_take_back: None,
        }
    }

    /// 清理当前轮直接发送追踪与待撤回意图（切会话/清页/换轮/取消失败时调用）。
    pub fn clear_take_back_tracking(&mut self) {
        self.direct_turn_candidate = None;
        self.pending_take_back = None;
    }

    /// 判断当前主轮是否为本窗格直接发送且尚无非空正文、无任何工具调用的未答轮。
    ///
    /// 纯思考（reasoning）仍算未答；任意非空 text part（含 commentary）或任意 tool 步骤均视为已答。
    pub fn is_current_direct_turn_unanswered(&self, current_input: &str) -> bool {
        let Some(candidate) = self.direct_turn_candidate.as_ref() else {
            return false;
        };
        if !self.pending_steers.is_empty() || !self.queue.is_empty() {
            return false;
        }
        match &self.request {
            RequestState::Committing { generation, .. } => {
                if *generation != candidate.local_generation {
                    return false;
                }
                current_input.trim().is_empty()
                    || current_input.trim() == candidate.frozen_draft.trim()
            }
            RequestState::Streaming {
                key, assistant_id, ..
            } => {
                if key.generation != candidate.local_generation
                    && candidate.daemon_generation != Some(key.generation)
                {
                    return false;
                }
                if !current_input.trim().is_empty() {
                    return false;
                }
                let expected_aid = candidate
                    .assistant_message_id
                    .as_deref()
                    .unwrap_or(assistant_id.as_str());
                let Some(assistant) = self
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.id == expected_aid && m.role == "assistant")
                else {
                    return false;
                };
                let answered = assistant.text_parts().any(|p| !p.content.trim().is_empty())
                    || assistant.tools().next().is_some();
                !answered
            }
            _ => false,
        }
    }

    /// 记录消息创建时刻（供 `/fork` 面板时间列）。
    pub fn set_message_time(&mut self, message_id: &str, created_at_ms: i64) {
        self.message_times
            .insert(message_id.to_string(), created_at_ms);
    }

    /// 查询消息创建时刻；未知 id 返回 None。
    pub fn message_time(&self, message_id: &str) -> Option<i64> {
        self.message_times.get(message_id).copied()
    }

    /// 设置或更新当前会话标题；首次为该会话赋标题时锁定一套配色槽位，同会话后续改名保持配色不变。
    pub fn set_session_title(&mut self, title: Option<String>) -> bool {
        let normalized = title.and_then(|raw| normalize_session_title(&raw));
        if self.session_title == normalized {
            return false;
        }
        let was_none = self.session_title.is_none();
        self.session_title = normalized;
        if was_none && self.session_title.is_some() {
            self.session_title_palette = next_title_palette(self.session_id.as_deref());
        }
        true
    }

    /// 同步当前项目根目录，并将消息中的工具展示路径收短为相对路径。
    pub fn set_project_root(&mut self, root: Option<std::path::PathBuf>) -> bool {
        let switched_root = self.project_root.is_some() && self.project_root != root;
        let mut changed = self.project_root != root;
        self.project_root = root;
        if let Some(root) = self.project_root.as_deref() {
            for message in &mut self.messages {
                changed |= if switched_root {
                    message.rebuild_paths(root)
                } else {
                    message.relativize_paths(root)
                };
            }
        }
        changed
    }

    /// 插入或原位更新一条独立时间线上下文注入卡片（按 `sequence` 升序排列）。
    pub fn upsert_standalone_context_injection(
        &mut self,
        view: StandaloneContextInjectionView,
    ) -> bool {
        if let Some(existing) = self
            .standalone_context_injections
            .iter_mut()
            .find(|item| item.id == view.id)
        {
            if *existing == view {
                return false;
            }
            *existing = view;
            return true;
        }
        self.standalone_context_injections.push(view);
        self.standalone_context_injections
            .sort_by_key(|item| item.sequence);
        true
    }

    /// 复位**会话级**展示状态（`/new`、会话删除、切换到别的会话共用）：`plan` 会拼进
    /// 本轮 system 上下文，`selected_tool` 残留会指向已删除的消息，两者都不能跨会话继承。
    pub fn reset_session_view(&mut self) {
        let detached_remote = self.session_id.as_deref().is_some_and(|id| {
            crate::app::state::is_openclaw_session(id) || crate::app::state::is_ai_web_session(id)
        }) || matches!(
            &self.request,
            RequestState::Streaming { key, .. }
                if crate::app::state::is_openclaw_session(&key.session)
                    || crate::app::state::is_ai_web_session(&key.session)
        );
        self.session_id = None;
        self.committing_spans.clear();
        self.messages.clear();
        self.message_times.clear();
        self.message_context_estimates.clear();
        self.image_originals.clear();
        self.notices.clear();
        self.standalone_context_injections.clear();
        self.revision = 0;
        self.follow_bottom = true;
        self.input_tokens_reset();
        self.set_session_cost_coverage(crate::db::chat::SessionFamilyCostCoverage::default());
        self.thinking_toggled.clear();
        self.turn_started_at_ms = None;
        self.turn_elapsed_ms = None;
        self.reset_loading_display();
        self.main_stopped = false;
        self.clear_take_back_tracking();
        self.history_scroll = 0;
        self.viewport_top = None;
        self.detail_expanded.clear();
        self.report_expand_steps.clear();
        self.hover = None;
        self.plan = None;
        // 会话解绑：未执行的命令与排队项不得漂移到新会话执行。
        self.pending_shells.clear();
        self.queue.clear();
        self.pending_steers.clear();
        self.pending_async_answers.clear();
        self.promoting_steers = 0;
        self.daemon_accepted_steers = 0;
        self.daemon_steer_ids.clear();
        self.expanded_user_messages.clear();
        self.steered_user_messages.clear();
        self.private_user_messages.clear();
        self.session_title = None;
        self.session_title_palette = 0;
        self.loading_session = false;
        self.pending_lazy_load = false;
        self.status.streaming = false;
        self.retry = None;
        if detached_remote || matches!(self.request, RequestState::Committing { .. }) {
            self.request = RequestState::Idle;
        }
    }

    /// 历史动画是否应推进：模型在流式/收尾、本地命令在跑，或仍有流式 assistant 投影。
    ///
    /// 主会话、子 agent 详情与 BTW 线程共用这一判据。BTW 不维护
    /// [`ChatStatus::streaming`]，只把在途回答记在消息状态上；只看 status 会让
    /// 旁路步骤标记冻结在实心（用户反馈 BTW 面板没有 step 闪烁）。
    pub fn is_animating(&self) -> bool {
        self.status.streaming
            || self.request.is_busy()
            || self.has_running_shell()
            || self
                .messages
                .iter()
                .rev()
                .any(|message| message.role == "assistant" && message.status == "streaming")
    }

    /// 是否仍有**前台**本地命令在途（已提交待 spawn 或消息仍在前台运行中）。
    ///
    /// 被用户按 `Ctrl+B` 移至后台的 `!cmd` 不再阻塞普通聊天输入与自动汇报。
    pub fn has_running_shell(&self) -> bool {
        !self.pending_shells.is_empty()
            || self.messages.iter().any(|message| {
                message
                    .shell
                    .as_ref()
                    .is_some_and(UserShellView::is_foreground_running)
            })
    }

    /// 将当前所有前台运行中的 `!cmd` 标记为后台，返回被切后台的条数。
    pub fn background_foreground_user_shells(&mut self) -> usize {
        let mut count = 0;
        for message in &mut self.messages {
            if let Some(shell) = message.shell.as_mut()
                && shell.is_foreground_running()
            {
                shell.backgrounded = true;
                count += 1;
            }
        }
        count
    }

    /// 当前流式 assistant 消息是否包含正在前台运行的 `exec_command` 工具调用。
    pub fn has_running_exec_command(&self) -> bool {
        let RequestState::Streaming { assistant_id, .. } = &self.request else {
            return false;
        };
        self.messages
            .iter()
            .rev()
            .find(|message| message.id == *assistant_id)
            .is_some_and(|message| {
                message.steps.iter().any(|step| match step {
                    crate::app::state::AssistantStepView::Tool { call, .. } => {
                        call.name == "exec_command"
                            && matches!(
                                call.status,
                                crate::app::state::ToolStatus::Pending
                                    | crate::app::state::ToolStatus::Running
                            )
                    }
                    _ => false,
                })
            })
    }

    /// 仍在运行的本地命令消息 ID（停止目标）。
    pub fn running_shell_ids(&self) -> Vec<String> {
        self.messages
            .iter()
            .filter(|message| {
                message
                    .shell
                    .as_ref()
                    .is_some_and(UserShellView::is_running)
            })
            .map(|message| message.id.clone())
            .collect()
    }

    /// 按消息 ID 定位 shell 记录（可变）。
    pub fn shell_message_mut(&mut self, message_id: &str) -> Option<&mut UserShellView> {
        self.messages
            .iter_mut()
            .find(|message| message.id == message_id)
            .and_then(|message| message.shell.as_mut())
    }

    /// 按消息 ID 定位消息并标记状态（迟到的终态不得被覆盖由调用方负责比较）。
    pub fn shell_status_mut(&mut self, message_id: &str) -> Option<&mut String> {
        self.messages
            .iter_mut()
            .find(|message| message.id == message_id)
            .map(|message| &mut message.status)
    }

    /// 卡片某区域是否展开（按 `(message_id, slot, section)` 定位，默认折叠）。
    pub fn section_is_expanded(&self, message_id: &str, slot: &str, section: CardSection) -> bool {
        self.detail_expanded
            .iter()
            .find(|(message, key, part, _)| {
                message == message_id && key == slot && *part == section
            })
            .is_some_and(|(_, _, _, expanded)| *expanded)
    }

    /// 卡片主体（整卡 / 命令参数）是否展开。
    pub fn detail_is_expanded(&self, message_id: &str, slot: &str) -> bool {
        self.section_is_expanded(message_id, slot, CardSection::Body)
    }

    /// 切换卡片某区域的展开状态，返回新状态；收起 MCP/Web 结果区时将分页窗口归零。
    pub fn toggle_section(&mut self, message_id: &str, slot: &str, section: CardSection) -> bool {
        let next = !self.section_is_expanded(message_id, slot, section);
        if let Some(existing) = self
            .detail_expanded
            .iter_mut()
            .find(|(message, key, part, _)| {
                message == message_id && key == slot && *part == section
            })
        {
            existing.3 = next;
        } else {
            self.detail_expanded
                .push((message_id.to_string(), slot.to_string(), section, next));
        }
        if !next {
            self.reset_tool_result_window(message_id, slot, section);
        }
        next
    }

    /// 点击工具卡片 `… N more lines` 续页提示行：按当前页长校验后从已落库 `result_json` 追加下一批，绝不关闭卡片。
    pub fn expand_tool_more(
        &mut self,
        message_id: &str,
        call_id: &str,
        section: CardSection,
        expected_shown: usize,
    ) -> bool {
        let body_expanded = self.section_is_expanded(message_id, call_id, CardSection::Body);
        let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id) else {
            return false;
        };
        let Some(call) = message.tool_mut(call_id) else {
            return false;
        };
        let raw = call.result_json.clone();
        match call.detail.as_deref_mut() {
            Some(super::ToolDetailView::Mcp(view))
                if section == CardSection::Body
                    && body_expanded
                    && view.result.len() == expected_shown =>
            {
                view.expand_result_page(raw.as_deref())
            }
            Some(super::ToolDetailView::WebSearch(view))
                if section == CardSection::Output && view.result.len() == expected_shown =>
            {
                view.expand_result_page(raw.as_deref())
            }
            _ => false,
        }
    }

    fn reset_tool_result_window(&mut self, message_id: &str, call_id: &str, section: CardSection) {
        let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id) else {
            return;
        };
        let Some(call) = message.tool_mut(call_id) else {
            return;
        };
        match call.detail.as_deref_mut() {
            Some(super::ToolDetailView::Mcp(view)) if section == CardSection::Body => {
                view.reset_result_window();
            }
            Some(super::ToolDetailView::WebSearch(view)) if section == CardSection::Output => {
                view.reset_result_window();
            }
            _ => {}
        }
    }

    /// 切换卡片主体的展开状态，返回新状态。
    pub fn toggle_detail(&mut self, message_id: &str, slot: &str) -> bool {
        self.toggle_section(message_id, slot, CardSection::Body)
    }

    /// 汇报块已追加的展开批次数（0 表示首次展开的固定窗口）。
    pub fn report_expand_steps(&self, message_id: &str, slot: &str) -> usize {
        self.report_expand_steps
            .iter()
            .find(|(message, key, _)| message == message_id && key == slot)
            .map_or(0, |(_, _, steps)| *steps)
    }

    /// 点 `… N more lines`：汇报块再追加固定一批正文，返回新的批次数。
    pub fn expand_report_more(&mut self, message_id: &str, slot: &str) -> usize {
        if let Some(existing) = self
            .report_expand_steps
            .iter_mut()
            .find(|(message, key, _)| message == message_id && key == slot)
        {
            existing.2 = existing.2.saturating_add(1);
            return existing.2;
        }
        self.report_expand_steps
            .push((message_id.to_string(), slot.to_string(), 1));
        1
    }

    /// 收起汇报块时清空追加批次；下次展开从第一批重新开始。
    pub fn clear_report_expand(&mut self, message_id: &str, slot: &str) {
        self.report_expand_steps
            .retain(|(message, key, _)| message != message_id || key != slot);
    }

    /// thinking 块是否展开：**默认折叠**（生成中也不自动展开），只有用户显式点击头部
    /// 才展开；生成结束不会强制展开或收起。`step_index` 是时间线步骤下标。
    pub fn reasoning_expanded(&self, message_index: usize, step_index: usize) -> bool {
        self.thinking_toggled
            .iter()
            .find(|(message, step, _)| *message == message_index && *step == step_index)
            .is_some_and(|(_, _, expanded)| *expanded)
    }

    /// 该思考块是否仍在生成：该步骤是 Reasoning、其独立完成字段为空、且消息仍在流中。
    /// 不要求它是最后一个 reasoning 块（`reasoning -> text -> reasoning` 交错同样正确）。
    pub fn reasoning_streaming(&self, message_index: usize, step_index: usize) -> bool {
        let Some(message) = self.messages.get(message_index) else {
            return false;
        };
        if message.status != "streaming" {
            return false;
        }
        matches!(
            message.step_at(step_index),
            Some(AssistantStepView::Part { part, .. }) if part.reasoning_open()
        )
    }
}

#[cfg(test)]
mod tests;

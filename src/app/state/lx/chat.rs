//! lx 聊天会话状态：每窗格的会话引用、请求状态机与消息展示数据。
//!
//! 仅存纯数据（DB connection/HTTP handle 不进 `AppState`）；
//! 请求状态机按 `RequestState` 约束合法状态转换。
//! 消息展示用**单一有序步骤时间线**（[`AssistantStepView`]），正文/思考/工具调用共用
//! 同一 `position` 编号空间；流事件的状态转换见 [`stream`]。

use crate::config::ai::{AiSettings, ModelSelection};
use crate::db::chat::Usage;

pub mod file_diff;
mod image;
pub mod private;
pub mod shell;
pub mod steer;
mod steps;
mod stream;
pub mod subagent_view;
pub mod tool_view;
mod usage;

pub use file_diff::{DiffHunkView, DiffLineView, FileChangeView, FileDiffDetailView, FileDiffView};
pub use image::{GeneratedImageOriginal, OriginalImageDownloadState};
pub use shell::{PendingShell, QueuedSubmission, UserShellView};
pub use steer::{PendingSteer, SteerBatch, build_batch};
pub use steps::{
    AssistantStepView, ChatMessageView, ChatPartView, ToolCallView, ToolStatus, ToolSummary,
    relativize_project_path,
};
pub use tool_view::{
    AskAnsweredView, AskDetailView, CommandView, InteractionAction, McpDetailView, McpImageView,
    PlanSnapshotView, PlanStepView, ProcessInteractionView, ProcessStateView, SearchDetailView,
    SearchMatchView, SubagentDetailView, ToolDetailView, WebSearchDetailView,
};

/// 最近使用模型的保留条数（对齐 opencode `recentModels` 的 10 条上限）。
pub const MODEL_RECENT_LIMIT: usize = 10;

/// 模型配置快照：设置页保存后由事件层更新；发送时冻结成 `FrozenModel`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelsSnapshot {
    /// 解析后的 ai 配置（含全部供应商与模型）。
    pub settings: AiSettings,
}

impl ModelsSnapshot {
    /// 是否存在可发送的有效默认模型（provider 启用、模型存在、有 Key）。
    pub fn default_selection(&self) -> Option<ModelSelection> {
        self.validated_selection(self.settings.default_model.as_ref())
    }

    /// 是否存在可发送的有效标题模型（provider 启用、模型存在、有 Key）。
    pub fn title_selection(&self) -> Option<ModelSelection> {
        self.validated_selection(self.settings.title_summary.as_ref())
    }

    /// 是否存在可发送的有效 recap 模型（provider 启用、模型存在、有 Key）。
    pub fn recap_selection(&self) -> Option<ModelSelection> {
        self.validated_selection(self.settings.recap_summary.as_ref())
    }

    /// 无窗格选择时的兜底：`defaultModel` → `recentModels`（最近优先、逐条校验）
    /// → 第一个可用模型。
    pub fn fallback_selection(&self) -> Option<ModelSelection> {
        if let Some(selection) = self.default_selection() {
            return Some(selection);
        }
        if let Some(selection) = self
            .settings
            .recent_models
            .iter()
            .find_map(|selection| self.validated_selection(Some(selection)))
        {
            return Some(selection);
        }
        self.first_available_selection()
    }

    /// 第一个可用模型：已启用 + 有 Key 的供应商下按配置顺序取第一个模型。
    fn first_available_selection(&self) -> Option<ModelSelection> {
        crate::app::state::lx::slash::ModelPicker::candidates(&self.settings)
            .into_iter()
            .next()
            .map(|candidate| candidate.selection)
    }

    /// 记录一次实际使用的模型：同 `provider/model` 去重后移到队首（覆盖最新 variant），
    /// 截断到 [`MODEL_RECENT_LIMIT`] 条。返回是否有变化（无变化不触发落盘）。
    pub fn remember_model(&mut self, selection: &ModelSelection) -> bool {
        let mut next = Vec::with_capacity(MODEL_RECENT_LIMIT);
        next.push(selection.clone());
        for existing in &self.settings.recent_models {
            if existing.provider == selection.provider && existing.model == selection.model {
                continue;
            }
            if next.len() >= MODEL_RECENT_LIMIT {
                break;
            }
            next.push(existing.clone());
        }
        if self.settings.recent_models == next {
            return false;
        }
        self.settings.recent_models = next;
        true
    }

    pub(crate) fn validated_selection(
        &self,
        selection: Option<&ModelSelection>,
    ) -> Option<ModelSelection> {
        let selection = selection?;
        let provider = self.settings.providers.get(&selection.provider)?;
        if !self
            .settings
            .enabled_providers
            .contains(&selection.provider)
        {
            return None;
        }
        provider.models.get(&selection.model)?;
        let has_key = provider
            .options
            .api_key
            .as_deref()
            .is_some_and(|key| !key.is_empty());
        if !has_key {
            return None;
        }
        // 失效 variant 不拖垮整个模型：交给 normalize 回落到模型默认等级。
        Some(self.normalize_selection(selection.clone()))
    }

    /// 为 Prompt 模板块 `/title` 解析有效模型：优先 `titleSummary`，回退 `defaultModel`。
    pub fn resolve_prompt_title_model(&self) -> Option<FrozenModel> {
        if let Some(selection) = self.title_selection() {
            let normalized = self.normalize_selection(selection);
            if let Some(frozen) = FrozenModel::resolve(self, &normalized) {
                return Some(frozen);
            }
        }
        let selection = self.default_selection()?;
        let normalized = self.normalize_selection(selection);
        FrozenModel::resolve(self, &normalized)
    }

    /// 为 `lx` 新会话自动标题解析有效模型：优先 `titleSummary`，回退会话当前生效选择，再回退 `defaultModel`。
    pub fn resolve_session_title_model(
        &self,
        fallback_selection: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        if let Some(selection) = self.title_selection() {
            let normalized = self.normalize_selection(selection);
            if let Some(frozen) = FrozenModel::resolve(self, &normalized) {
                return Some(frozen);
            }
        }
        if let Some(selection) = self.validated_selection(fallback_selection) {
            let normalized = self.normalize_selection(selection);
            if let Some(frozen) = FrozenModel::resolve(self, &normalized) {
                return Some(frozen);
            }
        }
        let selection = self.default_selection()?;
        let normalized = self.normalize_selection(selection);
        FrozenModel::resolve(self, &normalized)
    }

    /// 为 recap 解析有效模型：优先 `recapSummary`，回退会话当前生效选择，再回退 `defaultModel`。
    pub fn resolve_recap_model(
        &self,
        fallback_selection: Option<&ModelSelection>,
    ) -> Option<FrozenModel> {
        if let Some(selection) = self.recap_selection() {
            let normalized = self.normalize_selection(selection);
            if let Some(frozen) = FrozenModel::resolve(self, &normalized) {
                return Some(frozen);
            }
        }
        if let Some(selection) = self.validated_selection(fallback_selection) {
            let normalized = self.normalize_selection(selection);
            if let Some(frozen) = FrozenModel::resolve(self, &normalized) {
                return Some(frozen);
            }
        }
        let selection = self.default_selection()?;
        let normalized = self.normalize_selection(selection);
        FrozenModel::resolve(self, &normalized)
    }

    /// 该选择对应模型的有效 transport（模型级覆盖优先）。
    pub fn transport_of(&self, selection: &ModelSelection) -> Option<String> {
        let provider = self.settings.providers.get(&selection.provider)?;
        let model = provider.models.get(&selection.model)?;
        Some(
            model
                .transport
                .map(|transport| transport.as_str())
                .unwrap_or_else(|| provider.kind.as_str())
                .to_string(),
        )
    }

    /// 该选择对应模型的 base URL 与 Key。
    pub fn endpoint_of(&self, selection: &ModelSelection) -> Option<(String, String)> {
        let provider = self.settings.providers.get(&selection.provider)?;
        let key = provider
            .options
            .api_key
            .clone()
            .filter(|key| !key.is_empty())?;
        Some((provider.options.base_url.clone(), key))
    }

    /// 该选择对应模型的上下文/输出上限。
    pub fn limits_of(&self, selection: &ModelSelection) -> (Option<u64>, Option<u64>) {
        let Some(model) = self
            .settings
            .providers
            .get(&selection.provider)
            .and_then(|provider| provider.models.get(&selection.model))
        else {
            return (None, None);
        };
        match &model.limit {
            Some(limit) => (Some(limit.context), Some(limit.output)),
            None => (None, None),
        }
    }

    /// 模型展示名：配置里的 `name`，缺失回退模型 id（历史行统计用）。
    pub fn model_display_name(&self, provider_key: &str, model_id: &str) -> String {
        self.settings
            .providers
            .get(provider_key)
            .and_then(|provider| provider.models.get(model_id))
            .map(|model| model.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| model_id.to_string())
    }

    /// 该选择对应模型的思考等级参数对象（variants 的 value）。
    pub fn variant_params_of(&self, selection: &ModelSelection) -> Option<serde_json::Value> {
        let variant = selection.variant.as_ref()?;
        let model = self
            .settings
            .providers
            .get(&selection.provider)?
            .models
            .get(&selection.model)?;
        model.variants.get(variant).cloned()
    }

    /// 规范化选择：显式 `variant` 失效或缺失时回落模型配置里的默认思考等级
    /// （模型 `variant` 字段），使「配了默认等级」的模型开箱即用（如 deepseek 思考）。
    pub fn normalize_selection(&self, mut selection: ModelSelection) -> ModelSelection {
        let Some(model) = self
            .settings
            .providers
            .get(&selection.provider)
            .and_then(|provider| provider.models.get(&selection.model))
        else {
            return selection;
        };
        let valid = selection
            .variant
            .as_ref()
            .is_some_and(|variant| model.variants.contains_key(variant));
        if !valid {
            selection.variant = model.variant.clone();
        }
        selection
    }

    /// 流式空闲超时。
    pub fn idle_timeout_ms(&self) -> u64 {
        self.settings.idle_timeout_ms()
    }

    /// 标题生成语言配置（缺省为 `Auto` 自动跟随用户输入语言）。
    pub fn title_language(&self) -> crate::config::ai::TitleLanguage {
        self.settings.effective_title_language()
    }

    /// 该模型选择是否支持图像输入（严格按 `modalities.input` 含 `"image"` 判定）。
    pub fn supports_image_input_of(&self, selection: &ModelSelection) -> bool {
        self.settings
            .providers
            .get(&selection.provider)
            .and_then(|provider| provider.models.get(&selection.model))
            .is_some_and(crate::config::ai::ModelConfig::supports_image_input)
    }
}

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
    /// 整个对话累计缓存命中率（Σcache_read / Σinput，0..=100）；无数据为 None。
    pub cache_hit_percent: Option<u64>,
    /// 是否正在生成（决定 loading 行与 Esc 停止待命是否生效）。
    pub streaming: bool,
    /// 上下文裁剪省略提示（一次性）。
    pub omitted_turns: Option<usize>,
    /// 阻塞（队首输入校验失败）的子 agent 数（底部状态行异常提醒）。
    pub blocked_subagents: usize,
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

/// 可点击折叠/展开的聊天历史块。
///
/// 既回答「按下这里点的是哪一块」（松开时切换折叠），也回答「鼠标现在悬在哪一块」
/// （折叠内容提亮 / 思考块恢复品红）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardTarget {
    /// 工具卡片（按稳定 ID 定位，与展开状态同一口径）。
    Tool {
        message_id: String,
        call_id: String,
        section: CardSection,
    },
    /// 思考块（按时间线步骤下标定位，与 [`LxChat::reasoning_expanded`] 同口径）。
    Thinking {
        message_index: usize,
        step_index: usize,
    },
    /// 本地命令卡片（按稳定消息 ID 定位；折叠状态存 detail_expanded 的 `shell` 槽）。
    Shell {
        message_id: String,
        section: CardSection,
    },
    /// compact 检查点条目（按检查点 ID 定位；默认折叠）。
    Compact { checkpoint_id: String },
    /// 模型切换提示条目（按切换记录 ID 定位；默认折叠）。
    ModelSwitch { switch_id: String },
    /// 沙箱权限切换提示条目（按切换记录 ID 定位；默认折叠）。
    PermissionSwitch { switch_id: String },
    /// 消息末尾的预览图片附件文件名（点击在系统文件管理器中定位该文件）。
    Attachment { path: String },
    /// 助手生成图片右侧的原图下载按钮（点击下载原图到配置目录，已下载则定位原图）。
    DownloadOriginalImage { attachment_id: String },
    /// 消息尾部 recap 系统事件卡（按消息 ID 定位）。
    Recap { message_id: String },
    /// 子 agent 汇报块（按消息 ID + agent ID 定位；槽位 `report:<agent_id>`）。
    Report {
        message_id: String,
        agent_id: String,
        /// 点击的是 `… N more lines`：追加固定一批正文；false 时折叠整块。
        more: bool,
    },
    /// 子 agent 卡片里的 agent 链接：打开 Agents 面板并定位。
    OpenAgent { agent_id: String },
    /// 用户消息正文折叠/展开（按稳定消息 ID 定位）。
    UserMessage { message_id: String },
    /// 用户消息内的折叠粘贴芯片展开/折叠（按消息 ID + 粘贴块哈希 + 出现序号定位）。
    UserPaste {
        message_id: String,
        paste_id: u64,
        occurrence: usize,
    },
    /// Markdown 超链接（`Ctrl + 点击` 在系统默认浏览器中打开该 URL）。
    OpenUrl { url: String },
}

/// 卡片内可独立折叠的区域：命令卡片拆分为参数区与输出区，其余卡片只有 [`Self::Body`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardSection {
    /// 卡片主体（文件差异 / 普通工具详情 / 命令参数）。
    Body,
    /// 命令卡片的输出区。
    Output,
}

/// 本地命令卡片在 [`LxChat::detail_expanded`] 里的槽位（它没有 call_id）。
pub const SHELL_SLOT: &str = "shell";

/// 单窗格的聊天状态：会话引用、历史视图与请求状态机。
#[derive(Debug)]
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
    /// 会话 revision（撤销预检与迟到结果防护）。
    pub revision: u64,
    /// 请求状态机。
    pub request: RequestState,
    /// 历史视图滚动：是否跟随底部（用户上滚后暂停）。
    pub follow_bottom: bool,
    /// 上下文占用分子：最近一次**同模型**请求的输入 + 输出 token；None 表示未知（整段隐藏）。
    pub context_tokens: Option<u64>,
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
    /// 键盘选中的可展开工具卡片：(message_id, call_id)；None 表示未选中。
    pub selected_tool: Option<(String, String)>,
    /// 键盘选中的 compact 检查点（没有工具卡片时 Alt+↑/↓ 的切换目标）。
    pub selected_compact: Option<String>,
    /// 当前计划快照（最近一次**成功提交**的 update_plan）；失败/中断不覆盖。
    pub plan: Option<PlanSnapshotView>,
    /// 已提交、尚未收到 spawn 回执的本地命令（按提交顺序）。
    pub pending_shells: Vec<PendingShell>,
    /// 忙时排队、空闲后按 FIFO 分派的提交（只保存在内存，重启不执行）。
    pub queue: Vec<QueuedSubmission>,
    /// 已提交、尚未注入当前轮的 steer（按提交顺序；只存在内存）。
    pub pending_steers: Vec<PendingSteer>,
    /// 正常结束后正在提升为下一轮的 pending 条数；`on_turn_committed` 据此消费。
    pub promoting_steers: usize,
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
    /// 侧栏 Agents 条目的临时显示标题（仅内存；不改会话标题、不落库、
    /// 不影响输入框右上角标题胶囊与 `/resume` 列表）。
    pub agent_title_override: Option<crate::app::state::AgentTitleOverride>,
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
    pub fn new() -> Self {
        Self {
            session_id: None,
            selection: None,
            messages: Vec::new(),
            message_times: std::collections::HashMap::new(),
            image_originals: std::collections::HashMap::new(),
            notices: Vec::new(),
            revision: 0,
            request: RequestState::Idle,
            follow_bottom: true,
            context_tokens: None,
            last_tokens_model: None,
            step_usage: Usage::default(),
            omitted_turns_notice: None,
            generation_counter: 0,
            status: ChatStatus::default(),
            thinking_toggled: Vec::new(),
            turn_started_at_ms: None,
            history_scroll: 0,
            viewport_top: None,
            loading_frame: 0,
            hover: None,
            turn_elapsed_ms: None,
            jump_bottom_hover: false,
            stop_armed_at: None,
            main_stopped: false,
            suppressed_prompt_header: None,
            detail_expanded: Vec::new(),
            expanded_user_messages: std::collections::HashSet::new(),
            steered_user_messages: std::collections::HashSet::new(),
            private_user_messages: std::collections::HashSet::new(),
            report_expand_steps: Vec::new(),
            selected_tool: None,
            selected_compact: None,
            plan: None,
            pending_shells: Vec::new(),
            queue: Vec::new(),
            pending_steers: Vec::new(),
            promoting_steers: 0,
            project_root: None,
            stream_assistant: None,
            session_title: None,
            session_title_palette: 0,
            loading_session: false,
            pending_lazy_load: false,
            agent_title_override: None,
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

    /// 复位**会话级**展示状态（`/new`、会话删除、切换到别的会话共用）：`plan` 会拼进
    /// 本轮 system 上下文，`selected_tool` 残留会指向已删除的消息，两者都不能跨会话继承。
    pub fn reset_session_view(&mut self) {
        self.session_id = None;
        self.messages.clear();
        self.message_times.clear();
        self.image_originals.clear();
        self.notices.clear();
        self.revision = 0;
        self.follow_bottom = true;
        self.input_tokens_reset();
        self.thinking_toggled.clear();
        self.turn_started_at_ms = None;
        self.turn_elapsed_ms = None;
        self.main_stopped = false;
        self.history_scroll = 0;
        self.viewport_top = None;
        self.detail_expanded.clear();
        self.report_expand_steps.clear();
        self.hover = None;
        self.selected_tool = None;
        self.selected_compact = None;
        self.plan = None;
        // 会话解绑：未执行的命令与排队项不得漂移到新会话执行。
        self.pending_shells.clear();
        self.queue.clear();
        self.pending_steers.clear();
        self.promoting_steers = 0;
        self.expanded_user_messages.clear();
        self.steered_user_messages.clear();
        self.private_user_messages.clear();
        self.session_title = None;
        self.session_title_palette = 0;
        self.loading_session = false;
        self.pending_lazy_load = false;
        self.agent_title_override = None;
        self.status.streaming = false;
        if matches!(self.request, RequestState::Committing { .. }) {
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

    /// 是否仍有本地命令在途（已提交待 spawn 或消息仍显示运行中）。
    pub fn has_running_shell(&self) -> bool {
        !self.pending_shells.is_empty()
            || self.messages.iter().any(|message| {
                message
                    .shell
                    .as_ref()
                    .is_some_and(UserShellView::is_running)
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

    /// 切换卡片某区域的展开状态，返回新状态。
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
            return next;
        }
        self.detail_expanded
            .push((message_id.to_string(), slot.to_string(), section, next));
        next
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

    /// thinking 块是否展开：**默认折叠**（生成中也不自动展开），只有用户显式点击头部或
    /// `Ctrl+T` 才展开；生成结束不会强制展开或收起。`step_index` 是时间线步骤下标。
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

    /// 切换 thinking 块展开状态（记录显式选择，覆盖流中自动展开）。
    ///
    /// `step_index` 为时间线步骤下标（与 [`Self::reasoning_expanded`] 同口径）。
    pub fn toggle_reasoning(&mut self, message_index: usize, step_index: usize) {
        let next = !self.reasoning_expanded(message_index, step_index);
        if let Some(existing) = self
            .thinking_toggled
            .iter_mut()
            .find(|(message, step, _)| *message == message_index && *step == step_index)
        {
            existing.2 = next;
            return;
        }
        self.thinking_toggled
            .push((message_index, step_index, next));
    }

    /// 当前选择；无有效窗格级选择时回落 `defaultModel` → `recentModels` → 第一个可用
    /// 模型。统一规范化：显式 variant 失效或缺失时回落模型默认思考等级，否则「只配了
    /// 模型默认等级」的模型永远不会带上思考参数。
    pub fn effective_selection(&self, models: &ModelsSnapshot) -> Option<ModelSelection> {
        // 窗格选择必须与 fallback 使用同一套可发送校验：供应商启用、模型存在、有 Key；
        // variant 失效只回落默认等级，不丢弃模型。失效窗格选择不得压住回退链。
        if let Some(selection) = &self.selection
            && let Some(selection) = models.validated_selection(Some(selection))
        {
            return Some(selection);
        }
        models
            .fallback_selection()
            .map(|selection| models.normalize_selection(selection))
    }

    /// 当前仍在流转的 assistant 消息的只读引用。**按本轮 `assistant_id` 定位**，
    /// 不能取 `messages.last()`：本地命令记录可能追加在流式 assistant 之后。
    pub fn streaming_message(&self) -> Option<&ChatMessageView> {
        match &self.request {
            RequestState::Streaming { assistant_id, .. } => self
                .messages
                .iter()
                .find(|message| message.id == *assistant_id && message.role == "assistant"),
            _ => self
                .messages
                .last()
                .filter(|message| message.role == "assistant" && message.status == "streaming"),
        }
    }

    /// 当前仍在流转的 assistant 消息的可变引用（按 `assistant_id` 定位）。
    pub(crate) fn streaming_message_mut(&mut self) -> Option<&mut ChatMessageView> {
        // 多目标旁路流：同一展示历史里可能同时有多条 streaming 助手消息，
        // 事件层按 assistant ID 显式指定目标，避免取到兄弟目标的半截消息。
        if let Some(assistant_id) = self.stream_assistant.clone() {
            return self
                .messages
                .iter_mut()
                .find(|message| message.id == assistant_id && message.role == "assistant");
        }
        let assistant_id = match &self.request {
            RequestState::Streaming { assistant_id, .. } => Some(assistant_id.clone()),
            _ => None,
        };
        match assistant_id {
            Some(assistant_id) => self
                .messages
                .iter_mut()
                .find(|message| message.id == assistant_id && message.role == "assistant"),
            None => self
                .messages
                .last_mut()
                .filter(|message| message.role == "assistant" && message.status == "streaming"),
        }
    }

    /// 提取当前会话中用户历史消息发送过的所有文件及引用路径（按最近使用逆序去重）。
    pub fn user_history_reference_paths(&self) -> Vec<(String, bool)> {
        let mut seen = std::collections::HashSet::new();
        let mut results = Vec::new();

        for msg in self.messages.iter().rev() {
            if msg.role != "user" {
                continue;
            }
            // 1. 从 attachments 提取
            for att in &msg.attachments {
                let path = att.source_path.as_deref().unwrap_or(&att.label);
                let trimmed = path.trim_matches('/');
                if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                    let is_dir = att.kind == crate::db::chat::MessageAttachmentKind::Folder;
                    results.push((trimmed.to_string(), is_dir));
                }
            }
            // 2. 从正文中提取显式 @ 提及（先遮蔽折叠粘贴块正文）
            for step in &msg.steps {
                if let AssistantStepView::Part { part, .. } = step
                    && part.kind == crate::chat::events::PartKind::Text
                {
                    let masked = crate::app::paste::mask_pasted_text(&part.content);
                    for (path, is_dir) in crate::app::markdown::extract_mention_paths(&masked) {
                        let trimmed = path.trim_matches('/');
                        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                            results.push((trimmed.to_string(), is_dir));
                        }
                    }
                }
            }
        }
        results
    }
}

#[cfg(test)]
mod tests;

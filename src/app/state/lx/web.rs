//! AI Web 三站点（DeepSeek / Gemini / Grok）、模型与思考等级配置及云端会话前缀。

use crate::config::ai::ModelSelection;
use crate::ui::text;

use super::slash::{ModelCandidate, ModelPicker, ModelPickerStage, PanelWindow};

/// AI Web 内存会话的通用 ID 前缀（不写库，仅供流事件归属判断）。
pub const AI_WEB_SESSION_PREFIX: &str = "ai-web-";

/// 映射自 DeepSeek 云端真实会话的 ID 前缀。
pub const AI_WEB_DEEPSEEK_SESSION_PREFIX: &str = "ai-web-ds-";

/// 映射自 Gemini 云端真实会话的 ID 前缀。
pub const AI_WEB_GEMINI_SESSION_PREFIX: &str = "ai-web-gm-";

/// 映射自 Grok 云端真实会话的 ID 前缀。
pub const AI_WEB_GROK_SESSION_PREFIX: &str = "ai-web-grok-";

/// AI Web 支持的目标站点。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum AiWebSite {
    #[default]
    Deepseek,
    Gemini,
    Grok,
}

impl AiWebSite {
    /// 全部 AI Web 站点的显示顺序。
    pub const ALL: [AiWebSite; 3] = [AiWebSite::Deepseek, AiWebSite::Gemini, AiWebSite::Grok];

    /// 二级焦点下 `→` 循环切换站点（`DeepSeek → Gemini → Grok → DeepSeek`）。
    pub const fn next(self) -> Self {
        match self {
            Self::Deepseek => Self::Gemini,
            Self::Gemini => Self::Grok,
            Self::Grok => Self::Deepseek,
        }
    }

    /// 二级焦点下 `←` 循环切换站点（`DeepSeek → Grok → Gemini → DeepSeek`）。
    pub const fn prev(self) -> Self {
        match self {
            Self::Deepseek => Self::Grok,
            Self::Gemini => Self::Deepseek,
            Self::Grok => Self::Gemini,
        }
    }

    /// 该站点关联云端真实会话时的本地 ID 前缀。
    pub fn remote_session_prefix(self) -> &'static str {
        match self {
            Self::Deepseek => AI_WEB_DEEPSEEK_SESSION_PREFIX,
            Self::Gemini => AI_WEB_GEMINI_SESSION_PREFIX,
            Self::Grok => AI_WEB_GROK_SESSION_PREFIX,
        }
    }

    /// 将云端真实会话 ID 包装为带站点前缀的本地会话 ID。
    pub fn format_remote_session_id(self, remote_id: &str) -> String {
        format!("{}{remote_id}", self.remote_session_prefix())
    }

    /// 从 `/model` 候选的 `provider` 标签反解站点；非 AI Web 供应商返回 `None`。
    pub fn from_label(label: &str) -> Option<Self> {
        let label = label.trim();
        Self::ALL
            .into_iter()
            .find(|site| text::ai_web_site_label(*site).eq_ignore_ascii_case(label))
    }
}

impl From<AiWebSite> for crate::config::web::AiWebSiteId {
    fn from(site: AiWebSite) -> Self {
        match site {
            AiWebSite::Deepseek => Self::Deepseek,
            AiWebSite::Gemini => Self::Gemini,
            AiWebSite::Grok => Self::Grok,
        }
    }
}

/// AI Web 提示词注入的 UI 展示三态（纯派生，供首页下方说明与输入框右上角标识共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiWebPromptIndicator {
    /// 首页已配置且开启，或当前会话首轮已注入。
    Active,
    /// 首页已配置但手动关闭，或当前会话首轮未注入。
    Off,
    /// 首页当前站点未配置提示词（trim 后为空）。
    Unconfigured,
}

/// 计算当前 AI Web 窗格应显示的提示词注入状态。
///
/// - 对话中（`ai_web_session_prompt_injected == Some(b)`）：锁定展示本次对话首轮的真实注入结果；
/// - 首页态（`None`）：实时读取全局 `AiWebPromptsConfig` 中当前站点的配置与开关状态。
pub fn resolve_ai_web_prompt_indicator(
    lx: &super::Lx,
    prompts: &crate::config::web::AiWebPromptsConfig,
) -> AiWebPromptIndicator {
    if let Some(injected) = lx.ai_web_session_prompt_injected {
        return if injected {
            AiWebPromptIndicator::Active
        } else {
            AiWebPromptIndicator::Off
        };
    }
    if !prompts.has_prompt(lx.ai_web_site) {
        AiWebPromptIndicator::Unconfigured
    } else if prompts.site(lx.ai_web_site).enabled {
        AiWebPromptIndicator::Active
    } else {
        AiWebPromptIndicator::Off
    }
}

/// Gemini 网页端支持的模型档位（对齐 `https://gemini.google.com/app` 模式选择器）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GeminiWebModel {
    FlashLite35,
    #[default]
    Flash38,
    Pro31,
    Argon4,
}

impl GeminiWebModel {
    pub const ALL: [GeminiWebModel; 4] =
        [Self::FlashLite35, Self::Flash38, Self::Pro31, Self::Argon4];

    /// 模型唯一键（用于 `ModelSelection.model` 与脚本参数 `PARAMS.model`）。
    pub fn id(self) -> &'static str {
        match self {
            Self::FlashLite35 => text::GEMINI_WEB_MODEL_FLASH_LITE,
            Self::Flash38 => text::GEMINI_WEB_MODEL_FLASH,
            Self::Pro31 => text::GEMINI_WEB_MODEL_PRO,
            Self::Argon4 => text::GEMINI_WEB_MODEL_ARGON,
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|m| m.id().eq_ignore_ascii_case(id.trim()))
    }
}

/// Grok 网页端支持的模型档位（对齐 `https://grok.com/` 的模型菜单）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GrokWebModel {
    #[default]
    Fast,
    Build,
}

impl GrokWebModel {
    pub const ALL: [GrokWebModel; 2] = [Self::Fast, Self::Build];

    /// 模型唯一键（用于 `ModelSelection.model` 与脚本参数 `PARAMS.model`）。
    pub fn id(self) -> &'static str {
        match self {
            Self::Fast => text::GROK_WEB_MODEL_FAST,
            Self::Build => text::GROK_WEB_MODEL_BUILD,
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|m| m.id().eq_ignore_ascii_case(id.trim()))
    }
}

/// Gemini 网页端支持的思考等级（对齐模式选择器中的「思考等级：低 / 中 / 高」）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GeminiThinkingLevel {
    #[default]
    Low,
    Medium,
    High,
}

impl GeminiThinkingLevel {
    pub const ALL: [GeminiThinkingLevel; 3] = [Self::Low, Self::Medium, Self::High];

    pub fn id(self) -> &'static str {
        match self {
            Self::Low => text::GEMINI_THINKING_LOW,
            Self::Medium => text::GEMINI_THINKING_MEDIUM,
            Self::High => text::GEMINI_THINKING_HIGH,
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|l| l.id().eq_ignore_ascii_case(id.trim()))
    }
}

/// DeepSeek 网页端深度思考模式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeepseekThinkingMode {
    #[default]
    DeepThink,
    Off,
}

impl DeepseekThinkingMode {
    pub const ALL: [DeepseekThinkingMode; 2] = [Self::DeepThink, Self::Off];

    pub fn id(self) -> &'static str {
        match self {
            Self::DeepThink => text::DEEPSEEK_THINKING_ON,
            Self::Off => text::DEEPSEEK_THINKING_OFF,
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|m| m.id().eq_ignore_ascii_case(id.trim()))
    }
}

/// 单窗格内各 AI Web 站点的独立模型与思考等级配置（纯内存态，不落库）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AiWebConfig {
    pub gemini_model: GeminiWebModel,
    pub gemini_thinking: GeminiThinkingLevel,
    pub deepseek_thinking: DeepseekThinkingMode,
    pub grok_model: GrokWebModel,
}

impl AiWebConfig {
    /// 当前站点生效的 `(model, thinking)` 参数对（供驱动脚本使用）。
    pub fn active_model_and_thinking(self, site: AiWebSite) -> (&'static str, &'static str) {
        match site {
            AiWebSite::Deepseek => (text::AI_WEB_SITE_DEEPSEEK, self.deepseek_thinking.id()),
            AiWebSite::Gemini => (self.gemini_model.id(), self.gemini_thinking.id()),
            AiWebSite::Grok => (self.grok_model.id(), ""),
        }
    }
}

/// 会话 ID 是否属于 AI Web 内存会话。
pub fn is_ai_web_session(session_id: &str) -> bool {
    session_id.starts_with(AI_WEB_SESSION_PREFIX)
}

/// 从本地会话 ID 解析所属站点与云端真实会话 ID。
pub fn ai_web_remote_session(session_id: &str) -> Option<(AiWebSite, &str)> {
    if let Some(id) = session_id
        .strip_prefix(AI_WEB_DEEPSEEK_SESSION_PREFIX)
        .filter(|id| !id.is_empty())
    {
        return Some((AiWebSite::Deepseek, id));
    }
    if let Some(id) = session_id
        .strip_prefix(AI_WEB_GEMINI_SESSION_PREFIX)
        .filter(|id| !id.is_empty())
    {
        return Some((AiWebSite::Gemini, id));
    }
    if let Some(id) = session_id
        .strip_prefix(AI_WEB_GROK_SESSION_PREFIX)
        .filter(|id| !id.is_empty())
    {
        return Some((AiWebSite::Grok, id));
    }
    None
}

impl ModelPicker {
    /// 为 AI Web 站点构造免本地 API Key 的第一级 `/model` 候选面板。
    pub fn for_ai_web(site: AiWebSite, config: AiWebConfig) -> Self {
        let (candidates, current) = match site {
            AiWebSite::Gemini => {
                let list: Vec<ModelCandidate> = GeminiWebModel::ALL
                    .into_iter()
                    .map(|model| ModelCandidate {
                        selection: ModelSelection {
                            provider: text::AI_WEB_SITE_GEMINI.to_string(),
                            model: model.id().to_string(),
                            variant: Some(config.gemini_thinking.id().to_string()),
                        },
                        provider_name: text::AI_WEB_SITE_GEMINI.to_string(),
                        model_name: model.id().to_string(),
                    })
                    .collect();
                let current_idx = GeminiWebModel::ALL
                    .into_iter()
                    .position(|model| model == config.gemini_model);
                (list, current_idx)
            }
            AiWebSite::Deepseek => {
                let list = vec![ModelCandidate {
                    selection: ModelSelection {
                        provider: text::AI_WEB_SITE_DEEPSEEK.to_string(),
                        model: text::AI_WEB_SITE_DEEPSEEK.to_string(),
                        variant: Some(config.deepseek_thinking.id().to_string()),
                    },
                    provider_name: text::AI_WEB_SITE_DEEPSEEK.to_string(),
                    model_name: text::AI_WEB_SITE_DEEPSEEK.to_string(),
                }];
                (list, Some(0))
            }
            AiWebSite::Grok => {
                let list: Vec<ModelCandidate> = GrokWebModel::ALL
                    .into_iter()
                    .map(|model| ModelCandidate {
                        selection: ModelSelection {
                            provider: text::AI_WEB_SITE_GROK.to_string(),
                            model: model.id().to_string(),
                            variant: None,
                        },
                        provider_name: text::AI_WEB_SITE_GROK.to_string(),
                        model_name: model.id().to_string(),
                    })
                    .collect();
                let current_idx = GrokWebModel::ALL
                    .into_iter()
                    .position(|model| model == config.grok_model);
                (list, current_idx)
            }
        };
        let active = current.unwrap_or(0);
        let len = candidates.len();
        Self {
            stage: ModelPickerStage::Models,
            candidates,
            favorites: Vec::new(),
            recent: Vec::new(),
            current,
            current_variant: None,
            window: PanelWindow::new(active),
            filter: String::new(),
            filtered: (0..len).collect(),
        }
    }
}

/// Web `/report` 纯内存报告生成在途状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebReportRunning {
    pub operation_id: String,
    pub source_session_id: Option<String>,
    /// 发起 `/report` 时所在的工作区索引：右侧 `Web` 完成交接时必须回到原工作区开标签页。
    pub source_workspace: usize,
    pub site: AiWebSite,
    pub target_entry: super::LxEntry,
    pub started_at_ms: i64,
    pub elapsed_ms: Option<i64>,
}

impl super::Lx {
    /// 构造仅承载 Web 模式的 `Lx` 实例（右侧 `Web` Tab 使用）：
    /// 锁定 `LxEntry::AiWeb`，隐藏一级入口行与 `/exit`，支持首页 `←`/`→` 直切站点。
    pub fn web_only() -> Self {
        let mut lx = Self::new();
        lx.entry = super::LxEntry::AiWeb;
        lx.web_only = true;
        lx.sync_ai_web_status();
        lx
    }

    /// 同步 AI Web 底部状态行（站点/模型名、思考等级与流状态，隐藏 API 供应商与上下文占用）。
    pub fn sync_ai_web_status(&mut self) {
        match self.ai_web_site {
            AiWebSite::Deepseek => {
                self.chat.status.model_name = Some(text::AI_WEB_SITE_DEEPSEEK.to_string());
                self.chat.status.variant = match self.ai_web_config.deepseek_thinking {
                    DeepseekThinkingMode::DeepThink => Some(text::DEEPSEEK_THINKING_ON.to_string()),
                    DeepseekThinkingMode::Off => None,
                };
            }
            AiWebSite::Gemini => {
                self.chat.status.model_name = Some(text::ai_web_model_label(
                    AiWebSite::Gemini,
                    self.ai_web_config.gemini_model.id(),
                ));
                self.chat.status.variant =
                    Some(self.ai_web_config.gemini_thinking.id().to_string());
            }
            AiWebSite::Grok => {
                self.chat.status.model_name = Some(text::ai_web_model_label(
                    AiWebSite::Grok,
                    self.ai_web_config.grok_model.id(),
                ));
                self.chat.status.variant = None;
            }
        }
        self.chat.status.provider_name = None;
        self.chat.status.context_limit = None;
        self.chat.status.input_tokens = None;
        self.chat.status.streaming = self.chat.request.is_busy();
    }

    /// 切离右侧 `Web` Tab 时收起指向可见位置的瞬时浮层与输入框选区；
    /// 保留输入草稿、对话记录、选中站点、模型配置与在途流/报告状态。
    pub fn clear_transient_popups(&mut self) {
        self.panel = None;
        self.refer = None;
        self.refer_suppressed = false;
        self.slash = None;
        self.mention.suppress();
        self.paste_cancel();
        self.text_paste_cancel();
        self.clear_preview_selection();
        self.clear_text_selection();
    }

    /// 当前是否允许在 Web 首页用 `Shift+Tab` 切换提示词注入开关。
    ///
    /// 相比 `is_home()`：
    /// 1. 允许输入框非空（用户已打草稿仍可一键切换）；
    /// 2. 允许 `/rewind` 撤回第 1 轮后 `messages.is_empty()` 且保留 `session_id` 的首页态。
    pub fn is_web_home_toggleable(&self) -> bool {
        self.entry == super::LxEntry::AiWeb
            && self.chat.messages.is_empty()
            && self.chat.notices.is_empty()
            && !self.chat.loading_session
            && !self.chat.request.is_busy()
            && self.web_report.is_none()
            && self.task.is_none()
            && self.approvals.is_empty()
            && self.ask.is_none()
    }
}

impl super::LxEntry {
    /// CLI 参数稳定名（用于 `lx chat --entry` 与 Web `/report` handoff）。
    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Hybrid => "hybrid",
            Self::Automation => "automation",
            Self::AiWeb => "web",
        }
    }

    /// 从 CLI / handoff 字符串解析入口（大小写不敏感）。
    pub fn from_cli_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "native" => Some(Self::Native),
            "hybrid" => Some(Self::Hybrid),
            "automation" => Some(Self::Automation),
            "web" => Some(Self::AiWeb),
            _ => None,
        }
    }
}

impl crate::app::effects::Effect {
    /// 是否属于 AI Web 效应（流、重置、`/report` 生成与跨容器交接、图片下载，
    /// 或 AI Web 窗格/会话下的历史读写）。
    ///
    /// 持久化泵（`db::service::is_network_effect`）与事件层（`event::chat::web::is_ai_web_effect`）
    /// 共用此唯一来源，避免新增 AI Web 效应时两边白名单漂移导致效应被持久化层静默丢弃。
    pub fn is_ai_web(&self, state: &crate::app::state::AppState) -> bool {
        use crate::app::effects::Effect;
        match self {
            Effect::StartAiWebStream { .. }
            | Effect::ResetAiWebSession { .. }
            | Effect::SaveAiWebPromptEnabled { .. }
            | Effect::GenerateWebReport { .. }
            | Effect::LaunchWebReportTab { .. }
            | Effect::DownloadAiWebOriginalImage { .. } => true,
            Effect::ListChatSessions { pane } => state
                .pane_anywhere(*pane)
                .is_some_and(|p| p.lx.entry == super::LxEntry::AiWeb),
            Effect::LoadChatSession { session_id, .. }
            | Effect::RenameChatSession { session_id, .. }
            | Effect::DeleteChatSession { session_id, .. } => is_ai_web_session(session_id),
            _ => false,
        }
    }
}

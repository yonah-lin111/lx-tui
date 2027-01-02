//! `/` 命令面板状态：model（两级选择）、resume（历史列表）与保留命令。
//!
//! 与 `@` 提及、粘贴参照、markdown 块面板互斥；只在行首命令位置触发。

use crate::config::ai::{AiSettings, ModelSelection};

mod cd;
pub mod composer;
mod history;
mod move_ws;
pub mod openclaw;
mod parse;
mod permission;

pub(crate) use cd::path_is_within;
pub use cd::{
    CdCandidate, CdDiscoveryOutcome, CdDiscoverySnapshot, CdGroup, CdPanel, CdWorktreeItem,
};
pub use composer::{DetailCommand, DetailContext};
#[cfg(test)]
use history::format_date;
pub use history::{ForkEntry, ForkPanel, HistoryEntry, HistoryPanel};
pub use move_ws::{
    MoveCandidate, MovePanel, MoveSection, MoveTab, PendingSessionMove, RawMoveSwitched,
    RawMoveWorkspace, build_switched_candidates, build_workspace_candidates,
};
pub use openclaw::{AUTOMATION_COMMANDS, openclaw_command_entries};
pub use parse::{
    active_argument_hint, active_argument_hint_for, parse_btw_command, parse_build_command,
    parse_cd_command, parse_plan_command, parse_rename_command, parse_report_command,
    parse_review_command, slash_trigger,
};
pub(crate) use parse::{alias_prefix_score, command_score};
pub use permission::{PermissionPicker, permission_candidates};

/// 面板候选窗口状态：键盘/悬停/滚轮共用的高亮、锚点与显式视口。
///
/// 与 `@` 提及面板同一套语义：键盘移动高亮并让窗口锚点跟随；悬停只改高亮
/// 不动锚点；滚轮只动显式视口（高亮可滚出视口）。`ui` 用 `anchor`/`viewport`
/// 传给 `CommandPanelView`，达到「与 @ 面板一致」的滚动观感。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelWindow {
    /// 高亮索引（0 基）。
    pub active: usize,
    /// 窗口底部锚点条目；跟随高亮时为高亮项。
    pub anchor: usize,
    /// 滚轮滚动后的显式视口起点；跟随高亮时为 None。
    pub viewport: Option<usize>,
}

impl PanelWindow {
    /// 以高亮项为锚点初始化。
    pub fn new(active: usize) -> Self {
        Self {
            active,
            anchor: active,
            viewport: None,
        }
    }

    /// 高亮项数变化后钳制三个索引，避免越界。
    pub fn clamp(&mut self, len: usize) {
        let last = len.saturating_sub(1);
        self.active = self.active.min(last);
        self.anchor = self.anchor.min(last);
        self.viewport = self.viewport.map(|start| start.min(last));
    }

    /// 设置高亮（鼠标悬停）：越界钳到末项，锚点与视口不动。
    pub fn set_active(&mut self, index: usize) {
        self.active = index;
    }

    /// 键盘移动高亮（循环）：锚点跟随高亮并清除显式视口。
    pub fn move_active(&mut self, delta: isize, len: usize) {
        if len == 0 {
            return;
        }
        self.active = (self.active as isize + delta).rem_euclid(len as isize) as usize;
        self.anchor = self.active;
        self.viewport = None;
    }

    /// 滚轮滚动窗口：显式视口从 `base` 起偏移并钳制（不循环），高亮与锚点不动。
    pub fn scroll(&mut self, delta: isize, base: usize, len: usize) {
        let max = len.saturating_sub(1) as isize;
        let next = (base.min(max as usize) as isize + delta).clamp(0, max) as usize;
        self.viewport = Some(next);
    }
}

impl Default for PanelWindow {
    fn default() -> Self {
        Self::new(0)
    }
}

/// `/` 面板的一条候选：保留命令或详情输入框的上下文命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashEntry {
    Command(SlashCommand),
    /// 详情输入框（Agents / BTW composer）的上下文命令。
    Detail(composer::DetailCommand),
}

/// 保留命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlashCommand {
    /// `/model`：先选模型，再选其 variants。
    Model,
    /// `/resume`：当前工作区历史列表。
    Resume,
    /// `/fork`：从当前会话的某条用户消息之前分叉新会话。
    Fork,
    /// `/new`：清当前窗格会话关联并回空白草稿。
    New,
    /// `/rewind`（别名 `/undo`）：撤销当前会话最新一轮。
    Rewind,
    /// `/compact`：把增量历史压缩成可撤销的检查点。
    Compact,
    /// `/recap`：生成最近对话的接续回顾。
    Recap,
    /// `/usage`（别名 `/cost`、`/stats`）：展示整棵会话树的用量与花费统计卡。
    Usage,
    /// `/subagents`（别名 `/agents`）：打开后台子 agent 面板。
    Subagents,
    /// `/rename`（别名 `/title`）：重命名当前会话。
    Rename,
    /// `/connect`：快捷连接预设供应商（API Key / OAuth）。
    Connect,
    /// `/mcp`（别名 `/mcps`）：管理当前窗格的 MCP servers。
    Mcp,
    /// `/hooks`（别名 `/hook`）：浏览与管理运行时 Hook。
    Hooks,
    /// `/btw [prompt]`：针对当前主 QA 的只读旁路问答。
    Btw,
    /// `/permission`（别名 `/permissions`、`/sandbox`）：切换本会话沙箱模式。
    Permission,
    /// `/plan [task]`：进入只读规划模式（可选附带首个规划任务）。
    Plan,
    /// `/build`：打开独立实施审批入口以切换回 Build 模式。
    Build,
    /// `/review [instructions]`（别名 `/code-review`）：后台独立只读代码评审。
    Review,
    /// `/cd [path]`（别名 `/dir`、`/cwd`）：切换当前会话工作目录。
    Cd,
    /// `/move`（别名 `/mv`）：将当前会话迁移到另一工作区。
    Move,
    /// `/agent`（别名 `/agents`）：打开 OpenClaw Agent 选择面板。
    Agent,
    /// `/reset`：原地重置当前 OpenClaw 会话。
    Reset,
    /// `/tasks`（别名 `/cron`）：打开 OpenClaw 三标签任务/定时/Agent 管控面板。
    Tasks,
    /// `/stop`：中止当前 OpenClaw 运行。
    Stop,
    /// `/report [note]`：AI Web 总结当前对话并投递到 Native / Hybrid。
    Report,
    /// `/exit`（别名 `/quit`）：退出独立 `lx` 窗口回到 shell。
    Exit,
}

impl SlashCommand {
    /// 全部命令（固定顺序）。
    pub const ALL: [SlashCommand; 21] = [
        SlashCommand::Model,
        SlashCommand::Resume,
        SlashCommand::Fork,
        SlashCommand::New,
        SlashCommand::Rewind,
        SlashCommand::Compact,
        SlashCommand::Recap,
        SlashCommand::Usage,
        SlashCommand::Subagents,
        SlashCommand::Rename,
        SlashCommand::Connect,
        SlashCommand::Mcp,
        SlashCommand::Hooks,
        SlashCommand::Btw,
        SlashCommand::Permission,
        SlashCommand::Plan,
        SlashCommand::Build,
        SlashCommand::Review,
        SlashCommand::Cd,
        SlashCommand::Move,
        SlashCommand::Exit,
    ];

    /// AI Web 开放命令（固定顺序）。
    pub const AI_WEB_ALL: [SlashCommand; 7] = [
        SlashCommand::Model,
        SlashCommand::Resume,
        SlashCommand::New,
        SlashCommand::Rewind,
        SlashCommand::Rename,
        SlashCommand::Report,
        SlashCommand::Exit,
    ];

    /// 右侧纯 Web 面板可用命令（隐藏 `/exit`，避免误导或退出整应用）。
    pub const RIGHT_WEB_ALL: [SlashCommand; 6] = [
        SlashCommand::Model,
        SlashCommand::Resume,
        SlashCommand::New,
        SlashCommand::Rewind,
        SlashCommand::Rename,
        SlashCommand::Report,
    ];

    /// 命令名（不含 `/`）。
    pub fn name(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Resume => "resume",
            Self::Fork => "fork",
            Self::New => "new",
            Self::Rewind => "rewind",
            Self::Compact => "compact",
            Self::Recap => "recap",
            Self::Usage => "usage",
            Self::Subagents => "subagents",
            Self::Rename => "rename",
            Self::Connect => "connect",
            Self::Mcp => "mcp",
            Self::Hooks => "hooks",
            Self::Btw => "btw",
            Self::Permission => "permission",
            Self::Plan => "plan",
            Self::Build => "build",
            Self::Review => "review",
            Self::Cd => "cd",
            Self::Move => "move",
            Self::Agent => "agent",
            Self::Reset => "reset",
            Self::Tasks => "tasks",
            Self::Stop => "stop",
            Self::Report => "report",
            Self::Exit => "exit",
        }
    }

    /// 额外别名（不含 `/`）；用于命令面板的模糊匹配（`/session` 命中 `/resume`）。
    pub fn aliases(self) -> &'static [&'static str] {
        match self {
            Self::Model => &[],
            Self::Resume => &["session"],
            Self::Fork => &[],
            Self::New => &["clear"],
            Self::Rewind => &["undo"],
            Self::Compact => &["summarize"],
            Self::Recap => &[],
            Self::Usage => &["cost", "stats"],
            Self::Subagents => &["agents"],
            Self::Rename => &["title"],
            Self::Connect => &[],
            Self::Mcp => &["mcps"],
            Self::Hooks => &["hook"],
            Self::Btw => &[],
            Self::Permission => &["permissions", "sandbox"],
            Self::Plan => &[],
            Self::Build => &[],
            Self::Review => &["code-review"],
            Self::Cd => &["dir", "cwd"],
            Self::Move => &["mv"],
            Self::Agent => &["agents"],
            Self::Reset => &[],
            Self::Tasks => &["cron"],
            Self::Stop => &[],
            Self::Report => &[],
            Self::Exit => &["quit"],
        }
    }

    /// 命令文本（含 `/`）。
    pub fn text(self) -> &'static str {
        match self {
            Self::Model => "/model",
            Self::Resume => "/resume",
            Self::Fork => "/fork",
            Self::New => "/new",
            Self::Rewind => "/rewind",
            Self::Compact => "/compact",
            Self::Recap => "/recap",
            Self::Usage => "/usage",
            Self::Subagents => "/subagents",
            Self::Rename => "/rename",
            Self::Connect => "/connect",
            Self::Mcp => "/mcp",
            Self::Hooks => "/hooks",
            Self::Btw => "/btw",
            Self::Permission => "/permission",
            Self::Plan => "/plan",
            Self::Build => "/build",
            Self::Review => "/review",
            Self::Cd => "/cd",
            Self::Move => "/move",
            Self::Agent => "/agent",
            Self::Reset => "/reset",
            Self::Tasks => "/tasks",
            Self::Stop => "/stop",
            Self::Report => "/report",
            Self::Exit => "/exit",
        }
    }

    /// 一句话描述。
    pub fn description(self) -> &'static str {
        match self {
            Self::Model => "Choose the model and reasoning level for the next turn",
            Self::Resume => crate::ui::text::LX_RESUME_COMMAND_DESC,
            Self::Fork => crate::ui::text::LX_FORK_COMMAND_DESC,
            Self::New => "Start a fresh blank session",
            Self::Rewind => "Undo the latest turn (files and conversation)",
            Self::Compact => crate::ui::text::LX_COMPACT_COMMAND_DESC,
            Self::Recap => crate::ui::text::LX_RECAP_COMMAND_DESC,
            Self::Usage => crate::ui::text::LX_USAGE_COMMAND_DESC,
            Self::Subagents => "Open background subagents panel",
            Self::Rename => crate::ui::text::LX_RENAME_COMMAND_DESC,
            Self::Connect => crate::ui::text::LX_CONNECT_COMMAND_DESC,
            Self::Mcp => crate::ui::text::LX_MCP_COMMAND_DESC,
            Self::Hooks => crate::ui::text::LX_HOOK_COMMAND_DESC,
            Self::Btw => crate::ui::text::LX_BTW_COMMAND_DESC,
            Self::Permission => crate::ui::text::LX_PERMISSION_COMMAND_DESC,
            Self::Plan => crate::ui::text::work_mode::LX_PLAN_COMMAND_DESC,
            Self::Build => crate::ui::text::work_mode::LX_BUILD_COMMAND_DESC,
            Self::Review => crate::ui::text::chat::LX_REVIEW_COMMAND_DESC,
            Self::Cd => crate::ui::text::LX_CD_COMMAND_DESC,
            Self::Move => crate::ui::text::move_ws::LX_MOVE_COMMAND_DESC,
            Self::Agent => crate::ui::text::LX_AGENT_COMMAND_DESC,
            Self::Reset => crate::ui::text::LX_RESET_COMMAND_DESC,
            Self::Tasks => crate::ui::text::LX_TASKS_COMMAND_DESC,
            Self::Stop => crate::ui::text::LX_STOP_COMMAND_DESC,
            Self::Report => crate::ui::text::detail::LX_WEB_REPORT_COMMAND_DESC,
            Self::Exit => crate::ui::text::LX_EXIT_COMMAND_DESC,
        }
    }

    /// 面板右对齐来源标签（内置命令）。
    pub fn tag(self) -> &'static str {
        crate::ui::text::SLASH_TAG_BUILTIN
    }

    /// 命令采纳后回显到输入框的带空格前缀（仅带参命令返回 `Some`）。
    pub fn echo_prefix(self) -> Option<&'static str> {
        match self {
            Self::Rename => Some("/rename "),
            Self::Btw => Some("/btw "),
            Self::Plan => Some("/plan "),
            Self::Build => Some("/build "),
            Self::Review => Some("/review "),
            Self::Cd => Some("/cd "),
            Self::Report => Some("/report "),
            _ => None,
        }
    }

    /// 输入框处于等待参数态时的灰色参数说明（如 `[name]`）。
    pub fn argument_hint(self) -> Option<&'static str> {
        match self {
            Self::Rename => Some(crate::ui::text::LX_RENAME_ARG_HINT),
            Self::Btw => Some(crate::ui::text::LX_BTW_ARG_HINT),
            Self::Plan => Some(crate::ui::text::work_mode::LX_PLAN_ARG_HINT),
            Self::Build => Some(crate::ui::text::work_mode::LX_BUILD_ARG_HINT),
            Self::Review => Some(crate::ui::text::chat::LX_REVIEW_ARG_HINT),
            Self::Cd => Some(crate::ui::text::LX_CD_ARG_HINT),
            Self::Report => Some(crate::ui::text::detail::LX_REPORT_ARG_HINT),
            _ => None,
        }
    }
}

/// `/model` 第一级候选：选择键 + 展示名（供应商名 / 模型名）。
///
/// 选择与发送用 `selection` 的稳定 id；面板展示用 `provider_name` / `model_name`
/// （配置里的可读名），避免把 id 直接暴露给用户。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelCandidate {
    pub selection: ModelSelection,
    pub provider_name: String,
    pub model_name: String,
}

/// `/model` 面板的两级视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelPickerStage {
    /// 第一级：模型列表（模型名 + 供应商名展示行）。
    Models,
    /// 第二级：所选模型的 variants；`variants` 为空时直接跳过（不进入本层）。
    Variants {
        model: ModelSelection,
        /// 该模型的 variants 键（渲染候选）。
        variants: Vec<String>,
    },
}

/// `/model` 面板 `Recent` 分组展示条数上限（`ai.json` 底层仍保留 10 条用于供应商移除/禁用时补位）。
pub const MODEL_PICKER_RECENT_LIMIT: usize = 5;

/// `/model` 面板。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPicker {
    pub stage: ModelPickerStage,
    /// 第一级候选：启用的 provider × 其模型（含展示名）。
    pub candidates: Vec<ModelCandidate>,
    /// 用户收藏且仍存在于 `candidates` 中的索引（按收藏顺序去重）。
    /// 非本地面板（`AiWeb` / `OpenClaw` / `for_provider`）保持为空，不渲染 `Favorites` 分组。
    pub favorites: Vec<usize>,
    /// 最近使用且仍存在于 `candidates` 中的索引（按最近使用倒序去重，且剔除已在 `favorites` 中的项，最多 `MODEL_PICKER_RECENT_LIMIT` 条）。
    /// 非本地面板（`AiWeb` / `OpenClaw` / `for_provider`）保持为空，不渲染 `Recent` 分组。
    pub recent: Vec<usize>,
    /// 当前生效的模型在 `candidates` 中的索引（行首 `❯` 与底色标记）；
    /// 未绑定或不在候选列表时为 None。
    pub current: Option<usize>,
    /// 当前生效的 variant 在第二级候选中的索引（进入 `Variants` 时按阶段计算）。
    pub current_variant: Option<usize>,
    /// 窗口状态（高亮/锚点/显式视口）。
    pub window: PanelWindow,
    /// 过滤词（输入框全文快照）；空表示不过滤。
    pub filter: String,
    /// 过滤后的候选索引视图：
    /// - `Models` 无过滤词时：先 `recent`（最多 5 条），后其余未在 `recent` 中的候选（去重保原序）；
    /// - `Models` 有过滤词时：全量 `candidates` 按模糊分降序排列；
    /// - `Variants` 阶段：恒为 `0..variants.len()`。
    ///
    /// 只按当前 `stage` 解释：`Models` 指向 `candidates`，`Variants` 指向其本级的
    /// `variants`。原始列表全量保留，因此退格删字符能恢复。
    pub filtered: Vec<usize>,
}

impl ModelPicker {
    /// 从 `settings.favorite_models` 解析当前可用且去重的收藏模型索引。
    pub fn resolve_favorite_indices(
        candidates: &[ModelCandidate],
        settings: &AiSettings,
    ) -> Vec<usize> {
        let mut out = Vec::new();
        for item in &settings.favorite_models {
            if let Some(idx) = candidates.iter().position(|candidate| {
                candidate.selection.provider == item.provider
                    && candidate.selection.model == item.model
            }) && !out.contains(&idx)
            {
                out.push(idx);
            }
        }
        out
    }

    /// 从 `settings.recent_models` 解析当前可用且去重的最近模型索引（排除已收藏项，最多 5 条）。
    pub fn resolve_recent_indices(
        candidates: &[ModelCandidate],
        settings: &AiSettings,
    ) -> Vec<usize> {
        let favorites = Self::resolve_favorite_indices(candidates, settings);
        let mut out = Vec::with_capacity(MODEL_PICKER_RECENT_LIMIT);
        for item in &settings.recent_models {
            if out.len() >= MODEL_PICKER_RECENT_LIMIT {
                break;
            }
            if let Some(idx) = candidates.iter().position(|candidate| {
                candidate.selection.provider == item.provider
                    && candidate.selection.model == item.model
            }) && !favorites.contains(&idx)
                && !out.contains(&idx)
            {
                out.push(idx);
            }
        }
        out
    }

    /// 构造本地全量 `/model` 面板：含 `Favorites` / `Recent` 分组与去重后的 `All models` 顺序，
    /// 并把高亮初始定位到当前生效模型在 `filtered` 中的位置。
    pub fn for_local(settings: &AiSettings, current: Option<&ModelSelection>) -> Option<Self> {
        let candidates = Self::candidates(settings);
        if candidates.is_empty() {
            return None;
        }
        let favorites = Self::resolve_favorite_indices(&candidates, settings);
        let recent = Self::resolve_recent_indices(&candidates, settings);
        let current_index = current.and_then(|selection| {
            candidates.iter().position(|candidate| {
                candidate.selection.provider == selection.provider
                    && candidate.selection.model == selection.model
            })
        });
        let mut picker = Self {
            stage: ModelPickerStage::Models,
            candidates,
            favorites,
            recent,
            current: current_index,
            current_variant: None,
            window: PanelWindow::default(),
            filter: String::new(),
            filtered: Vec::new(),
        };
        picker.filtered = picker.unfiltered_order();
        let active = current_index
            .and_then(|real| picker.filtered.iter().position(|idx| *idx == real))
            .unwrap_or(0);
        picker.window = PanelWindow::new(active);
        Some(picker)
    }

    /// 构造只展示 `provider_id` 候选的第一级面板（连接成功后自动跳转）。
    ///
    /// 该供应商没有可用模型时回退到全部候选，避免连接成功后看到一个空面板。
    pub fn for_provider(
        settings: &AiSettings,
        current: Option<&ModelSelection>,
        provider_id: &str,
    ) -> ModelPicker {
        let mut candidates = Self::candidates(settings)
            .into_iter()
            .filter(|candidate| candidate.selection.provider == provider_id)
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            candidates = Self::candidates(settings);
        }
        let current_index = current.and_then(|selection| {
            candidates.iter().position(|candidate| {
                candidate.selection.provider == selection.provider
                    && candidate.selection.model == selection.model
            })
        });
        let active = current_index.unwrap_or(0);
        let len = candidates.len();
        ModelPicker {
            stage: ModelPickerStage::Models,
            candidates,
            favorites: Vec::new(),
            recent: Vec::new(),
            current: current_index,
            current_variant: None,
            window: PanelWindow::new(active),
            filter: String::new(),
            filtered: (0..len).collect(),
        }
    }

    /// 从配置构造第一级候选（只含已启用且有模型与 Key 的 provider）。
    pub fn candidates(settings: &AiSettings) -> Vec<ModelCandidate> {
        let mut out = Vec::new();
        for provider_id in &settings.enabled_providers {
            let Some(provider) = settings.providers.get(provider_id) else {
                continue;
            };
            let has_key = provider
                .options
                .api_key
                .as_deref()
                .is_some_and(|key| !key.is_empty());
            if !has_key {
                continue;
            }
            for (model_key, model) in &provider.models {
                out.push(ModelCandidate {
                    selection: ModelSelection {
                        provider: provider_id.clone(),
                        model: model_key.clone(),
                        variant: model.variant.clone(),
                    },
                    provider_name: provider.name.clone(),
                    model_name: model.name.clone(),
                });
            }
        }
        out
    }
}

impl ModelPicker {
    /// 当前候选索引是否已收藏。
    pub fn is_favorite(&self, candidate_index: usize) -> bool {
        self.favorites.contains(&candidate_index)
    }

    /// 当前是否处于「展示分组头（`Favorites` / `Recent` / `All models`）」的无过滤态。
    pub fn has_recent_sections(&self) -> bool {
        matches!(self.stage, ModelPickerStage::Models)
            && self.filter.trim().is_empty()
            && (!self.favorites.is_empty() || !self.recent.is_empty())
    }

    /// 无过滤词时的完整候选视图顺序：`Favorites` -> `Recent` -> `All models`（严格去重）。
    pub fn unfiltered_order(&self) -> Vec<usize> {
        match &self.stage {
            ModelPickerStage::Variants { variants, .. } => (0..variants.len()).collect(),
            ModelPickerStage::Models => {
                if self.favorites.is_empty() && self.recent.is_empty() {
                    return (0..self.candidates.len()).collect();
                }
                let mut out = Vec::with_capacity(self.candidates.len());
                out.extend(self.favorites.iter().copied());
                for &idx in &self.recent {
                    if !self.favorites.contains(&idx) {
                        out.push(idx);
                    }
                }
                for idx in 0..self.candidates.len() {
                    if !self.favorites.contains(&idx) && !self.recent.contains(&idx) {
                        out.push(idx);
                    }
                }
                out
            }
        }
    }

    /// 按 `query` 重算 `filtered`：只在**第一级**（模型列表）生效，匹配
    /// **模型名或 provider 名**。
    ///
    /// 第二级（思考等级 variants）**不支持过滤**：候选通常只有 `low`/`high`/`max`
    /// 两三档，搜索没有意义；且第一级带来的过滤词（如 `gpt`）对等级名必然无命中，
    /// 只会制造 `no matches`。因此 `Variants` 阶段恒为全量视图，`filter` 也保持空。
    pub fn refilter(&mut self, query: &str) {
        if matches!(self.stage, ModelPickerStage::Variants { .. }) {
            self.filter.clear();
            self.filtered = (0..self.stage_len()).collect();
            self.clamp_window();
            return;
        }
        if self.filter != query {
            self.filter = query.to_string();
            self.window = PanelWindow::default();
        }
        if query.trim().is_empty() {
            self.filtered = self.unfiltered_order();
            self.clamp_window();
            return;
        }
        let query = query.trim().to_lowercase();
        let mut scored: Vec<(u32, usize)> = self
            .candidates
            .iter()
            .enumerate()
            .filter_map(|(index, candidate)| {
                best_score(&[&candidate.model_name, &candidate.provider_name], &query)
                    .map(|score| (score, index))
            })
            .collect();
        scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        self.filtered = scored.into_iter().map(|(_, index)| index).collect();
        self.clamp_window();
    }

    /// 当前阶段原始候选数（`Models` 为 candidates，`Variants` 为其 variants）。
    pub fn stage_len(&self) -> usize {
        match &self.stage {
            ModelPickerStage::Models => self.candidates.len(),
            ModelPickerStage::Variants { variants, .. } => variants.len(),
        }
    }

    /// 高亮项在当前阶段的原始索引（供采纳读取数据）。
    pub fn active_stage_index(&self) -> Option<usize> {
        self.filtered.get(self.window.active).copied()
    }

    /// 高亮项（第一级）候选。
    pub fn active_candidate(&self) -> Option<&ModelCandidate> {
        self.active_stage_index()
            .and_then(|index| self.candidates.get(index))
    }

    /// 配置热更新后原地同步 `/model` 第一级候选与当前标记（保留过滤词；AI Web 与第二级不改动）。
    ///
    /// 同步前先记录当前高亮模型的 `(provider, model)` 标识，重排 `candidates`/`recent` 并
    /// 重算 `filtered` 后按标识找回新下标，避免后台刷新导致用户高亮静默漂移到其他模型。
    pub fn sync_models(
        &mut self,
        settings: &crate::config::ai::AiSettings,
        current_selection: Option<&ModelSelection>,
    ) -> bool {
        if !matches!(self.stage, ModelPickerStage::Models) {
            return false;
        }
        let next_candidates = Self::candidates(settings);
        let next_favorites = Self::resolve_favorite_indices(&next_candidates, settings);
        let next_recent = Self::resolve_recent_indices(&next_candidates, settings);
        let next_current = current_selection.and_then(|selection| {
            next_candidates.iter().position(|candidate| {
                candidate.selection.provider == selection.provider
                    && candidate.selection.model == selection.model
            })
        });
        if self.candidates == next_candidates
            && self.favorites == next_favorites
            && self.recent == next_recent
            && self.current == next_current
        {
            return false;
        }
        let prev_active = self
            .active_candidate()
            .map(|c| (c.selection.provider.clone(), c.selection.model.clone()));
        let had_viewport = self.window.viewport;
        self.candidates = next_candidates;
        self.favorites = next_favorites;
        self.recent = next_recent;
        self.current = next_current;
        let query = self.filter.clone();
        self.refilter(&query);
        if let Some((provider, model)) = prev_active
            && let Some(new_active) = self.filtered.iter().position(|&cand_idx| {
                self.candidates
                    .get(cand_idx)
                    .is_some_and(|c| c.selection.provider == provider && c.selection.model == model)
            })
        {
            if let Some(vp) = had_viewport {
                self.window.active = new_active;
                self.window.anchor = new_active;
                self.window.viewport = Some(vp.min(self.filtered.len().saturating_sub(1)));
            } else {
                self.window = PanelWindow::new(new_active);
            }
        }
        true
    }

    /// 可见项数变化后把窗口三索引钳进新范围。
    pub fn clamp_window(&mut self) {
        self.window.clamp(self.filtered.len());
    }

    /// 过滤为空（有过滤词但无命中）。
    pub fn is_filter_empty(&self) -> bool {
        !self.filter.trim().is_empty() && self.filtered.is_empty()
    }
}

/// 多个候选字段取最高分（任一命中即保留）。
pub(crate) fn best_score(targets: &[&str], query: &str) -> Option<u32> {
    targets
        .iter()
        .filter_map(|target| command_score(&target.to_lowercase(), query))
        .max()
}

/// `/` 命令面板（互斥浮层；同一时刻至多一个视图）。
#[derive(Debug, Clone, PartialEq)]
pub enum SlashPanel {
    /// 命令候选列表（输入 `/` 后过滤）。
    Commands {
        items: Vec<SlashEntry>,
        window: PanelWindow,
        query: String,
    },
    /// `/model` 两级选择。
    Model(Box<ModelPicker>),
    /// `/resume` 历史列表。
    History(Box<HistoryPanel>),
    /// `/fork` 节点选择（首项 Full session + 用户聊天消息）。
    Fork(Box<ForkPanel>),
    /// `/rewind` 四项动作面板。
    Rewind(Box<crate::app::state::lx::rewind::RewindPanel>),
    /// 双击 Esc 的停止动作面板。
    Stop(Box<crate::app::state::lx::stop::StopPanel>),
    /// 详情 composer `/report` 的重发/重新生成面板。
    Report(Box<crate::app::state::lx::report::ReportPanel>),
    /// AI Web `/report` 的目标 Agent 选择面板（Native / Hybrid / Cancel）。
    WebReport(Box<crate::app::state::lx::report::WebReportPanel>),
    /// `/mcp` 窗格级 MCP 管理面板。
    Mcp(Box<crate::app::state::lx::mcp::McpPanel>),
    /// `/hooks` 两级运行态 Hook 浏览与管理面板。
    Hooks(Box<super::hooks::HooksPanel>),
    /// `/permission` 沙箱模式选择。
    Permission(Box<PermissionPicker>),
    /// `/build` 与 `request_build` 共享的独立实施审批面板。
    BuildReview(Box<super::work_mode::BuildReviewPanel>),
    /// `/review` 交互目标选择面板（4 项预设 + 基线分支/提交二级选择）。
    Review(Box<super::slash_review::ReviewPanel>),
    /// `/cd` 二级目录选择面板（原项目置顶 + 会话历史切换倒序）。
    Cd(Box<CdPanel>),
    /// `/move` 双 Tab 会话工作区迁移面板。
    Move(Box<MovePanel>),
    /// `/agent` OpenClaw Agent 选择面板。
    OpenClawAgent(Box<super::openclaw::OpenClawAgentPanel>),
    /// Automation `/resume` 第一级 OpenClaw 主机选择面板。
    OpenClawResumeHost(Box<super::openclaw::OpenClawResumeHostPanel>),
    /// Automation 排队消息展开面板。
    OpenClawQueue(Box<super::openclaw::OpenClawQueuePanel>),
}

impl SlashPanel {
    /// 命令候选的过滤：模糊匹配命令名与别名（对齐 `@` 提及的子串/子序列排序）。
    ///
    /// `query` 为 `/` 之后输入（可含前导 `/`）。空查询返回全部（保持固定顺序）。
    /// 别名（如 `/session`→`resume`、`/clear`→`new`）按精确/前缀/子串命中同一命令
    /// （不做子序列匹配，避免 `/r` 之类误命中）。
    /// 命令候选（skill 归 `@` 面板管理，不在 `/` 面板出现）。
    pub fn command_entries(query: &str) -> Vec<SlashEntry> {
        Self::commands_matching(query)
            .into_iter()
            .map(SlashEntry::Command)
            .collect()
    }

    /// 按 lx 入口裁剪命令候选：AI Web 开放 `/model`、`/resume`、`/new`、`/rewind`、`/rename`、`/report`、`/exit`；
    /// 右侧纯 Web 面板裁剪掉 `/exit`；Automation 开放 OpenClaw TUI 交互命令集合。
    pub fn command_entries_for(entry: super::LxEntry, query: &str) -> Vec<SlashEntry> {
        Self::command_entries_for_mode(entry, false, query)
    }

    /// 按入口与纯 Web 模式裁剪命令候选。
    pub fn command_entries_for_mode(
        entry: super::LxEntry,
        web_only: bool,
        query: &str,
    ) -> Vec<SlashEntry> {
        if entry == super::LxEntry::AiWeb {
            let pool: &[SlashCommand] = if web_only {
                &SlashCommand::RIGHT_WEB_ALL
            } else {
                &SlashCommand::AI_WEB_ALL
            };
            Self::commands_matching_in(pool, query)
                .into_iter()
                .map(SlashEntry::Command)
                .collect()
        } else if entry == super::LxEntry::Automation {
            openclaw::openclaw_command_entries(query)
        } else {
            Self::command_entries(query)
        }
    }

    /// 高亮项（命令面板）。
    pub fn active_command_entry(&self) -> Option<&SlashEntry> {
        match self {
            Self::Commands { items, window, .. } => items.get(window.active),
            _ => None,
        }
    }

    pub fn commands_matching(query: &str) -> Vec<SlashCommand> {
        Self::commands_matching_in(&SlashCommand::ALL, query)
    }

    fn commands_matching_in(pool: &[SlashCommand], query: &str) -> Vec<SlashCommand> {
        let query = query.trim_start_matches('/').to_lowercase();
        let mut scored: Vec<(u32, usize, SlashCommand)> = pool
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(index, command)| {
                let name_score = command_score(command.name(), &query);
                let alias_score = command
                    .aliases()
                    .iter()
                    .filter_map(|alias| alias_prefix_score(alias, &query))
                    // 别名略降权，同名命中优先。
                    .map(|score| score.saturating_sub(1))
                    .max();
                name_score
                    .into_iter()
                    .chain(alias_score)
                    .max()
                    .map(|score| (score, index, command))
            })
            .collect();
        scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        scored.into_iter().map(|(_, _, command)| command).collect()
    }

    /// 当前视图的候选数量（过滤后可见项数；渲染与导航共用同一口径）。
    pub fn item_count(&self) -> usize {
        match self {
            Self::Commands { items, .. } => items.len(),
            Self::Model(picker) => picker.filtered.len(),
            Self::History(panel) => panel.filtered.len(),
            Self::Fork(panel) => panel.filtered.len(),
            // 动作集按目标类型不同（普通轮次四项 / compact 两项），以面板为准。
            Self::Rewind(panel) => panel.len(),
            Self::Stop(panel) => panel.len(),
            Self::Report(panel) => panel.len(),
            Self::WebReport(panel) => panel.len(),
            Self::Mcp(panel) => panel.filtered.len(),
            Self::Hooks(panel) => panel.item_count(),
            Self::Permission(picker) => picker.candidate_count(),
            Self::BuildReview(panel) => panel.options.len(),
            Self::Review(panel) => panel.len(),
            Self::Cd(panel) => panel.filtered.len(),
            Self::Move(panel) => panel.active_filtered().len(),
            Self::OpenClawAgent(panel) => panel.filtered.len(),
            Self::OpenClawResumeHost(panel) => panel.filtered.len(),
            Self::OpenClawQueue(panel) => panel.items.len(),
        }
    }

    /// 当前视图的窗口状态。
    pub fn window(&self) -> PanelWindow {
        match self {
            Self::Commands { window, .. } => *window,
            Self::Model(picker) => picker.window,
            Self::History(panel) => panel.window,
            Self::Fork(panel) => panel.window,
            Self::Rewind(panel) => panel.window,
            Self::Stop(panel) => panel.window,
            Self::Report(panel) => panel.window,
            Self::WebReport(panel) => panel.window,
            Self::Mcp(panel) => panel.window,
            Self::Hooks(panel) => panel.window,
            Self::Permission(picker) => picker.window,
            Self::BuildReview(panel) => panel.window,
            Self::Review(panel) => panel.window,
            Self::Cd(panel) => panel.window,
            Self::Move(panel) => panel.window,
            Self::OpenClawAgent(panel) => panel.window,
            Self::OpenClawResumeHost(panel) => panel.window,
            Self::OpenClawQueue(panel) => panel.window,
        }
    }

    /// 当前视图"已生效项"的索引（行首 `❯` 标记与底色）；命令候选面板没有该概念。
    ///
    /// 返回的是**视图位置**（过滤后），由真实索引换算而来：过滤把已生效项过滤掉时
    /// 自然返回 None（不画标记），不会把标记错贴到别的行上。
    pub fn current_index(&self) -> Option<usize> {
        match self {
            Self::Commands { .. } => None,
            Self::Model(picker) => {
                let real = match &picker.stage {
                    ModelPickerStage::Models => picker.current,
                    ModelPickerStage::Variants { .. } => picker.current_variant,
                }?;
                picker.filtered.iter().position(|index| *index == real)
            }
            Self::History(panel) => {
                let real = panel.current?;
                panel.filtered.iter().position(|index| *index == real)
            }
            Self::Fork(_) => None,
            Self::Rewind(_) => None,
            Self::Stop(_) => None,
            Self::Report(_) => None,
            Self::WebReport(_) => None,
            Self::Mcp(_) => None,
            Self::Hooks(_) => None,
            Self::Permission(picker) => picker.current_index(),
            Self::BuildReview(_) => None,
            Self::Review(_) => None,
            Self::Cd(panel) => panel.current_index(),
            Self::Move(panel) => panel.current_index(),
            Self::OpenClawAgent(panel) => panel.current_filtered_index(),
            Self::OpenClawResumeHost(panel) => panel.current_filtered_index(),
            Self::OpenClawQueue(_) => None,
        }
    }

    /// 写回窗口状态（索引变化后）。
    pub fn set_window(&mut self, window: PanelWindow) {
        match self {
            Self::Commands {
                window: current, ..
            } => *current = window,
            Self::Model(picker) => picker.window = window,
            Self::History(panel) => panel.window = window,
            Self::Fork(panel) => panel.window = window,
            Self::Rewind(panel) => panel.window = window,
            Self::Stop(panel) => panel.window = window,
            Self::Report(panel) => panel.window = window,
            Self::WebReport(panel) => panel.window = window,
            Self::Mcp(panel) => panel.window = window,
            Self::Hooks(panel) => panel.window = window,
            Self::Permission(picker) => picker.window = window,
            Self::BuildReview(panel) => panel.window = window,
            Self::Review(panel) => panel.window = window,
            Self::Cd(panel) => panel.window = window,
            Self::Move(panel) => panel.window = window,
            Self::OpenClawAgent(panel) => panel.sync_window(window),
            Self::OpenClawResumeHost(panel) => panel.window = window,
            Self::OpenClawQueue(panel) => panel.sync_window(window),
        }
    }

    /// 键盘移动高亮；返回是否变化。
    pub fn move_active(&mut self, delta: isize) -> bool {
        let len = self.item_count();
        if len == 0 {
            return false;
        }
        if let Self::Commands { window, .. } = self {
            let index = (window.active as isize + delta).rem_euclid(len as isize) as usize;
            window.active = index;
            window.anchor = index;
            window.viewport = None;
            return true;
        }
        // 停止 / 报告面板：跳过禁用项。
        match self {
            Self::Stop(panel) => return panel.move_active(delta),
            Self::Report(panel) => return panel.move_active(delta),
            Self::WebReport(panel) => return panel.move_active(delta),
            Self::Cd(panel) if panel.selection_cleared => {
                panel.selection_cleared = false;
                let target = if delta >= 0 { 0 } else { len.saturating_sub(1) };
                panel.window.active = target;
                panel.window.anchor = target;
                panel.window.viewport = None;
                return true;
            }
            _ => {}
        }
        let mut window = self.window();
        window.move_active(delta, len);
        self.set_window(window);
        true
    }

    /// 鼠标悬停设置高亮；越界、未变化或面板无候选时返回 false。
    pub fn set_active(&mut self, index: usize) -> bool {
        let len = self.item_count();
        if index >= len {
            return false;
        }
        match self {
            Self::Stop(panel) => return panel.set_active(index),
            Self::Report(panel) => return panel.set_active(index),
            Self::WebReport(panel) => return panel.set_active(index),
            Self::Cd(panel) if panel.selection_cleared => {
                panel.selection_cleared = false;
                panel.window.set_active(index);
                return true;
            }
            _ => {}
        }
        let mut window = self.window();
        if window.active == index {
            return false;
        }
        window.set_active(index);
        self.set_window(window);
        true
    }

    /// 滚轮滚动窗口；`base` 为当前窗口起点，高亮不动。返回是否移动。
    pub fn scroll_viewport(&mut self, delta: isize, base: usize) -> bool {
        let len = self.item_count();
        if len == 0 {
            return false;
        }
        let mut window = self.window();
        window.scroll(delta, base.min(len - 1), len);
        let moved = window.viewport != self.window().viewport;
        self.set_window(window);
        moved
    }
}

#[cfg(test)]
mod tests;

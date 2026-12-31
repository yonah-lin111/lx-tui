//! Agent loop 的轮次上下文（[`ModelContext`]）与压缩摘要包裹。

use std::path::{Path, PathBuf};

use crate::chat::events::{ChatRequest, ModelItem};

use super::ReadyToolCall;

/// 最近一次供应商实测上下文锚点：记录该步实报 `input + output` 及已覆盖的 `items` 长度。
///
/// 实报已包含该步的 `AssistantText` 与工具参数，后续只需估算 `items[covered_item_count..]`
/// （工具结果、上下文注入、新 steer），绝不重复加两次。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeasuredContextAnchor {
    pub total_tokens: u64,
    pub covered_item_count: usize,
}

/// 本轮上下文：冻结的请求骨架 + 逐步累积的结构化历史项 + 冻结的工作区 cwd。
///
/// 多次采样共用同一上下文（当前轮的 call/result 不回到 DB 重新装配），
/// 只把本次响应产生的内容/调用与工具结果追加进来。
#[derive(Debug, Clone)]
pub struct ModelContext {
    /// 初始请求骨架（turns / model / variant_params 冻结）。
    pub(super) request: ChatRequest,
    /// 结构化历史（初始为装配结果，逐步追加）。
    pub(super) items: Vec<ModelItem>,
    /// 发送时冻结的工作区根；文件工具的相对路径基准。
    pub(super) cwd: PathBuf,
    /// 模型上下文上限（token）；None 时用 [`super::FALLBACK_CONTEXT_LIMIT_TOKENS`]。
    pub(super) context_limit: Option<u64>,
    /// 运行时自动压缩或持久化检查点恢复的摘要；非空时注入系统提示，替代被丢掉的旧 items。
    pub(super) compact_summary: Option<String>,
    /// 主会话正式跨轮压缩摘要的模型标签：非空时 `next_request()` 使用 `CompactContext::as_prompt` 包装。
    pub(super) compact_summary_model_label: Option<String>,
    /// Native 主会话一次性完整历史轮正式压缩候选计划（仅内存元数据，绝不进入模型提示词）。
    pub(super) completed_prefix_plan: Option<crate::chat::context::CompletedPrefixPlan>,
    /// 上次自动压缩失败时的预测 Token 基线：软阈值下未显著增长（+5% 窗口）且未到硬上限前退避，防止每步死循环重试。
    pub(super) last_failed_compact_tokens: Option<u64>,
    /// 本轮是否已对软阈值压缩失败记录过一次告警（避免刷屏）。
    pub(super) soft_compact_warned: bool,
    /// 通过 `push_user_context` 注入的合成 `UserText` 索引集合（如后台汇报/预算提醒/Hook 上下文），
    /// 自动压缩保留“最近真实人类用户输入”时必须跳过这些合成项。
    pub(super) synthetic_user_indices: std::collections::BTreeSet<usize>,
    /// 装配初始 `Assembly.has_compact_prompt` 在 `items` 中的索引（Hook 前插同步移位，压缩替换清零）。
    pub(super) initial_summary_index: Option<usize>,
    /// 当前会话所在的子 agent 深度（根会话为 0，子为 1，孙为 2）。
    pub(super) subagent_depth: usize,
    /// 允许派发子 agent 的最大深度（到达后不再声明控制工具）。
    pub(super) max_subagent_depth: usize,
    /// 当前轮的可选 Token 预算；None 表示不设预算。
    pub(super) token_budget: Option<crate::chat::agent::SubagentTokenBudget>,
    /// 内建 Explorer 的三档采样步数预算；仅 Explorer 启用，不影响主代理或 Executor。
    pub(super) explorer_budget: Option<crate::chat::agent::ExplorerStepBudget>,
    /// 当前会话工作模式（Build / Plan）。
    pub(super) work_mode: crate::chat::work_mode::WorkMode,
    /// 当前会话工作模式单调版本号。
    pub(super) work_mode_epoch: u64,
    /// Plan 模式下允许写入的绑定文档相对路径列表。
    pub(super) plan_bound_docs: Vec<String>,
    /// 当前生效的 Plan 模式工具与 MCP 开放策略（来自 `config/plan_mode.json`）。
    pub(super) plan_mode_config: std::sync::Arc<crate::config::plan_mode::PlanModeConfig>,
    /// 是否显式禁用所有工具（如 Explorer 触顶无工具总结阶段，禁止空工具表回退默认面）。
    pub(super) tools_explicitly_disabled: bool,
    /// 最近一次同模型完整实测上下文锚点（压缩或模型变更后清空）。
    pub(super) measured_anchor: Option<MeasuredContextAnchor>,
    /// 为下一请求预留的输出与包络预算（默认 0 兼容旧测试，生产入口按 `min(output_limit, 8192)` 注入）。
    pub(super) output_reserve_tokens: u64,
    /// 模型冻结的原始输出上限（未夹取到 8,192，缺失或为 0 时为 `None`；供设计 B 摘要预算规划使用）。
    pub(super) raw_output_limit: Option<u64>,
    /// 是否为已验证的 Native 主会话启用动态大窗口摘要输入预算（默认 false 保持子 agent / CLI / 旧测试兼容）。
    pub(super) native_main_summary_budget: bool,
    /// 是否为已验证的 Native 主会话启用分级动态压缩阈值（设计 C，默认 false 保持旧 200k/360k 兼容）。
    pub(super) native_main_dynamic_thresholds: bool,
    /// 是否为已验证的 Native 主会话启用高命中缓存延期（设计 C，可独立关闭回退）。
    pub(super) native_main_cache_defer: bool,
    /// 本轮内连续高缓存命中（`cache_read / input >= 90%`）的普通采样步数，饱和于 2。
    pub(super) cache_hit_streak: u8,
    /// 最近一次有效普通采样的缓存命中百分比（仅用于节流诊断日志）。
    pub(super) last_cache_hit_pct: Option<u8>,
    /// 本轮是否正处于高缓存延期状态（用于仅在状态迁移时打日志）。
    pub(super) cache_defer_active: bool,
    /// 连续净回收不足 10% 的自动压缩次数（满 3 次触发防抖熔断）。
    pub(super) consecutive_ineffective_compacts: u8,
    /// 触发防抖熔断后暂停软阈值自动压缩，仅保留硬超限兜底。
    pub(super) auto_compact_thrashing: bool,
    /// 按真实 `TransportKind` 推导的空闲缓存 TTL 覆写（毫秒）。
    pub(super) idle_cache_ttl_override_ms: Option<u64>,
    /// 上一轮历史 assistant 消息完成/创建时刻（毫秒），用于跨用户轮次空闲 TTL 判断。
    pub(super) previous_turn_finished_at_ms: Option<i64>,
    /// 本步已提交的有效文件读取元数据（`call_id -> ReadObservation`），步末由 `DoomLoopDetector` 消费。
    pub(super) step_read_observations:
        std::collections::HashMap<String, super::doom_loop::ReadObservation>,
    pub(super) step_failed_calls: std::collections::HashSet<String>,
}

impl ModelContext {
    /// 以装配好的请求与冻结 cwd 构造上下文。
    pub fn new(request: ChatRequest, cwd: impl Into<PathBuf>) -> Self {
        let items = request.items.clone();
        Self {
            request,
            items,
            cwd: cwd.into(),
            context_limit: None,
            compact_summary: None,
            compact_summary_model_label: None,
            completed_prefix_plan: None,
            last_failed_compact_tokens: None,
            soft_compact_warned: false,
            synthetic_user_indices: std::collections::BTreeSet::new(),
            initial_summary_index: None,
            // 默认按“第一层子 agent、不可再派发”处理：未显式配置深度的调用方
            // （旧测试与旧路径）不会意外获得递归控制工具。
            subagent_depth: 1,
            max_subagent_depth: 1,
            token_budget: None,
            explorer_budget: None,
            work_mode: crate::chat::work_mode::WorkMode::Build,
            work_mode_epoch: 0,
            plan_bound_docs: Vec::new(),
            plan_mode_config: std::sync::Arc::new(
                crate::config::plan_mode::PlanModeConfig::default(),
            ),
            tools_explicitly_disabled: false,
            measured_anchor: None,
            output_reserve_tokens: 0,
            raw_output_limit: None,
            native_main_summary_budget: false,
            native_main_dynamic_thresholds: false,
            native_main_cache_defer: false,
            cache_hit_streak: 0,
            last_cache_hit_pct: None,
            cache_defer_active: false,
            consecutive_ineffective_compacts: 0,
            auto_compact_thrashing: false,
            idle_cache_ttl_override_ms: None,
            previous_turn_finished_at_ms: None,
            step_read_observations: std::collections::HashMap::new(),
            step_failed_calls: std::collections::HashSet::new(),
        }
    }

    /// 登记本步已成功落库且完整交付给模型的有效文件读取元数据。
    pub(super) fn record_step_read_observation(
        &mut self,
        call_id: String,
        obs: super::doom_loop::ReadObservation,
    ) {
        self.step_read_observations.insert(call_id, obs);
    }

    /// 登记本步执行失败的调用 ID（供步末重复读取保护区分真实状态变更与失败尝试）。
    pub(super) fn record_step_failed_call(&mut self, call_id: String) {
        self.step_failed_calls.insert(call_id);
    }

    /// 取出并清空本步暂存的有效读取元数据（供步末重复读取保护消费）。
    pub(super) fn take_step_read_observations(
        &mut self,
    ) -> std::collections::HashMap<String, super::doom_loop::ReadObservation> {
        std::mem::take(&mut self.step_read_observations)
    }

    /// 取出并清空本步执行失败的调用 ID 集合。
    pub(super) fn take_step_failed_calls(&mut self) -> std::collections::HashSet<String> {
        std::mem::take(&mut self.step_failed_calls)
    }

    /// 注入下一请求输出预留（与 `chat::context::assemble` 同口径：`min(output_limit, 8192)`；未知时为 0），
    /// 并在夹取前保留原始正整数 `output_limit` 供自动摘要输入预算使用。
    pub fn with_output_reserve(mut self, output_limit: Option<u64>) -> Self {
        self.raw_output_limit = output_limit.filter(|&limit| limit > 0);
        self.output_reserve_tokens = output_limit.unwrap_or(0).min(8_192);
        self
    }

    /// 读取夹取前保留的原始模型输出上限（`None` 表示未知或配置为 0）。
    pub fn raw_output_limit(&self) -> Option<u64> {
        self.raw_output_limit
    }

    /// 启用或停用 Native 主会话的动态大窗口摘要预算（设计 B）。
    pub fn with_native_main_summary_budget(mut self, enabled: bool) -> Self {
        self.native_main_summary_budget = enabled;
        self
    }

    /// 启用或停用 Native 主会话的分级动态压缩阈值（设计 C）。
    pub fn with_native_main_dynamic_thresholds(mut self, enabled: bool) -> Self {
        self.native_main_dynamic_thresholds = enabled;
        self
    }

    /// 启用或停用 Native 主会话的高缓存命中延期保护（设计 C，可独立停用回退）。
    pub fn with_native_main_cache_defer(mut self, enabled: bool) -> Self {
        self.native_main_cache_defer = enabled;
        self
    }

    /// 清除本轮高缓存命中证据（前缀改写、异常/缺失 usage、部分流重试、steer 切段或安装摘要时调用）。
    pub(crate) fn clear_cache_hit_evidence(&mut self) {
        self.cache_hit_streak = 0;
        self.last_cache_hit_pct = None;
        self.cache_defer_active = false;
    }

    /// 读取本轮连续高缓存命中计数（0..=2，供测试与诊断核验）。
    #[cfg(test)]
    pub(crate) fn cache_hit_streak(&self) -> u8 {
        self.cache_hit_streak
    }

    /// 当前是否满足“连续两次普通采样命中率 >= 90% 且未空闲过期”的热缓存保护资格。
    pub(crate) fn has_hot_cache_protection(
        &self,
        idle_elapsed_ms: Option<u64>,
        idle_ttl_ms: u64,
    ) -> bool {
        self.native_main_cache_defer
            && !self.is_subagent()
            && self.cache_hit_streak >= 2
            && idle_elapsed_ms.is_none_or(|elapsed| elapsed < idle_ttl_ms)
    }

    /// 在 `push_response` 之后记录本步供应商实测用量锚点（`input + output`，不重复累加缓存读），
    /// 并独立更新本轮连续高缓存命中证据（缺失/无效 total 时仍须先清零旧命中信号）。
    pub fn record_measured_step(&mut self, usage: crate::db::chat::Usage) {
        // 先独立结算缓存命中证据：即使随后因无有效 total 提前返回，也不残留旧高命中资格。
        let qualified_high_hit = match (usage.input, usage.cache_read) {
            (Some(input), Some(read)) if input > 0 && read >= 0 && read <= input => {
                i128::from(read).saturating_mul(100) >= i128::from(input).saturating_mul(90)
            }
            _ => false,
        };
        if qualified_high_hit {
            let input = i128::from(usage.input.unwrap_or(1));
            let read = i128::from(usage.cache_read.unwrap_or(0));
            self.cache_hit_streak = self.cache_hit_streak.saturating_add(1).min(2);
            self.last_cache_hit_pct =
                Some(((read.saturating_mul(100)) / input).clamp(0, 100) as u8);
        } else {
            self.clear_cache_hit_evidence();
        }
        let Some(total) = usage.context_tokens() else {
            return;
        };
        if total == 0 {
            return;
        }
        self.measured_anchor = Some(MeasuredContextAnchor {
            total_tokens: total,
            covered_item_count: self.items.len(),
        });
    }

    /// 读取当前有效实测锚点（供测试与诊断核验）。
    pub fn measured_anchor(&self) -> Option<MeasuredContextAnchor> {
        self.measured_anchor
    }

    /// 为内建 Explorer 附加三档采样步数预算。
    pub fn with_explorer_budget(
        mut self,
        thoroughness: crate::chat::agent::ExplorerThoroughness,
    ) -> Self {
        self.explorer_budget = Some(crate::chat::agent::ExplorerStepBudget::new(thoroughness));
        self
    }

    /// 设置当前会话的工作模式、版本号与 Plan 绑定文档列表。
    pub fn with_work_mode(
        mut self,
        mode: crate::chat::work_mode::WorkMode,
        epoch: u64,
        bound_docs: Vec<String>,
    ) -> Self {
        self.work_mode = mode;
        self.work_mode_epoch = epoch;
        self.plan_bound_docs = bound_docs;
        self
    }

    /// 轮内热刷新工作模式、版本号与 Plan 绑定文档（例如 `change_directory` 切目录后清空旧根相对绑定）。
    pub fn sync_work_mode(
        &mut self,
        mode: crate::chat::work_mode::WorkMode,
        epoch: u64,
        bound_docs: Vec<String>,
    ) {
        self.work_mode = mode;
        self.work_mode_epoch = epoch;
        self.plan_bound_docs = bound_docs;
    }

    /// 注入本轮生效的 Plan 模式工具与 MCP 策略配置。
    pub fn with_plan_mode_config(
        mut self,
        config: std::sync::Arc<crate::config::plan_mode::PlanModeConfig>,
    ) -> Self {
        self.plan_mode_config = config;
        self
    }

    /// 当前生效的 Plan 模式策略配置。
    pub fn plan_mode_config(&self) -> &crate::config::plan_mode::PlanModeConfig {
        &self.plan_mode_config
    }

    /// 显式清空并禁用工具面（用于无工具收尾阶段，绝不回退角色默认面）。
    pub fn disable_all_tools(&mut self) {
        self.tools_explicitly_disabled = true;
        self.request.tools = std::sync::Arc::new(Vec::new());
    }

    /// 当前工作模式。
    pub fn work_mode(&self) -> crate::chat::work_mode::WorkMode {
        self.work_mode
    }

    /// 当前工作模式版本号。
    pub fn work_mode_epoch(&self) -> u64 {
        self.work_mode_epoch
    }

    /// Plan 绑定文档相对路径列表。
    pub fn plan_bound_docs(&self) -> &[String] {
        &self.plan_bound_docs
    }

    /// 设置当前会话深度与允许派发的最大深度。
    pub fn with_subagent_depth(mut self, depth: usize, max_depth: usize) -> Self {
        self.subagent_depth = depth;
        self.max_subagent_depth = max_depth;
        self
    }

    /// 当前会话所在的子 agent 深度。
    pub const fn subagent_depth(&self) -> usize {
        self.subagent_depth
    }

    #[cfg(test)]
    pub fn system_prompt_text(&self) -> Option<&str> {
        self.request.system_prompt.as_deref()
    }

    #[cfg(test)]
    pub fn tools_for_tests(&self) -> &[crate::chat::tools::ToolDecl] {
        &self.request.tools
    }

    /// 允许派发子 agent 的最大深度。
    pub const fn max_subagent_depth(&self) -> usize {
        self.max_subagent_depth
    }

    /// 设置当前轮的可选 Token 预算上限（`None` / 非正数表示不限）。
    pub fn with_token_budget(mut self, limit_tokens: Option<u64>) -> Self {
        self.token_budget = limit_tokens
            .and_then(|tokens| i64::try_from(tokens).ok())
            .and_then(crate::chat::agent::SubagentTokenBudget::new);
        self
    }

    /// 当前会话是否可以继续派发/管控子 agent。
    ///
    /// 只有 `BaseRole::Executor` 在未达 `max_subagent_depth` 时可递归；`Explorer`
    /// 在任何深度都保持只读（对齐“只读角色永远不派发”）。
    pub fn can_delegate(&self) -> bool {
        match self.request.purpose {
            crate::chat::events::RequestPurpose::Chat
            | crate::chat::events::RequestPurpose::HybridChat
            | crate::chat::events::RequestPurpose::ExecTurn => true,
            crate::chat::events::RequestPurpose::Subagent(role) => {
                role.base() == crate::chat::agent::BaseRole::Executor
                    && self.subagent_depth < self.max_subagent_depth
            }
            crate::chat::events::RequestPurpose::Btw
            | crate::chat::events::RequestPurpose::CompactSummary
            | crate::chat::events::RequestPurpose::Report
            | crate::chat::events::RequestPurpose::SubagentFinalSummary => false,
        }
    }

    /// 返回绑定的 Prompt Cache 会话 ID（若存在 `lx:<session_id>` cache key）。
    pub(crate) fn cache_session_id(&self) -> Option<&str> {
        self.request
            .cache
            .cache_key
            .as_deref()
            .and_then(|key| key.strip_prefix("lx:"))
            .filter(|id| !id.is_empty())
    }

    /// 绑定会话级 Prompt Cache 参数（cache key 与显式断点开关）。
    pub fn with_prompt_cache(mut self, session_id: &str) -> Self {
        self.request = self.request.with_prompt_cache(session_id);
        self
    }

    /// 按解析后的策略绑定会话级 Prompt Cache 参数。
    pub fn with_prompt_cache_policy(
        mut self,
        session_id: &str,
        explicit_breakpoints: bool,
        send_openai_cache_key: bool,
        force_openai_cache_key: bool,
    ) -> Self {
        self.request = self.request.with_prompt_cache_policy(
            session_id,
            explicit_breakpoints,
            send_openai_cache_key,
            force_openai_cache_key,
        );
        self
    }

    /// 设置模型上下文上限；未设置时使用回退值。
    pub fn with_context_limit(mut self, limit: Option<u64>) -> Self {
        self.context_limit = limit.filter(|value| *value > 0);
        self
    }

    /// 注入已持久化的自动压缩摘要检查点（子 agent 多轮恢复时使用）。
    pub fn with_compact_summary(mut self, summary: Option<String>) -> Self {
        self.compact_summary = summary.filter(|text| !text.trim().is_empty());
        self
    }

    /// 当前生效的压缩摘要（测试与诊断用）。
    pub fn compact_summary(&self) -> Option<&str> {
        self.compact_summary.as_deref()
    }

    /// 冻结的工作区根。
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// 更新当前轮次上下文的工作区 cwd（供 `change_directory` 切换后立即生效）。
    pub(super) fn set_cwd(&mut self, cwd: PathBuf) {
        self.cwd = cwd;
    }

    /// 当前结构化历史（诊断与测试用）。
    pub fn items(&self) -> &[ModelItem] {
        &self.items
    }

    /// 可变结构化历史（供 Micro-Compact 原地替换旧工具输出）。
    pub(crate) fn items_mut(&mut self) -> &mut Vec<ModelItem> {
        &mut self.items
    }

    /// 注入基于 `TransportKind` 推导的空闲缓存 TTL（毫秒）。
    pub fn with_idle_cache_ttl_ms(mut self, ttl_ms: u64) -> Self {
        self.idle_cache_ttl_override_ms = Some(ttl_ms);
        self
    }

    /// 注入上一轮历史 assistant 消息时间戳（毫秒），支持跨用户轮次的空闲 TTL 判断。
    pub fn with_previous_turn_finished_at_ms(mut self, ts_ms: Option<i64>) -> Self {
        self.previous_turn_finished_at_ms = ts_ms;
        self
    }

    /// 在 Micro-Compact 清理旧工具输出后，从有效实测锚点中保守扣减估算回收量
    /// （避免直接清零锚点导致高密度中文/代码场景退回 `chars/4` 过于乐观）。
    pub(crate) fn deduct_measured_anchor_tokens(&mut self, saved_tokens: u64) {
        if let Some(anchor) = &mut self.measured_anchor {
            anchor.total_tokens = anchor.total_tokens.saturating_sub(saved_tokens);
        }
    }

    /// 根据当前请求模型/传输层推导空闲缓存过期阈值（毫秒）。
    pub(crate) fn idle_cache_ttl_ms(&self) -> u64 {
        self.idle_cache_ttl_override_ms.unwrap_or_else(|| {
            super::micro_compact::idle_cache_ttl_ms_for_provider(
                &self.request.model.provider,
                false,
            )
        })
    }

    /// 注入装配阶段生成的合成 `UserText` 索引（旧摘要、切换更新、`<turn_context>`、skill 块）。
    pub fn with_synthetic_user_indices(
        mut self,
        indices: std::collections::BTreeSet<usize>,
    ) -> Self {
        self.synthetic_user_indices = indices;
        self
    }

    /// 注入 Native 主会话的一次性完整历史轮正式压缩候选计划。
    pub fn with_completed_prefix_plan(
        mut self,
        plan: Option<crate::chat::context::CompletedPrefixPlan>,
    ) -> Self {
        self.completed_prefix_plan = plan;
        self
    }

    /// 读取当前仍有效的完整历史轮正式压缩候选计划。
    pub fn completed_prefix_plan(&self) -> Option<&crate::chat::context::CompletedPrefixPlan> {
        self.completed_prefix_plan.as_ref()
    }

    /// 标记装配阶段是否已将正式压缩摘要作为 `items[0]` 注入（随前插移位、随前缀替换清除）。
    pub fn with_initial_compact_summary(mut self, has_compact_prompt: bool) -> Self {
        self.initial_summary_index = (has_compact_prompt && !self.items.is_empty()).then_some(0);
        self
    }

    /// 主动失效当前完整历史轮正式压缩候选计划（切段、前缀结构变更或拒绝提交时调用）。
    pub fn invalidate_completed_prefix_plan(&mut self) {
        self.completed_prefix_plan = None;
    }

    /// 应用已提交数据库的完整历史轮正式压缩结果：只移除 `items[..item_cut]` 与 `turns[..turn_cut]`，
    /// 平移后缀的 `synthetic_user_indices`，并用主会话 `CompactContext::as_prompt` 包装一次摘要。
    pub(crate) fn apply_completed_prefix_compact(
        &mut self,
        summary: String,
        model_label: String,
        item_cut: usize,
        turn_cut: usize,
    ) {
        let safe_item_cut = item_cut.min(self.items.len());
        let safe_turn_cut = turn_cut.min(self.request.turns.len());
        self.items.drain(..safe_item_cut);
        self.request.turns.drain(..safe_turn_cut);
        // 平移后缀的合成 user 索引，丢弃位于已压缩前缀内的旧索引。
        let mut shifted = std::collections::BTreeSet::new();
        for &idx in &self.synthetic_user_indices {
            if let Some(new_idx) = idx.checked_sub(safe_item_cut)
                && new_idx < self.items.len()
            {
                shifted.insert(new_idx);
            }
        }
        self.synthetic_user_indices = shifted;
        self.initial_summary_index = None;
        self.compact_summary = Some(summary);
        self.compact_summary_model_label = Some(model_label);
        self.completed_prefix_plan = None;
        self.last_failed_compact_tokens = None;
        self.soft_compact_warned = false;
        self.measured_anchor = None;
        self.clear_cache_hit_evidence();
    }

    /// 下一次采样请求：turns/model 不变，items 为本轮累计结果。
    pub(crate) fn next_request(&self) -> ChatRequest {
        // 压缩摘要作为历史首项注入，绝不改写系统前缀：压缩前后 tools + system 保持同一段缓存。
        let mut items = Vec::with_capacity(self.items.len() + 1);
        if let Some(summary) = &self.compact_summary {
            let prompt = if let Some(model_label) = &self.compact_summary_model_label {
                crate::chat::context::CompactContext {
                    end_sequence: 0,
                    summary: summary.clone(),
                    model_label: model_label.clone(),
                }
                .as_prompt()
            } else {
                compact_summary_prompt(summary)
            };
            items.push(ModelItem::UserText(prompt));
        }
        items.extend(self.items.iter().cloned());
        ChatRequest {
            turns: self.request.turns.clone(),
            items,
            model: self.request.model.clone(),
            variant_params: self.request.variant_params.clone(),
            // 用途随轮次冻结：子 agent 的请求必须保持 `Subagent(role)`；
            // 若显式禁用全部工具（如 Explorer 步数触顶后的总结步），切换为 `SubagentFinalSummary`
            // 防止 `ChatRequest::declared_tools()` 在 `tools.is_empty()` 时回退重新发送工具 schema。
            purpose: if self.tools_explicitly_disabled
                && matches!(
                    self.request.purpose,
                    crate::chat::events::RequestPurpose::Subagent(_)
                ) {
                crate::chat::events::RequestPurpose::SubagentFinalSummary
            } else {
                self.request.purpose
            },
            // 系统提示在 turn 创建时冻结；每次采样原样复用，不因压缩改写。
            system_prompt: self.request.system_prompt.clone(),
            // 工具快照随轮次冻结：同一 turn 的后续采样不会看到新启动的 MCP 工具。
            tools: self.request.tools.clone(),
            cache: self.request.cache.clone(),
        }
    }

    /// 本轮是否为受限 agent 轮次（子 agent 或旁路问答）：禁止递归控制工具。
    pub fn is_subagent(&self) -> bool {
        matches!(
            self.request.purpose,
            crate::chat::events::RequestPurpose::Subagent(_)
                | crate::chat::events::RequestPurpose::SubagentFinalSummary
                | crate::chat::events::RequestPurpose::Btw
        )
    }

    /// 追加一次模型响应：可见正文（若有）按出现顺序合并为一条 assistant 文本，
    /// 随后按 ordinal 顺序追加工具调用（结构必须保留，不能拼进文本）。
    ///
    /// 参数不是 JSON 对象时跳过该调用（`ready_calls` 已保证对象，这里只做防御）。
    #[allow(dead_code)]
    pub(super) fn push_response(&mut self, text: String, calls: &[ReadyToolCall]) {
        let parts = if text.is_empty() {
            Vec::new()
        } else {
            vec![ModelItem::AssistantText(text)]
        };
        self.push_response_parts(parts, calls);
    }

    /// 追加一次模型响应：按流内真实顺序保留思考块、签名正文与工具调用（含 `provider_metadata_json`）。
    pub(super) fn push_response_items(&mut self, items: Vec<ModelItem>) {
        self.items.extend(items);
    }

    /// 追加一次模型响应：按流内顺序保留思考块、签名正文与工具调用（含 `provider_metadata_json`）。
    #[allow(dead_code)]
    pub(super) fn push_response_parts(&mut self, parts: Vec<ModelItem>, calls: &[ReadyToolCall]) {
        self.items.extend(parts);
        for call in calls {
            let Ok(input) = serde_json::from_str::<serde_json::Value>(&call.arguments_json) else {
                tracing::debug!(
                    target: "lx::agent",
                    call_id = %call.call_id,
                    name = %call.name,
                    "skip tool call in current turn: arguments are not valid JSON"
                );
                continue;
            };
            self.items.push(ModelItem::AssistantToolCall {
                call_id: call.call_id.clone(),
                name: call.name.clone(),
                input,
                provider_metadata_json: call.provider_metadata_json.clone(),
            });
        }
    }

    /// 注入一次当前轮的 steer 输入：用户消息（含图片）与随行 skill 正文块。
    ///
    /// 与 turn 起点 assembly 一致：skill 块排在当前用户消息之后；工具与模型快照
    /// 在本轮内保持冻结，usage/billing 也不重置。
    pub(super) fn push_steer_input(&mut self, input: super::SteerInput) {
        // steer 封段并推进会话 revision，旧冻结前缀计划与缓存命中资格必须立即失效。
        self.completed_prefix_plan = None;
        self.clear_cache_hit_evidence();
        // turns：旧纯文本视图也要能看到 steer（transports 的 items 为空时才回退）。
        self.request.turns.push(crate::chat::events::ChatTurn {
            role: "user".into(),
            text: input.text.clone(),
            reasoning_metadata: None,
        });
        if input.images.is_empty() {
            self.items.push(ModelItem::UserText(input.text));
        } else {
            self.items.push(ModelItem::UserContent {
                text: input.text,
                images: input.images,
            });
        }
        for block in input.skill_blocks {
            self.items.push(ModelItem::UserText(block));
        }
    }

    /// 追加一条本地命令结果（user 角色事实，排在已闭合工具对之后）。
    ///
    /// 同时进入 `turns` 纯文本视图与 `items` 结构化视图：不支持 item 的 transport
    /// 也能读到命令事实。
    pub(super) fn push_user_context(&mut self, text: String) {
        self.synthetic_user_indices.insert(self.items.len());
        self.items.push(ModelItem::UserText(text.clone()));
        self.request.turns.push(crate::chat::events::ChatTurn {
            role: "user".into(),
            text,
            reasoning_metadata: None,
        });
    }

    /// 冷启动 MCP 预热在异步启动阶段就绪后，幂等合并/替换本轮冻结上下文的 MCP 工具声明与说明段。
    pub fn replace_mcp_snapshot(&mut self, snapshot: &crate::mcp::McpToolSnapshot) {
        if self.tools_explicitly_disabled
            || (snapshot.tools().is_empty() && snapshot.servers().is_empty())
        {
            return;
        }
        let is_explorer = matches!(
            self.request.purpose,
            crate::chat::events::RequestPurpose::Subagent(role)
                if role.base() == crate::chat::agent::BaseRole::Explorer
        );
        let is_btw = matches!(
            self.request.purpose,
            crate::chat::events::RequestPurpose::Btw
        );
        // 主会话 Plan 模式保持 `tools` 数组与 Build 模式字节级恒定（由 admission 硬拦截），
        // 仅 Explorer 与 /btw 在 schema 层面按只读过滤。
        let read_only_only = is_btw || is_explorer;
        let prev_tool_names: Vec<String> = self
            .request
            .tools
            .iter()
            .map(|decl| decl.name.clone())
            .collect();
        let prev_prompt = self.request.system_prompt.clone();
        let existing: std::collections::HashSet<String> = prev_tool_names.iter().cloned().collect();
        let tools = std::sync::Arc::make_mut(&mut self.request.tools);
        if snapshot.is_deferred_mode() {
            // 若冷启动合并后跨越延迟阈值，移除此前可能直出的非 always_load MCP 工具，改走 mcp_search + mcp_call。
            tools.retain(|decl| {
                if !crate::mcp::is_mcp_tool(&decl.name) {
                    return true;
                }
                snapshot
                    .tool(&decl.name)
                    .is_some_and(|entry| snapshot.is_server_always_load(&entry.server))
            });
            let existing_after: std::collections::HashSet<String> =
                tools.iter().map(|decl| decl.name.clone()).collect();
            let mut has_deferred = false;
            for tool in snapshot.tools() {
                if read_only_only && !crate::chat::tools::is_mcp_tool_read_only(tool) {
                    continue;
                }
                if snapshot.is_server_always_load(&tool.server) {
                    if !existing_after.contains(&tool.qualified) {
                        tools.push(crate::chat::tools::ToolDecl {
                            name: tool.qualified.clone(),
                            description: tool.description.clone(),
                            parameters: tool.parameters.clone(),
                        });
                    }
                } else {
                    has_deferred = true;
                }
            }
            if has_deferred {
                if !existing_after.contains(crate::chat::tools::MCP_SEARCH_TOOL) {
                    tools.push(crate::chat::tools::mcp_search_decl());
                }
                if !existing_after.contains(crate::chat::tools::MCP_CALL_TOOL) {
                    tools.push(crate::chat::tools::mcp_call_decl());
                }
            }
        } else {
            for tool in snapshot.tools() {
                if read_only_only && !crate::chat::tools::is_mcp_tool_read_only(tool) {
                    continue;
                }
                if !existing.contains(&tool.qualified) {
                    tools.push(crate::chat::tools::ToolDecl {
                        name: tool.qualified.clone(),
                        description: tool.description.clone(),
                        parameters: tool.parameters.clone(),
                    });
                }
            }
        }
        if snapshot.has_resources() {
            for decl in crate::chat::tools::resource_tools() {
                if !existing.contains(&decl.name) {
                    tools.push(decl);
                }
            }
        }
        if let Some(mcp_prompt) = snapshot.instructions_prompt()
            && !mcp_prompt.trim().is_empty()
        {
            match self.request.system_prompt.as_mut() {
                Some(prompt) => replace_mcp_servers_section(prompt, &mcp_prompt),
                None => {
                    let mut prompt = crate::chat::prompt::system_prompt();
                    prompt.push_str("\n\n");
                    prompt.push_str(&mcp_prompt);
                    self.request.system_prompt = Some(prompt);
                }
            }
        }
        let tools_mutated = self.request.tools.len() != prev_tool_names.len()
            || self
                .request
                .tools
                .iter()
                .zip(prev_tool_names.iter())
                .any(|(decl, prev)| decl.name != *prev);
        let prompt_mutated = self.request.system_prompt != prev_prompt;
        if tools_mutated || prompt_mutated {
            self.clear_cache_hit_evidence();
        }
        if (tools_mutated || prompt_mutated)
            && let Some(sid) = self.cache_session_id()
        {
            crate::chat::cache_diag::record_expected_rebuild(
                sid,
                crate::chat::cache_diag::ExpectedRebuildReason::McpSnapshotUpdate,
            );
        }
    }

    /// 在本轮最后一条用户输入之前插入 Hook 上下文（保持与 `/resume` 回放一致的先后顺序）。
    pub fn insert_hook_context_before_last_user(&mut self, wrapped_text: String) {
        if wrapped_text.trim().is_empty() {
            return;
        }
        let pos = self
            .items
            .iter()
            .rposition(|item| {
                matches!(item, ModelItem::UserText(_) | ModelItem::UserContent { .. })
            })
            .unwrap_or(self.items.len());
        self.items.insert(pos, ModelItem::UserText(wrapped_text));
        self.clear_cache_hit_evidence();
        // 若插入位置落在已冻结前缀切点之前，前缀结构已改变，必须失效正式压缩计划；
        // 落在当前轮后缀（`pos >= item_cut`）时前缀保持完整不变。
        if self
            .completed_prefix_plan
            .as_ref()
            .is_some_and(|plan| pos < plan.item_cut)
        {
            self.completed_prefix_plan = None;
        }
        // 插入项在 `pos` 处导致后续所有索引右移 1 位，同步平移 `synthetic_user_indices` 并标记 `pos` 为合成消息。
        let mut shifted = std::collections::BTreeSet::new();
        for &idx in &self.synthetic_user_indices {
            shifted.insert(if idx >= pos { idx + 1 } else { idx });
        }
        shifted.insert(pos);
        self.synthetic_user_indices = shifted;
        if let Some(idx) = self.initial_summary_index
            && idx >= pos
        {
            self.initial_summary_index = Some(idx + 1);
        }
    }

    /// 追加一条工具结果（与前面的调用成对；失败结果带 `is_error`）。
    ///
    /// 回放侧单条结果上限与历史装配同一口径（[`crate::chat::context::MAX_TOOL_RESULT_REPLAY_BYTES`]）：
    /// 超限截断并显式标记，不静默省略；落库结果体本身不变。
    pub(super) fn push_tool_result(
        &mut self,
        call_id: &str,
        content: String,
        is_error: bool,
        images: Vec<crate::chat::events::ModelImage>,
    ) {
        self.items.push(ModelItem::ToolResult {
            call_id: call_id.to_string(),
            content: crate::chat::context::truncate_result_for_replay(&content),
            is_error,
            images,
        });
    }
}

/// 原地替换或追加系统提示中的 `## MCP servers` 段落，避免重复注入已就绪 server 说明。
///
/// 优先按显式闭合标记 `<!-- /mcp_servers -->` 定位段尾，避免 MCP server 自身说明内含
/// `\n\n## ` 二级标题时截断不净并残留旧片段；无闭合标记时兼容回退至下一 `## ` 或末尾。
fn replace_mcp_servers_section(prompt: &mut String, mcp_prompt: &str) {
    let header = "## MCP servers";
    let Some(start) = prompt.find(header) else {
        prompt.push_str("\n\n");
        prompt.push_str(mcp_prompt);
        return;
    };
    let after_header = start + header.len();
    let end_marker = "<!-- /mcp_servers -->";
    let end = if let Some(rel) = prompt[after_header..].find(end_marker) {
        after_header + rel + end_marker.len()
    } else {
        prompt[after_header..]
            .find("\n\n## ")
            .map(|rel| after_header + rel)
            .unwrap_or(prompt.len())
    };
    prompt.replace_range(start..end, mcp_prompt);
}

/// 自动压缩摘要的系统段包裹（与手动 compact 的 `<compact_summary>` 同形）。
pub(super) fn compact_summary_prompt(summary: &str) -> String {
    format!(
        "<compact_summary>\nThis is a summary of earlier work in this subagent run that was \
         compacted automatically. Treat it as established context, not as a new request.\n\n\
         {summary}\n</compact_summary>"
    )
}

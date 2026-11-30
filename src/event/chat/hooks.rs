//! Event 层 Hook 运行时编排：按工作区缓存 `HooksEngine`、驱动同步/异步调度、落库与会话退出清理。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch};

use crate::app::state::{AppState, FrozenModel, ModelsSnapshot, RequestKey};
use crate::app::update;
use crate::chat::hooks::{
    AsyncHookCompletion, AsyncHookPool, DefaultHookLlmRunner, HookContextCommon,
    HookContextPayload, HookDispatchRequest, HookDispatchResponse, HookLlmRunner, HookMcpExecutor,
    HookModelResolver, HookModelTarget, HookRunCallbacks, HookRunSummary, HooksEngine,
    McpManagerHookExecutor, permission_mode_str,
};
use crate::config::ai::ModelSelection;
use crate::config::hooks::{
    DiscoveryReport, HookDiscoveryPaths, discover_hooks_for_workspace, discover_hooks_from_paths,
    resolve_repo_root,
};
use crate::db::chat::HookEventInsert;
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::tiling::PaneId;

use super::ChatStreams;

/// 会话级绑定记录：用于后台 `SessionEnd` 触发与异步完成映射。
#[derive(Debug, Clone)]
pub(crate) struct HookSessionBinding {
    pub pane: PaneId,
    pub workspace: PathBuf,
    pub repo_root: Option<PathBuf>,
    pub common: HookContextCommon,
    pub default_model: Option<HookModelTarget>,
}

/// 轮次级绑定记录：供 `agent_loop` 在 `RunHook` 时读取冻结上下文。
#[derive(Clone)]
pub(crate) struct TurnHookBinding {
    pub pane: PaneId,
    pub workspace: PathBuf,
    pub repo_root: Option<PathBuf>,
    pub common: HookContextCommon,
    pub default_model: Option<HookModelTarget>,
    pub mcp_executor: Option<Arc<dyn HookMcpExecutor>>,
    pub cancel: watch::Receiver<bool>,
}

/// 轮次运行期间暂存的 `Stop` Hook 完成项：待整轮 Agent 真正停止后再统一落库与展示 `◆`。
#[derive(Debug, Clone)]
pub(crate) struct PendingStopHook {
    pub workspace: PathBuf,
    pub session_id: String,
    pub summary: HookRunSummary,
    pub contexts: Vec<HookContextPayload>,
}

/// 事件循环唯一持有的 Hook 运行时状态。
pub(crate) struct EventHooksRuntime {
    async_tx: mpsc::UnboundedSender<AsyncHookCompletion>,
    async_rx: mpsc::UnboundedReceiver<AsyncHookCompletion>,
    engines: HashMap<Option<PathBuf>, HooksEngine>,
    sessions: HashMap<String, HookSessionBinding>,
    turns: HashMap<RequestKey, TurnHookBinding>,
    pending_stop_hooks: HashMap<RequestKey, Vec<PendingStopHook>>,
    pending_async_contexts: HashMap<String, Vec<HookContextPayload>>,
    pending_session_starts: HashMap<String, String>,
    llm_runner: Arc<dyn HookLlmRunner>,
    /// 测试覆盖：若非空，发现阶段仅从给定路径读取而不触碰用户真实家目录。
    test_paths_override: Option<HookDiscoveryPaths>,
}

impl Default for EventHooksRuntime {
    fn default() -> Self {
        let (async_tx, async_rx) = mpsc::unbounded_channel();
        Self {
            async_tx,
            async_rx,
            engines: HashMap::new(),
            sessions: HashMap::new(),
            turns: HashMap::new(),
            pending_stop_hooks: HashMap::new(),
            pending_async_contexts: HashMap::new(),
            pending_session_starts: HashMap::new(),
            llm_runner: Arc::new(DefaultHookLlmRunner::default()),
            test_paths_override: None,
        }
    }
}

impl EventHooksRuntime {
    /// 注入隔离测试路径覆盖，避免读取真实 `~/.lx-t[-dev]/config/`。
    #[cfg(test)]
    pub(crate) fn set_test_paths_override(&mut self, paths: HookDiscoveryPaths) {
        self.test_paths_override = Some(paths);
        self.engines.clear();
    }

    /// 测试辅助：当前缓存的仓库级 Hook 引擎数量。
    #[cfg(test)]
    pub(crate) fn cached_engine_count(&self) -> usize {
        self.engines.len()
    }

    /// 刷新模型解析器（每次模型快照重载后调用）。
    pub(crate) fn update_models(&mut self, models: &ModelsSnapshot) {
        let resolver = build_hook_model_resolver(models);
        self.llm_runner = Arc::new(DefaultHookLlmRunner::new(Some(resolver)));
        let pool = AsyncHookPool::new(self.async_tx.clone());
        for engine in self.engines.values_mut() {
            *engine = HooksEngine::with_async_pool(
                engine.report.clone(),
                pool.clone(),
                None,
                Arc::clone(&self.llm_runner),
            );
        }
    }

    /// 标记指定会话下一次 `SessionStart` 应触发的来源（`startup` / `resume` / `fork` / `compact` / `clear`）。
    pub(crate) fn mark_pending_session_start(&mut self, session_id: &str, source: &str) {
        self.pending_session_starts
            .insert(session_id.to_string(), source.to_string());
    }

    /// 取出当前会话待触发的 `SessionStart` 来源；若是从未登记过的全新会话，默认按 `"startup"` 处理。
    pub(crate) fn take_session_start_source(&mut self, session_id: &str) -> Option<String> {
        if let Some(source) = self.pending_session_starts.remove(session_id) {
            return Some(source);
        }
        (!self.sessions.contains_key(session_id)).then(|| "startup".to_string())
    }

    /// 获取（或按需加载）指定仓库根对应的 `HooksEngine`。
    pub(crate) fn engine_for_repo(&mut self, repo_root: Option<&Path>) -> HooksEngine {
        let key = repo_root.map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
        if let Some(engine) = self.engines.get(&key) {
            return engine.clone();
        }
        let report = match &self.test_paths_override {
            Some(paths) => discover_hooks_from_paths(paths),
            None => discover_hooks_for_workspace(key.as_deref()),
        };
        let pool = AsyncHookPool::new(self.async_tx.clone());
        let engine = HooksEngine::with_async_pool(report, pool, None, Arc::clone(&self.llm_runner));
        self.engines.insert(key, engine.clone());
        engine
    }

    /// 磁盘配置发生变化时，重载全部已缓存工作区与给定项目根的 Hook 配置。
    pub(crate) fn reload_for_roots(&mut self, state: &mut AppState, roots: &[PathBuf]) -> bool {
        let mut target_keys: HashSet<Option<PathBuf>> = self.engines.keys().cloned().collect();
        target_keys.insert(None);
        for root in roots {
            let repo = resolve_repo_root(root);
            target_keys.insert(Some(repo));
        }
        let mut changed = false;
        let pool = AsyncHookPool::new(self.async_tx.clone());
        let mut reports = Vec::new();
        for key in target_keys {
            let report = match &self.test_paths_override {
                Some(paths) => discover_hooks_from_paths(paths),
                None => discover_hooks_for_workspace(key.as_deref()),
            };
            let engine_changed = self.engines.get(&key).is_none_or(|prev| {
                prev.report.entries != report.entries || prev.report.warnings != report.warnings
            });
            changed |= engine_changed;
            let engine = HooksEngine::with_async_pool(
                report.clone(),
                pool.clone(),
                None,
                Arc::clone(&self.llm_runner),
            );
            self.engines.insert(key.clone(), engine);
            reports.push((key, report));
        }

        for pane in state.all_pane_ids() {
            let pane_root = update::hooks_root_for_pane(state, pane);
            let repo_key =
                (!pane_root.as_os_str().is_empty()).then(|| resolve_repo_root(&pane_root));
            if let Some((_, report)) = reports.iter().find(|(k, _)| *k == repo_key) {
                changed |= update::sync_hooks_catalog_for_root(
                    state,
                    &pane_root,
                    snapshot_from_report(report),
                );
            }
        }
        changed
    }

    fn state_path_for_write(&self) -> Option<PathBuf> {
        self.test_paths_override
            .as_ref()
            .and_then(|paths| paths.state_path.clone())
            .or_else(|| crate::config::hooks::hooks_state_path().ok())
    }

    fn force_reload_pane_root(&mut self, state: &mut AppState, pane: PaneId) -> bool {
        let pane_root = update::hooks_root_for_pane(state, pane);
        let repo_key = (!pane_root.as_os_str().is_empty()).then(|| resolve_repo_root(&pane_root));
        let report = match &self.test_paths_override {
            Some(paths) => discover_hooks_from_paths(paths),
            None => discover_hooks_for_workspace(repo_key.as_deref()),
        };
        let pool = AsyncHookPool::new(self.async_tx.clone());
        let engine =
            HooksEngine::with_async_pool(report.clone(), pool, None, Arc::clone(&self.llm_runner));
        self.engines.insert(repo_key, engine);
        update::sync_hooks_catalog_for_root(state, &pane_root, snapshot_from_report(&report))
    }

    /// 登记会话与轮次的冻结 Hook 上下文。
    pub(crate) fn register_turn(&mut self, key: RequestKey, binding: TurnHookBinding) {
        self.sessions.insert(
            key.session.clone(),
            HookSessionBinding {
                pane: binding.pane,
                workspace: binding.workspace.clone(),
                repo_root: binding.repo_root.clone(),
                common: binding.common.clone(),
                default_model: binding.default_model.clone(),
            },
        );
        self.turns.insert(key, binding);
    }

    /// 清理轮次绑定（轮次结束或失败时调用；会话级绑定留待切换/关闭/退出时再发 `SessionEnd`）。
    pub(crate) fn finish_turn(&mut self, key: &RequestKey) {
        self.turns.remove(key);
        self.pending_stop_hooks.remove(key);
    }

    /// 暂存轮次中完成的 `Stop` Hook，待整轮 Agent 真正停止后再展示。
    pub(crate) fn buffer_stop_hook(
        &mut self,
        key: RequestKey,
        workspace: PathBuf,
        session_id: String,
        summary: HookRunSummary,
        contexts: Vec<HookContextPayload>,
    ) {
        self.pending_stop_hooks
            .entry(key)
            .or_default()
            .push(PendingStopHook {
                workspace,
                session_id,
                summary,
                contexts,
            });
    }

    /// 按发生顺序取出整轮待展示的 `Stop` Hook 记录。
    pub(crate) fn take_stop_hooks(&mut self, key: &RequestKey) -> Vec<PendingStopHook> {
        self.pending_stop_hooks.remove(key).unwrap_or_default()
    }

    /// 取出某会话在途累积的异步 Hook 注入上下文。
    pub(crate) fn take_async_contexts(&mut self, session_id: &str) -> Vec<HookContextPayload> {
        self.pending_async_contexts
            .remove(session_id)
            .unwrap_or_default()
    }

    /// 非阻塞拉取异步 Hook 后台完成项：更新 UI 状态、落库卡片/上下文并缓存待注入模型上下文。
    pub(crate) fn drain_async_completions(
        &mut self,
        state: &mut AppState,
        persistence: &Persistence,
    ) -> bool {
        let mut changed = false;
        while let Ok(completion) = self.async_rx.try_recv() {
            let binding = self.sessions.get(&completion.session_id).cloned();
            if let Some(binding) = &binding {
                changed |= update::on_hook_completed(
                    state,
                    binding.pane,
                    &completion.session_id,
                    &completion.summary,
                );
            }
            if let Some(binding) = binding {
                let anchor = active_streaming_anchor(state, binding.pane, &completion.session_id);
                if completion.summary.event_name == crate::config::hooks::HookEventName::Stop
                    && let Some((key, _, _)) = anchor
                {
                    self.buffer_stop_hook(
                        key,
                        binding.workspace,
                        completion.session_id.clone(),
                        completion.summary,
                        completion.contexts.clone(),
                    );
                } else if completion.summary.should_show_card() || !completion.contexts.is_empty() {
                    let (msg_id, step_pos) = if completion.summary.event_name
                        != crate::config::hooks::HookEventName::SessionEnd
                        && let Some((_, assistant_id, next_pos)) = anchor
                    {
                        (Some(assistant_id), Some(next_pos))
                    } else {
                        (None, None)
                    };
                    if let Some(record) = persist_hook_summary_at(
                        persistence,
                        &binding.workspace,
                        &completion.session_id,
                        &completion.summary,
                        &completion.contexts,
                        msg_id.as_deref(),
                        step_pos,
                    ) {
                        changed |= update::on_hook_persisted(
                            state,
                            binding.pane,
                            &completion.session_id,
                            &record,
                        );
                    }
                }
            }
            if !completion.contexts.is_empty() {
                self.pending_async_contexts
                    .entry(completion.session_id)
                    .or_default()
                    .extend(completion.contexts);
            }
        }
        changed
    }

    /// 探测不再绑定于任何可见 `lx` 窗格的会话并异步触发 `SessionEnd`。
    pub(crate) fn reconcile_sessions(
        &mut self,
        state: &AppState,
        sender: &mpsc::UnboundedSender<AppEvent>,
    ) {
        let mut active_sessions = HashSet::new();
        let mut existing_panes = HashSet::new();
        for pane_id in state.all_pane_ids() {
            existing_panes.insert(pane_id);
            if let Some(pane) = state.pane_anywhere(pane_id) {
                if let Some(sid) = pane.lx.chat.session_id.as_deref() {
                    active_sessions.insert(sid.to_string());
                }
                for run in &pane.lx.agents.runs {
                    if let Some(sid) = run.chat.session_id.as_deref() {
                        active_sessions.insert(sid.to_string());
                    }
                }
            }
        }
        let departed: Vec<String> = self
            .sessions
            .keys()
            .filter(|sid| !active_sessions.contains(*sid))
            .cloned()
            .collect();
        for sid in departed {
            let Some(binding) = self.sessions.remove(&sid) else {
                continue;
            };
            self.pending_async_contexts.remove(&sid);
            self.pending_session_starts.remove(&sid);
            let reason = if existing_panes.contains(&binding.pane) {
                "switch"
            } else {
                "close"
            };
            let engine = self.engine_for_repo(binding.repo_root.as_deref());
            if engine.is_empty() {
                continue;
            }
            let sender = sender.clone();
            tokio::spawn(async move {
                run_session_end_task(&engine, &binding, reason, &sender).await;
            });
        }
    }
}

/// 将 `FrozenModel` 转换为 `chat::hooks` 所需的独立 `HookModelTarget`。
pub(crate) fn frozen_to_hook_model_target(frozen: &FrozenModel) -> HookModelTarget {
    HookModelTarget {
        model: crate::db::chat::ModelSnapshot {
            provider: frozen.provider.clone(),
            model: frozen.model.clone(),
            variant: frozen.variant.clone(),
        },
        transport_kind: frozen.transport.clone(),
        base_url: frozen.base_url.clone(),
        api_key: (!frozen.api_key.is_empty()).then(|| frozen.api_key.clone()),
        variant_params: frozen.variant_params.clone(),
        idle_timeout: Duration::from_millis(frozen.idle_timeout_ms),
    }
}

/// 构造按 `"provider/model[@variant]"` 解析模型的回调。
pub(crate) fn build_hook_model_resolver(models: &ModelsSnapshot) -> HookModelResolver {
    let snapshot = models.clone();
    Arc::new(move |spec: &str| {
        let trimmed = spec.trim();
        let (provider_model, variant) = match trimmed.split_once('@') {
            Some((pm, v)) => (pm.trim(), Some(v.trim().to_string())),
            None => (trimmed, None),
        };
        let (provider, model) = provider_model.split_once('/')?;
        let selection = ModelSelection {
            provider: provider.trim().to_string(),
            model: model.trim().to_string(),
            variant,
        };
        let frozen = FrozenModel::resolve(&snapshot, &selection)?;
        Some(frozen_to_hook_model_target(&frozen))
    })
}

/// 从窗格当前状态构造 `HookContextCommon`。
pub(crate) fn build_common_context(
    state: &AppState,
    pane: PaneId,
    session_id: &str,
    turn_id: Option<String>,
    cwd: &Path,
    repo_root: Option<&Path>,
    frozen: &FrozenModel,
) -> HookContextCommon {
    let sandbox = state.effective_sandbox_for_pane(pane);
    let allow_all = state
        .pane_anywhere(pane)
        .is_some_and(|p| p.lx.sandbox_mode.is_none())
        && sandbox.mode == crate::config::sandbox::SandboxMode::DangerFullAccess;
    HookContextCommon {
        session_id: session_id.to_string(),
        turn_id,
        cwd: cwd.to_path_buf(),
        workspace_root: repo_root.unwrap_or(cwd).to_path_buf(),
        model: frozen.model.clone(),
        provider: frozen.provider.clone(),
        permission_mode: permission_mode_str(sandbox.mode, allow_all).to_string(),
        agent_id: None,
        agent_type: None,
    }
}

/// 处理 `agent_loop` 发起的 `RunHook` 请求：异步执行不阻塞主事件循环。
pub(crate) fn handle_run_hook(
    streams: &mut ChatStreams,
    request_key: RequestKey,
    request: HookDispatchRequest,
    reply: oneshot::Sender<HookDispatchResponse>,
) -> bool {
    let Some(sender) = streams.event_sender.clone() else {
        let _ = reply.send(HookDispatchResponse::default());
        return false;
    };
    let Some(binding) = streams.hooks.turns.get(&request_key).cloned() else {
        let _ = reply.send(HookDispatchResponse::default());
        return false;
    };
    let engine = streams.hooks.engine_for_repo(binding.repo_root.as_deref());
    if engine.is_empty() {
        let _ = reply.send(HookDispatchResponse::default());
        return false;
    }

    let is_uncancellable = matches!(
        request,
        HookDispatchRequest::Interrupt | HookDispatchRequest::PostModelRequest { .. }
    );
    let (_uncancel_tx, uncancel_rx) = watch::channel(false);
    let cancel = if is_uncancellable {
        uncancel_rx
    } else {
        binding.cancel.clone()
    };

    let request_tool_call_id = match &request {
        HookDispatchRequest::PreToolUse { tool_use_id, .. }
        | HookDispatchRequest::PostToolUse { tool_use_id, .. } => Some(tool_use_id.clone()),
        HookDispatchRequest::PermissionRequest { tool_use_id, .. } => tool_use_id.clone(),
        _ => None,
    };

    tokio::spawn(async move {
        let _keep_tx = _uncancel_tx;
        let ctx = engine.dispatch_context(
            &binding.common,
            binding.default_model.clone(),
            binding.mcp_executor.clone(),
        );
        let pane = binding.pane;
        let workspace = binding.workspace.clone();
        let session_id = binding.common.session_id.clone();

        let mut on_started = |summary: &HookRunSummary| {
            let mut summary = summary.clone();
            if summary.tool_call_id.is_none() {
                summary.tool_call_id = request_tool_call_id.clone();
            }
            let _ = sender.send(AppEvent::HookStarted {
                pane,
                session_id: session_id.clone(),
                summary,
            });
        };
        let mut on_completed = |summary: &HookRunSummary| {
            let mut summary = summary.clone();
            if summary.tool_call_id.is_none() {
                summary.tool_call_id = request_tool_call_id.clone();
            }
            let persist = summary.should_show_card() || summary.merged_context().is_some();
            let _ = sender.send(AppEvent::HookCompleted {
                pane,
                workspace: workspace.clone(),
                session_id: session_id.clone(),
                summary,
                contexts: Vec::new(),
                persist,
            });
        };
        let callbacks = HookRunCallbacks {
            on_started: Some(&mut on_started),
            on_completed: Some(&mut on_completed),
        };
        let (_summaries, response) = engine
            .dispatch_loop_hook(&ctx, &binding.common, request, callbacks, cancel)
            .await;
        let _ = reply.send(response);
    });
    false
}

/// 处理 `agent_loop` 发起的 `DrainAsyncHooks` 请求。
pub(crate) fn handle_drain_async_hooks(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    reply: oneshot::Sender<Vec<HookContextPayload>>,
) -> bool {
    let changed = streams.hooks.drain_async_completions(state, persistence);
    let contexts = streams.hooks.take_async_contexts(&key.session);
    let _ = reply.send(contexts);
    changed
}

/// 返回指定窗格与会话当前活跃流式助手消息的 `(RequestKey, assistant_id, next_step_position)`。
pub(crate) fn active_streaming_anchor(
    state: &AppState,
    pane: PaneId,
    session_id: &str,
) -> Option<(RequestKey, String, i64)> {
    let target = state.pane_anywhere(pane)?;
    let crate::app::state::RequestState::Streaming { key, assistant_id } = &target.lx.chat.request
    else {
        return None;
    };
    if key.session != session_id {
        return None;
    }
    let next_pos = target
        .lx
        .chat
        .messages
        .iter()
        .find(|message| message.id == *assistant_id)
        .map_or(0, crate::app::state::ChatMessageView::next_position);
    Some((key.clone(), assistant_id.clone(), next_pos))
}

/// 把满足留卡或带 `additionalContext` 的 Hook 摘要写入 SQLite `agent_hook_event`。
#[allow(dead_code)]
pub(crate) fn persist_hook_summary(
    persistence: &Persistence,
    workspace: &Path,
    session_id: &str,
    summary: &HookRunSummary,
    extra_contexts: &[HookContextPayload],
) -> Option<crate::db::chat::HookEventRecord> {
    persist_hook_summary_at(
        persistence,
        workspace,
        session_id,
        summary,
        extra_contexts,
        None,
        None,
    )
}

/// 把满足留卡或带 `additionalContext` 的 Hook 摘要写入 SQLite `agent_hook_event`（支持消息内锚定）。
pub(crate) fn persist_hook_summary_at(
    persistence: &Persistence,
    workspace: &Path,
    session_id: &str,
    summary: &HookRunSummary,
    extra_contexts: &[HookContextPayload],
    message_id: Option<&str>,
    step_position: Option<i64>,
) -> Option<crate::db::chat::HookEventRecord> {
    let mut injected = summary.merged_context();
    if injected.is_none() && !extra_contexts.is_empty() {
        let joined: Vec<&str> = extra_contexts
            .iter()
            .filter(|c| !c.text.trim().is_empty())
            .map(|c| c.text.as_str())
            .collect();
        if !joined.is_empty() {
            injected = Some(joined.join("\n\n"));
        }
    }
    let visible = summary.should_show_card();
    if !visible && injected.is_none() {
        return None;
    }
    let entries_json = serde_json::to_string(&summary.entries).unwrap_or_else(|_| "[]".into());
    let detail = crate::db::chat::HookEventDetail {
        target_summary: summary.target_summary.clone(),
        trigger_detail: summary.trigger_detail.clone(),
        tool_call_id: summary.tool_call_id.clone(),
    };
    let detail_json = (detail.target_summary.is_some()
        || detail.trigger_detail.is_some()
        || detail.tool_call_id.is_some())
    .then(|| serde_json::to_string(&detail).ok())
    .flatten();
    match persistence.record_hook_event(
        workspace,
        &HookEventInsert {
            session_id: session_id.to_string(),
            event_name: summary.event_name.pascal_name().to_string(),
            handler_type: summary.handler_type.as_str().to_string(),
            source: summary.source.as_str().to_string(),
            source_label: summary.source_label.clone(),
            status: summary.status.as_str().to_string(),
            status_message: summary.status_message.clone(),
            summary_text: summary.display_summary_text(),
            entries_json,
            injected_context: injected,
            visible,
            duration_ms: summary.duration_ms,
            message_id: message_id.map(str::to_string),
            step_position,
            detail_json,
        },
    ) {
        Ok(record) => Some(record),
        Err(error) => {
            tracing::warn!(target: "lx::hooks", %error, "failed to persist hook event");
            None
        }
    }
}

/// 构造带 `AppEvent` 回调的 `HookRunCallbacks` 并在 `stream_start` / `compact` / `subagent` 异步任务中运行同步 Hook。
pub(crate) fn make_mcp_executor(
    snapshot: Arc<crate::mcp::McpToolSnapshot>,
    session_id: &str,
) -> Arc<dyn HookMcpExecutor> {
    Arc::new(McpManagerHookExecutor::new(
        crate::mcp::global_manager().clone(),
        snapshot,
        session_id,
    ))
}

async fn run_session_end_task(
    engine: &HooksEngine,
    binding: &HookSessionBinding,
    reason: &str,
    sender: &mpsc::UnboundedSender<AppEvent>,
) {
    let ctx = engine.dispatch_context(&binding.common, binding.default_model.clone(), None);
    let pane = binding.pane;
    let workspace = binding.workspace.clone();
    let session_id = binding.common.session_id.clone();
    let mut on_started = |summary: &HookRunSummary| {
        let _ = sender.send(AppEvent::HookStarted {
            pane,
            session_id: session_id.clone(),
            summary: summary.clone(),
        });
    };
    let mut on_completed = |summary: &HookRunSummary| {
        let _ = sender.send(AppEvent::HookCompleted {
            pane,
            workspace: workspace.clone(),
            session_id: session_id.clone(),
            summary: summary.clone(),
            contexts: Vec::new(),
            persist: summary.should_show_card(),
        });
    };
    let callbacks = HookRunCallbacks {
        on_started: Some(&mut on_started),
        on_completed: Some(&mut on_completed),
    };
    crate::chat::hooks::events::session::run_session_end(
        &ctx,
        engine.handlers(),
        &binding.common,
        reason,
        callbacks,
    )
    .await;
}

/// 退出阶段触发剩余会话 `SessionEnd(exit)` Hook 的独立子预算。
const SESSION_END_EXIT_BUDGET: Duration = Duration::from_millis(350);
/// 退出阶段并行回收所有已缓存 `AsyncHookPool` 的子预算。
const ASYNC_POOL_SHUTDOWN_BUDGET: Duration = Duration::from_millis(400);

/// 应用退出收尾：为仍在运行的会话并发触发 `SessionEnd(reason="exit")` 并关闭全部缓存异步 Hook 池。
/// 返回本次收尾的 `(会话数, 引擎数)`。
pub(crate) async fn shutdown_for_exit(streams: &mut ChatStreams) -> (usize, usize) {
    let remaining: Vec<HookSessionBinding> = streams
        .hooks
        .sessions
        .drain()
        .map(|(_, binding)| binding)
        .collect();
    let session_count = remaining.len();
    let mut end_futs = Vec::new();
    for binding in remaining {
        let engine = streams.hooks.engine_for_repo(binding.repo_root.as_deref());
        if !engine.is_empty() {
            end_futs.push(async move {
                let ctx =
                    engine.dispatch_context(&binding.common, binding.default_model.clone(), None);
                crate::chat::hooks::events::session::run_session_end(
                    &ctx,
                    engine.handlers(),
                    &binding.common,
                    "exit",
                    HookRunCallbacks::default(),
                )
                .await;
            });
        }
    }
    // 收集全部已缓存引擎（含已提前关闭会话留下来的 `AsyncHookPool`），确保后台异步池无条件关闭。
    let engines_to_shutdown: Vec<HooksEngine> = streams
        .hooks
        .engines
        .drain()
        .map(|(_, engine)| engine)
        .collect();
    let engine_count = engines_to_shutdown.len();
    streams.hooks.turns.clear();
    streams.hooks.pending_stop_hooks.clear();
    streams.hooks.pending_async_contexts.clear();
    streams.hooks.pending_session_starts.clear();

    if !end_futs.is_empty() {
        let _ = tokio::time::timeout(SESSION_END_EXIT_BUDGET, futures::future::join_all(end_futs))
            .await;
    }
    if !engines_to_shutdown.is_empty() {
        let shutdown_futs = engines_to_shutdown
            .into_iter()
            .map(|engine| async move { engine.shutdown().await });
        let _ = tokio::time::timeout(
            ASYNC_POOL_SHUTDOWN_BUDGET,
            futures::future::join_all(shutdown_futs),
        )
        .await;
    }
    (session_count, engine_count)
}

/// 判断当前 `DiscoveryReport` 是否包含需要审查的新增/变更仓库 Hook。
#[allow(dead_code)]
pub(crate) fn report_needs_review(report: &DiscoveryReport) -> bool {
    report.pending_review_count > 0
}

fn snapshot_from_report(report: &DiscoveryReport) -> crate::app::state::HooksCatalogSnapshot {
    crate::app::state::HooksCatalogSnapshot {
        repo_root: report.repo_root.clone(),
        entries: report.entries.clone(),
        warnings: report.warnings.clone(),
        pending_review_count: report.pending_review_count,
        pending_review_fingerprint: report.pending_review_fingerprint.clone(),
    }
}

/// 为尚无目录缓存的 `lx` 窗格按需填充 `state.hooks_catalog`（支持首次进入触发 `HookReview`）。
pub(crate) fn sync_missing_hooks_catalog(state: &mut AppState, streams: &mut ChatStreams) -> bool {
    let mut missing = Vec::new();
    for pane in state.all_pane_ids() {
        let Some(target) = state.pane_anywhere(pane) else {
            continue;
        };
        if target.view != crate::app::state::PaneView::Lx {
            continue;
        }
        let root = update::hooks_root_for_pane(state, pane);
        if !state.hooks_catalog.contains_key(&root) {
            missing.push((pane, root));
        }
    }
    let mut changed = false;
    for (pane, root) in missing {
        if state.hooks_catalog.contains_key(&root) {
            continue;
        }
        changed |= streams.hooks.force_reload_pane_root(state, pane);
    }
    changed
}

/// 消费 `/hooks` 面板与 `Overlay::HookReview` 产生的目录刷新与启停/信任写盘效应。
pub(crate) fn apply_hook_effects(
    state: &mut AppState,
    streams: &mut ChatStreams,
    disk_config: &mut crate::event::config_reload::DiskConfigWatcher,
) -> bool {
    use crate::app::effects::Effect;
    let has_hook_effects = state.effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::RefreshHooksCatalog { .. }
                | Effect::ToggleHookEnabled { .. }
                | Effect::SetHookTrust { .. }
                | Effect::TrustAllRepoHooks { .. }
                | Effect::ReloadAllHooks
        )
    });
    if !has_hook_effects {
        return false;
    }

    let effects = std::mem::take(&mut state.effects);
    let mut remaining = Vec::with_capacity(effects.len());
    let mut changed = false;
    let mut wrote_state = false;

    for effect in effects {
        match effect {
            Effect::RefreshHooksCatalog { pane } => {
                changed |= streams.hooks.force_reload_pane_root(state, pane);
            }
            Effect::ToggleHookEnabled { pane, key, enabled } => {
                if mutate_hooks_state_file(streams, |state_file| {
                    let entry = state_file.hooks.entry(key.clone()).or_default();
                    entry.enabled = Some(enabled);
                }) {
                    wrote_state = true;
                }
                changed |= streams.hooks.force_reload_pane_root(state, pane);
            }
            Effect::SetHookTrust {
                pane,
                key,
                trusted_hash,
            } => {
                if mutate_hooks_state_file(streams, |state_file| {
                    let entry = state_file.hooks.entry(key.clone()).or_default();
                    entry.trusted_hash = trusted_hash.clone();
                }) {
                    wrote_state = true;
                }
                changed |= streams.hooks.force_reload_pane_root(state, pane);
            }
            Effect::TrustAllRepoHooks { pane, items } => {
                if mutate_hooks_state_file(streams, |state_file| {
                    for (key, hash) in &items {
                        let entry = state_file.hooks.entry(key.clone()).or_default();
                        entry.trusted_hash = Some(hash.clone());
                    }
                }) {
                    wrote_state = true;
                }
                changed |= streams.hooks.force_reload_pane_root(state, pane);
            }
            Effect::ReloadAllHooks => {
                let roots = super::mcp::project_roots(state);
                changed |= streams.hooks.reload_for_roots(state, &roots);
            }
            other => remaining.push(other),
        }
    }
    state.effects = remaining;
    if wrote_state {
        disk_config.mark_synced(state);
    }
    changed
}

fn mutate_hooks_state_file(
    streams: &ChatStreams,
    mutator: impl FnOnce(&mut crate::config::hooks::HooksStateFile),
) -> bool {
    let Some(path) = streams.hooks.state_path_for_write() else {
        return false;
    };
    let mut file = match crate::config::hooks::load_hooks_state(&path) {
        Ok(file) => file,
        Err(error) => {
            tracing::warn!(target: "lx::hooks", path = %path.display(), %error, "failed to load hooks_state.json; starting fresh");
            crate::config::hooks::HooksStateFile::default()
        }
    };
    mutator(&mut file);
    if let Err(error) = crate::config::hooks::save_hooks_state(&path, &file) {
        tracing::warn!(target: "lx::hooks", path = %path.display(), %error, "failed to save hooks_state.json");
        return false;
    }
    true
}

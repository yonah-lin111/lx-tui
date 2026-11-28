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

/// 事件循环唯一持有的 Hook 运行时状态。
pub(crate) struct EventHooksRuntime {
    async_tx: mpsc::UnboundedSender<AsyncHookCompletion>,
    async_rx: mpsc::UnboundedReceiver<AsyncHookCompletion>,
    engines: HashMap<Option<PathBuf>, HooksEngine>,
    sessions: HashMap<String, HookSessionBinding>,
    turns: HashMap<RequestKey, TurnHookBinding>,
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
            let repo_key = state
                .workspace_cwd_for_pane(pane)
                .map(|cwd| resolve_repo_root(&cwd));
            if let Some((_, report)) = reports.iter().find(|(k, _)| *k == repo_key) {
                changed |= update::sync_hooks_review_count(
                    state,
                    pane,
                    report.pending_review_count,
                    report.pending_review_fingerprint.clone(),
                );
            }
        }
        changed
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
            let workspace = self
                .sessions
                .get(&completion.session_id)
                .map(|s| s.workspace.clone());
            if let Some(binding) = self.sessions.get(&completion.session_id) {
                changed |= update::on_hook_completed(
                    state,
                    binding.pane,
                    &completion.session_id,
                    &completion.summary,
                );
            }
            if let Some(ws) = workspace
                && (completion.summary.should_show_card() || !completion.contexts.is_empty())
                && let Some(record) = persist_hook_summary(
                    persistence,
                    &ws,
                    &completion.session_id,
                    &completion.summary,
                    &completion.contexts,
                )
                && let Some(binding) = self.sessions.get(&completion.session_id)
            {
                changed |=
                    update::on_hook_persisted(state, binding.pane, &completion.session_id, &record);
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
            if let Some(pane) = state.pane_anywhere(pane_id)
                && let Some(sid) = pane.lx.chat.session_id.as_deref()
            {
                active_sessions.insert(sid.to_string());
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
                persist: summary.should_show_card() || summary.merged_context().is_some(),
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

/// 把满足留卡或带 `additionalContext` 的 Hook 摘要写入 SQLite `agent_hook_event`。
pub(crate) fn persist_hook_summary(
    persistence: &Persistence,
    workspace: &Path,
    session_id: &str,
    summary: &HookRunSummary,
    extra_contexts: &[HookContextPayload],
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

/// 应用退出收尾：为仍在运行的会话触发 `SessionEnd(reason="exit")` 并关闭后台异步 Hook 池（总预算 3 秒）。
pub(crate) async fn shutdown_for_exit(streams: &mut ChatStreams) {
    let remaining: Vec<HookSessionBinding> = streams
        .hooks
        .sessions
        .drain()
        .map(|(_, binding)| binding)
        .collect();
    let mut engines_to_shutdown = Vec::new();
    for binding in remaining {
        let engine = streams.hooks.engine_for_repo(binding.repo_root.as_deref());
        engines_to_shutdown.push(engine.clone());
        if !engine.is_empty() {
            let ctx = engine.dispatch_context(&binding.common, binding.default_model.clone(), None);
            let _ = tokio::time::timeout(
                Duration::from_secs(3),
                crate::chat::hooks::events::session::run_session_end(
                    &ctx,
                    engine.handlers(),
                    &binding.common,
                    "exit",
                    HookRunCallbacks::default(),
                ),
            )
            .await;
        }
    }
    for engine in engines_to_shutdown {
        let _ = tokio::time::timeout(Duration::from_secs(1), engine.shutdown()).await;
    }
}

/// 判断当前 `DiscoveryReport` 是否包含需要审查的新增/变更仓库 Hook。
#[allow(dead_code)]
pub(crate) fn report_needs_review(report: &DiscoveryReport) -> bool {
    report.pending_review_count > 0
}

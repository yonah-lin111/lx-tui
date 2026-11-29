//! 无头 `lx-tui exec` 运行时 Hook 装配与事件循环桥接。

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch};

use super::cli::ExecModelTarget;
use super::processor::ExecEventProcessor;
use super::runner::ExecLoopEvent;
use crate::chat::agent_loop::ModelContext;
use crate::chat::context::wrap_hook_context;
use crate::chat::hooks::{
    AsyncHookCompletion, DefaultHookLlmRunner, HookContextCommon, HookContextPayload,
    HookDispatchRequest, HookDispatchResponse, HookMcpExecutor, HookModelTarget, HookRunCallbacks,
    HookRunSummary, HooksEngine, McpManagerHookExecutor, permission_mode_str,
};
use crate::config::hooks::{
    DiscoveryReport, HookDiscoveryPaths, discover_hooks_for_workspace, discover_hooks_from_paths,
    resolve_repo_root,
};
use crate::db::Database;
use crate::db::chat::{HookEventInsert, ModelSnapshot};
use crate::mcp::McpToolSnapshot;

/// 无头模式 Hook 发现策略（生产自动发现三层；单测默认禁用或注入临时路径）。
#[derive(Debug, Clone, Default)]
pub enum ExecHookDiscovery {
    #[default]
    WorkspaceAuto,
    Custom(HookDiscoveryPaths),
    Disabled,
}

/// 无头单轮持有的 Hook 引擎与异步完成通道。
pub(crate) struct ExecHooksRuntime {
    engine: HooksEngine,
    async_rx: mpsc::UnboundedReceiver<AsyncHookCompletion>,
    common: HookContextCommon,
    default_model: Option<HookModelTarget>,
    mcp_executor: Option<Arc<dyn HookMcpExecutor>>,
    pending_async_contexts: Vec<HookContextPayload>,
}

impl ExecHooksRuntime {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn init(
        discovery: ExecHookDiscovery,
        workspace: &Path,
        cwd: &Path,
        session_id: &str,
        model: &ExecModelTarget,
        sandbox_mode: crate::config::sandbox::SandboxMode,
        mcp_snapshot: Arc<McpToolSnapshot>,
        processor: &mut dyn ExecEventProcessor,
    ) -> Self {
        let repo_root = resolve_repo_root(workspace);
        let report = match discovery {
            ExecHookDiscovery::WorkspaceAuto => discover_hooks_for_workspace(Some(&repo_root)),
            ExecHookDiscovery::Custom(paths) => discover_hooks_from_paths(&paths),
            ExecHookDiscovery::Disabled => DiscoveryReport::default(),
        };

        for warning in &report.warnings {
            processor.on_warning(warning);
        }
        if report.pending_review_count > 0 {
            processor.on_warning(&format!(
                "Skipping {} untrusted or modified repository hook(s) in .lx/hooks.json; review and trust them in lx TUI or Web Settings.",
                report.pending_review_count
            ));
        }

        let mcp_executor: Option<Arc<dyn HookMcpExecutor>> =
            Some(Arc::new(McpManagerHookExecutor::new(
                crate::mcp::global_manager().clone(),
                mcp_snapshot,
                session_id,
            )));
        let llm_runner = Arc::new(DefaultHookLlmRunner::default());
        let (engine, async_rx) = HooksEngine::new(report, mcp_executor.clone(), llm_runner);

        let common = HookContextCommon {
            session_id: session_id.to_string(),
            turn_id: None,
            cwd: cwd.to_path_buf(),
            workspace_root: repo_root,
            model: model.model.clone(),
            provider: model.provider.clone(),
            permission_mode: permission_mode_str(sandbox_mode, false).to_string(),
            agent_id: None,
            agent_type: None,
        };
        let default_model = Some(HookModelTarget {
            model: ModelSnapshot {
                provider: model.provider.clone(),
                model: model.model.clone(),
                variant: model.variant.clone(),
            },
            transport_kind: model.transport.clone(),
            base_url: model.base_url.clone(),
            api_key: (!model.api_key.is_empty()).then(|| model.api_key.clone()),
            variant_params: model.variant_params.clone(),
            idle_timeout: Duration::from_millis(model.idle_timeout_ms),
        });

        Self {
            engine,
            async_rx,
            common,
            default_model,
            mcp_executor,
            pending_async_contexts: Vec::new(),
        }
    }

    pub(crate) fn engine(&self) -> &HooksEngine {
        &self.engine
    }

    pub(crate) fn base_common(&self) -> &HookContextCommon {
        &self.common
    }

    pub(crate) fn default_model(&self) -> Option<HookModelTarget> {
        self.default_model.clone()
    }

    pub(crate) fn mcp_executor(&self) -> Option<Arc<dyn HookMcpExecutor>> {
        self.mcp_executor.clone()
    }

    /// 采样前执行 `SessionStart` 与 `UserPromptSubmit`。
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_preflight(
        &self,
        db: &Database,
        workspace: &Path,
        context: &mut ModelContext,
        is_resume: bool,
        prompt: &str,
        processor: &mut dyn ExecEventProcessor,
        cancel: watch::Receiver<bool>,
    ) -> Result<(), String> {
        if self.engine.is_empty() {
            return Ok(());
        }
        let dispatch_ctx = self.engine.dispatch_context(
            &self.common,
            self.default_model.clone(),
            self.mcp_executor.clone(),
        );
        let source = if is_resume { "resume" } else { "startup" };
        let mut started = Vec::new();
        let mut completed = Vec::new();
        let ss_out = {
            let mut on_started = |s: &HookRunSummary| started.push(s.clone());
            let mut on_completed = |s: &HookRunSummary| completed.push(s.clone());
            crate::chat::hooks::events::session::run_session_start(
                &dispatch_ctx,
                self.engine.handlers(),
                &self.common,
                source,
                HookRunCallbacks {
                    on_started: Some(&mut on_started),
                    on_completed: Some(&mut on_completed),
                },
                cancel.clone(),
            )
            .await
        };
        for s in &started {
            processor.on_hook_started(s);
        }
        for s in &completed {
            processor.on_hook_completed(s);
            persist_exec_hook_summary(db, workspace, &self.common.session_id, s);
        }
        if ss_out.should_stop {
            return Err(ss_out
                .stop_reason
                .unwrap_or_else(|| "SessionStart hook stopped execution".into()));
        }
        for c in ss_out.additional_contexts {
            context
                .insert_hook_context_before_last_user(wrap_hook_context("SessionStart", &c.text));
        }

        let mut up_started = Vec::new();
        let mut up_completed = Vec::new();
        let up_out = {
            let mut on_started = |s: &HookRunSummary| up_started.push(s.clone());
            let mut on_completed = |s: &HookRunSummary| up_completed.push(s.clone());
            crate::chat::hooks::events::user_prompt::run_user_prompt_submit(
                &dispatch_ctx,
                self.engine.handlers(),
                &self.common,
                prompt,
                HookRunCallbacks {
                    on_started: Some(&mut on_started),
                    on_completed: Some(&mut on_completed),
                },
                cancel,
            )
            .await
        };
        for s in &up_started {
            processor.on_hook_started(s);
        }
        for s in &up_completed {
            processor.on_hook_completed(s);
            persist_exec_hook_summary(db, workspace, &self.common.session_id, s);
        }
        if up_out.should_block {
            return Err(up_out
                .block_reason
                .unwrap_or_else(|| "UserPromptSubmit hook blocked prompt".into()));
        }
        for c in up_out.additional_contexts {
            context.insert_hook_context_before_last_user(wrap_hook_context(
                "UserPromptSubmit",
                &c.text,
            ));
        }
        Ok(())
    }

    /// 异步执行 `agent_loop` 请求的 `RunHook`，通过 `ExecLoopEvent` 通知输出层并落库。
    pub(crate) fn spawn_loop_hook(
        &self,
        request: HookDispatchRequest,
        reply: oneshot::Sender<HookDispatchResponse>,
        sender: mpsc::UnboundedSender<ExecLoopEvent>,
        cancel: watch::Receiver<bool>,
        subagent_identity: Option<(String, String)>,
    ) {
        if self.engine.is_empty() {
            let _ = reply.send(HookDispatchResponse::default());
            return;
        }
        let engine = self.engine.clone();
        let mut common = self.common.clone();
        if let Some((agent_id, agent_type)) = subagent_identity {
            common.session_id = agent_id.clone();
            common.agent_id = Some(agent_id);
            common.agent_type = Some(agent_type);
        }
        let dispatch_ctx = engine.dispatch_context(
            &common,
            self.default_model.clone(),
            self.mcp_executor.clone(),
        );
        let uncancellable = matches!(
            request,
            HookDispatchRequest::Interrupt | HookDispatchRequest::PostModelRequest { .. }
        );
        let (_tx, uncancel_rx) = watch::channel(false);
        let effective_cancel = if uncancellable { uncancel_rx } else { cancel };

        tokio::spawn(async move {
            let _keep_tx = _tx;
            let session_for_db = common.session_id.clone();
            let mut on_started = |summary: &HookRunSummary| {
                let _ = sender.send(ExecLoopEvent::HookStarted {
                    summary: summary.clone(),
                });
            };
            let mut on_completed = |summary: &HookRunSummary| {
                let _ = sender.send(ExecLoopEvent::HookCompleted {
                    session_id: session_for_db.clone(),
                    summary: summary.clone(),
                });
            };
            let callbacks = HookRunCallbacks {
                on_started: Some(&mut on_started),
                on_completed: Some(&mut on_completed),
            };
            let (_summaries, resp) = engine
                .dispatch_loop_hook(&dispatch_ctx, &common, request, callbacks, effective_cancel)
                .await;
            let _ = reply.send(resp);
        });
    }

    pub(crate) fn drain_async_completions(
        &mut self,
        db: &Database,
        workspace: &Path,
        processor: &mut dyn ExecEventProcessor,
    ) {
        while let Ok(completion) = self.async_rx.try_recv() {
            processor.on_hook_completed(&completion.summary);
            persist_exec_hook_summary(db, workspace, &completion.session_id, &completion.summary);
            self.pending_async_contexts.extend(completion.contexts);
        }
    }

    pub(crate) fn take_async_contexts(&mut self) -> Vec<HookContextPayload> {
        std::mem::take(&mut self.pending_async_contexts)
    }

    pub(crate) async fn finish(
        &mut self,
        db: &Database,
        workspace: &Path,
        processor: &mut dyn ExecEventProcessor,
    ) {
        self.drain_async_completions(db, workspace, processor);
        if !self.engine.is_empty() {
            let dispatch_ctx = self.engine.dispatch_context(
                &self.common,
                self.default_model.clone(),
                self.mcp_executor.clone(),
            );
            let mut started = Vec::new();
            let mut completed = Vec::new();
            let _ = tokio::time::timeout(Duration::from_secs(3), async {
                let mut on_started = |s: &HookRunSummary| started.push(s.clone());
                let mut on_completed = |s: &HookRunSummary| completed.push(s.clone());
                crate::chat::hooks::events::session::run_session_end(
                    &dispatch_ctx,
                    self.engine.handlers(),
                    &self.common,
                    "exit",
                    HookRunCallbacks {
                        on_started: Some(&mut on_started),
                        on_completed: Some(&mut on_completed),
                    },
                )
                .await
            })
            .await;
            for s in &started {
                processor.on_hook_started(s);
            }
            for s in &completed {
                processor.on_hook_completed(s);
                persist_exec_hook_summary(db, workspace, &self.common.session_id, s);
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(1), self.engine.shutdown()).await;
    }
}

pub(crate) fn persist_exec_hook_summary(
    db: &Database,
    workspace: &Path,
    session_id: &str,
    summary: &HookRunSummary,
) {
    let injected = summary.merged_context();
    let visible = summary.should_show_card();
    if !visible && injected.is_none() {
        return;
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
    if let Err(error) = db.insert_hook_event(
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
            message_id: None,
            step_position: None,
            detail_json,
        },
    ) {
        tracing::warn!(target: "lx::exec", %error, "failed to persist exec hook event");
    }
}

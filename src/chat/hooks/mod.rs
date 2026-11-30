//! Hook 运行时引擎对外门面：装配异步池/执行器，分派全部 14 个生命周期事件。

pub mod command_runner;
pub mod dispatcher;
pub mod events;
pub mod llm_runner;
pub mod matcher;
pub mod mcp_runner;
pub mod output_parser;
pub mod output_spill;
pub mod protocol;
pub mod types;

pub use dispatcher::{AsyncHookPool, ConfiguredRuntimeHandler, DispatchContext, HookRunCallbacks};
pub use events::stop::MAX_CONSECUTIVE_STOP_BLOCKS;
pub use llm_runner::{
    DefaultHookLlmRunner, HookLlmKind, HookLlmRequest, HookLlmRunner, HookModelResolver,
    HookModelTarget,
};
pub use matcher::{HookMatcher, is_exact_tool_pattern, tool_matcher_candidates};
pub use mcp_runner::{HookMcpExecutor, McpManagerHookExecutor};
pub use output_spill::HookOutputSpiller;
pub use types::{
    AsyncHookCompletion, HandlerRunResult, HookContextCommon, HookContextPayload,
    HookDispatchRequest, HookDispatchResponse, HookExecutionMode, HookHandlerType, HookOutputEntry,
    HookOutputEntryKind, HookPermissionDecision, HookRunStatus, HookRunSummary, HookScope,
    LlmHookVerdict, permission_mode_str,
};

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::{mpsc, watch};

use crate::config::hooks::DiscoveryReport;

/// 会话/工作区级 Hook 运行时引擎。
#[derive(Clone)]
pub struct HooksEngine {
    pub repo_root: Option<PathBuf>,
    pub report: DiscoveryReport,
    handlers: Arc<Vec<ConfiguredRuntimeHandler>>,
    async_pool: AsyncHookPool,
    mcp_executor: Option<Arc<dyn HookMcpExecutor>>,
    llm_runner: Arc<dyn HookLlmRunner>,
}

impl std::fmt::Debug for HooksEngine {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HooksEngine")
            .field("repo_root", &self.repo_root)
            .field("handlers_len", &self.handlers.len())
            .finish_non_exhaustive()
    }
}

impl HooksEngine {
    /// 基于发现报告构建引擎实例（同时返回异步 Hook 完成后投递通道）。
    pub fn new(
        report: DiscoveryReport,
        mcp_executor: Option<Arc<dyn HookMcpExecutor>>,
        llm_runner: Arc<dyn HookLlmRunner>,
    ) -> (Self, mpsc::UnboundedReceiver<AsyncHookCompletion>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let handlers = compile_handlers(&report);
        let engine = Self {
            repo_root: report.repo_root.clone(),
            report,
            handlers: Arc::new(handlers),
            async_pool: AsyncHookPool::new(tx),
            mcp_executor,
            llm_runner,
        };
        (engine, rx)
    }

    /// 用已有异步通道构建引擎（适合热重载新发现报告后共享同一投递队列）。
    pub fn with_async_pool(
        report: DiscoveryReport,
        async_pool: AsyncHookPool,
        mcp_executor: Option<Arc<dyn HookMcpExecutor>>,
        llm_runner: Arc<dyn HookLlmRunner>,
    ) -> Self {
        let handlers = compile_handlers(&report);
        Self {
            repo_root: report.repo_root.clone(),
            report,
            handlers: Arc::new(handlers),
            async_pool,
            mcp_executor,
            llm_runner,
        }
    }

    /// 供不关注异步通道与外部执行器的轻量/测试场景使用。
    pub fn from_report(report: DiscoveryReport) -> Self {
        let (engine, _rx) = Self::new(report, None, Arc::new(DefaultHookLlmRunner::default()));
        engine
    }

    /// 共享当前异步池并以新的配置报告替换处理器列表。
    pub fn reloaded(&self, report: DiscoveryReport) -> Self {
        Self::with_async_pool(
            report,
            self.async_pool.clone(),
            self.mcp_executor.clone(),
            Arc::clone(&self.llm_runner),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }

    pub fn handlers(&self) -> &[ConfiguredRuntimeHandler] {
        &self.handlers
    }

    pub fn async_pool(&self) -> &AsyncHookPool {
        &self.async_pool
    }

    /// 构造本次事件调度的上下文快照。
    pub fn dispatch_context(
        &self,
        common: &HookContextCommon,
        default_model: Option<HookModelTarget>,
        mcp_override: Option<Arc<dyn HookMcpExecutor>>,
    ) -> DispatchContext {
        DispatchContext {
            session_id: common.session_id.clone(),
            turn_id: common.turn_id.clone(),
            cwd: common.cwd.clone(),
            default_model,
            spiller: HookOutputSpiller::new(&common.session_id),
            mcp_executor: mcp_override.or_else(|| self.mcp_executor.clone()),
            llm_runner: Arc::clone(&self.llm_runner),
            async_pool: self.async_pool.clone(),
        }
    }

    /// 测试或自定义临时目录用的调度上下文。
    pub fn dispatch_context_with_spill_dir(
        &self,
        common: &HookContextCommon,
        default_model: Option<HookModelTarget>,
        spill_dir: PathBuf,
    ) -> DispatchContext {
        DispatchContext {
            session_id: common.session_id.clone(),
            turn_id: common.turn_id.clone(),
            cwd: common.cwd.clone(),
            default_model,
            spiller: HookOutputSpiller::in_base_dir(spill_dir, &common.session_id),
            mcp_executor: self.mcp_executor.clone(),
            llm_runner: Arc::clone(&self.llm_runner),
            async_pool: self.async_pool.clone(),
        }
    }

    /// 统一分派 `agent_loop` 请求的 9 类轮次内事件。
    pub async fn dispatch_loop_hook(
        &self,
        ctx: &DispatchContext,
        common: &HookContextCommon,
        request: HookDispatchRequest,
        callbacks: HookRunCallbacks<'_>,
        cancel: watch::Receiver<bool>,
    ) -> (Vec<HookRunSummary>, HookDispatchResponse) {
        match request {
            HookDispatchRequest::PreToolUse {
                tool_name,
                tool_input,
                tool_use_id,
            } => {
                let out = events::tool::run_pre_tool_use(
                    ctx,
                    &self.handlers,
                    common,
                    &tool_name,
                    &tool_input,
                    &tool_use_id,
                    callbacks,
                    cancel,
                )
                .await;
                (
                    out.summaries,
                    HookDispatchResponse {
                        should_block: out.should_block,
                        block_reason: out.block_reason,
                        updated_input: out.updated_input,
                        additional_contexts: out.additional_contexts,
                        ..HookDispatchResponse::default()
                    },
                )
            }
            HookDispatchRequest::PermissionRequest {
                tool_name,
                tool_input,
                tool_use_id: _,
            } => {
                let out = events::tool::run_permission_request(
                    ctx,
                    &self.handlers,
                    common,
                    &tool_name,
                    &tool_input,
                    callbacks,
                    cancel,
                )
                .await;
                (
                    out.summaries,
                    HookDispatchResponse {
                        permission_decision: out.decision,
                        ..HookDispatchResponse::default()
                    },
                )
            }
            HookDispatchRequest::PostToolUse {
                tool_name,
                tool_input,
                tool_response,
                tool_use_id,
            } => {
                let out = events::tool::run_post_tool_use(
                    ctx,
                    &self.handlers,
                    common,
                    &tool_name,
                    &tool_input,
                    &tool_response,
                    &tool_use_id,
                    callbacks,
                    cancel,
                )
                .await;
                (
                    out.summaries,
                    HookDispatchResponse {
                        should_stop: out.should_stop,
                        stop_reason: out.stop_reason,
                        feedback_message: out.feedback_message,
                        additional_contexts: out.additional_contexts,
                        ..HookDispatchResponse::default()
                    },
                )
            }
            HookDispatchRequest::PreCompact { trigger } => {
                let out = events::compact::run_pre_compact(
                    ctx,
                    &self.handlers,
                    common,
                    &trigger,
                    callbacks,
                    cancel,
                )
                .await;
                (
                    out.summaries,
                    HookDispatchResponse {
                        should_stop: out.should_stop,
                        stop_reason: out.stop_reason,
                        ..HookDispatchResponse::default()
                    },
                )
            }
            HookDispatchRequest::PostCompact {
                trigger,
                summary_chars,
            } => {
                let out = events::compact::run_post_compact(
                    ctx,
                    &self.handlers,
                    common,
                    &trigger,
                    summary_chars,
                    callbacks,
                    cancel,
                )
                .await;
                (out.summaries, HookDispatchResponse::default())
            }
            HookDispatchRequest::Stop {
                stop_hook_active,
                last_assistant_message,
                is_subagent,
            } => {
                let out = events::stop::run_stop(
                    ctx,
                    &self.handlers,
                    common,
                    stop_hook_active,
                    last_assistant_message.as_deref(),
                    is_subagent,
                    callbacks,
                    cancel,
                )
                .await;
                (
                    out.summaries,
                    HookDispatchResponse {
                        should_stop: out.should_stop,
                        stop_reason: out.stop_reason,
                        should_block: out.should_block,
                        continuation_prompt: out.continuation_prompt,
                        ..HookDispatchResponse::default()
                    },
                )
            }
            HookDispatchRequest::Interrupt => {
                let out = events::stop::run_interrupt(ctx, &self.handlers, common, callbacks).await;
                (out.summaries, HookDispatchResponse::default())
            }
            HookDispatchRequest::PreModelRequest {
                request_id,
                attempt_number,
                kind,
            } => {
                let out = events::model_request::run_pre_model_request(
                    ctx,
                    &self.handlers,
                    common,
                    &request_id,
                    attempt_number,
                    &kind,
                    callbacks,
                    cancel,
                )
                .await;
                (
                    out.summaries,
                    HookDispatchResponse {
                        should_stop: out.should_stop,
                        stop_reason: out.stop_reason,
                        ..HookDispatchResponse::default()
                    },
                )
            }
            HookDispatchRequest::PostModelRequest {
                request_id,
                attempt_number,
                kind,
                status,
                error,
                input_tokens,
                output_tokens,
            } => {
                let out = events::model_request::run_post_model_request(
                    ctx,
                    &self.handlers,
                    common,
                    &request_id,
                    attempt_number,
                    &kind,
                    &status,
                    error.as_deref(),
                    input_tokens,
                    output_tokens,
                    callbacks,
                )
                .await;
                (out.summaries, HookDispatchResponse::default())
            }
        }
    }

    pub async fn shutdown(&self) {
        self.async_pool.shutdown().await;
    }
}

fn compile_handlers(report: &DiscoveryReport) -> Vec<ConfiguredRuntimeHandler> {
    report
        .handlers
        .iter()
        .cloned()
        .filter_map(ConfiguredRuntimeHandler::from_discovered)
        .collect()
}

/// 测试辅助：为单条路径快速构建引擎，不依赖全局目录。
#[allow(dead_code)]
fn _path_unused(_: &Path) {}

#[cfg(test)]
mod tests;

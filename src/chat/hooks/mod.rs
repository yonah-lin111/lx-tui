//! Agent 运行时 Hook 引擎：配置匹配、协议编解码、四种执行器与并发调度。

pub mod command_runner;
pub mod llm_runner;
pub mod matcher;
pub mod mcp_runner;
pub mod output_parser;
pub mod output_spill;
pub mod protocol;
pub mod types;

pub use llm_runner::{
    DefaultHookLlmRunner, HookLlmKind, HookLlmRequest, HookLlmRunner, HookModelResolver,
    HookModelTarget,
};
pub use matcher::{HookMatcher, tool_matcher_candidates};
pub use mcp_runner::{HookMcpExecutor, McpManagerHookExecutor};
pub use output_spill::HookOutputSpiller;
pub use types::{
    AsyncHookCompletion, HandlerRunResult, HookContextCommon, HookContextPayload,
    HookDispatchRequest, HookDispatchResponse, HookExecutionMode, HookHandlerType, HookOutputEntry,
    HookOutputEntryKind, HookPermissionDecision, HookRunStatus, HookRunSummary, HookScope,
    LlmHookVerdict, permission_mode_str,
};

use std::path::PathBuf;

use crate::config::hooks::DiscoveryReport;

/// 会话/工作区级 Hook 运行时引擎骨架（完整调度与执行器在后续模块装配）。
#[derive(Debug, Clone)]
pub struct HooksEngine {
    pub repo_root: Option<PathBuf>,
    pub report: DiscoveryReport,
}

impl HooksEngine {
    /// 基于发现报告构建引擎实例。
    pub fn from_report(report: DiscoveryReport) -> Self {
        Self {
            repo_root: report.repo_root.clone(),
            report,
        }
    }
}

#[cfg(test)]
mod tests;

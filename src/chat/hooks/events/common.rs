//! 14 个 Hook 事件的通用结果折叠 helper。

use crate::chat::hooks::dispatcher::{ConfiguredRuntimeHandler, ParsedHandler};
use crate::chat::hooks::output_spill::HookOutputSpiller;
use crate::chat::hooks::types::{
    HandlerRunResult, HookContextPayload, HookOutputEntry, HookOutputEntryKind, HookRunStatus,
    HookRunSummary,
};
use crate::config::hooks::{HookEventName, HookFailurePolicy};

/// 带配额信息的待落盘上下文条目。
#[derive(Debug, Clone)]
pub struct PendingContext {
    pub event_name: HookEventName,
    pub text: String,
    pub limit: Option<usize>,
}

/// 对 `additionalContext` 切片执行超长落盘并转换为模型可消费条目。
pub async fn spill_pending_contexts(
    spiller: &HookOutputSpiller,
    items: Vec<PendingContext>,
) -> Vec<HookContextPayload> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let text = spiller.maybe_spill_with_limit(item.text, item.limit).await;
        if !text.trim().is_empty() {
            out.push(HookContextPayload {
                event_name: item.event_name,
                text,
            });
        }
    }
    out
}

/// 将 `HandlerRunResult` 里的非正常退出（spawn 失败 / 超时 / 非零退出 / exit 2）归类。
pub enum RawOutcome {
    /// exit 0 且无运行时错误，携带 stdout 与可选 LLM verdict。
    Success,
    /// exit 2 且 stderr 非空（仅支持 exit 2 阻断的事件会进入此处）。
    Exit2Block { reason: String },
    /// 运行时失败或非预期非零退出。
    Failed { message: String },
}

pub fn classify_raw_result(result: &HandlerRunResult, supports_exit2_block: bool) -> RawOutcome {
    if let Some(err) = &result.error {
        return RawOutcome::Failed {
            message: err.clone(),
        };
    }
    if result.llm_verdict.is_some() {
        return RawOutcome::Success;
    }
    match result.exit_code {
        Some(0) => RawOutcome::Success,
        Some(2) if supports_exit2_block => {
            let trimmed = result.stderr.trim();
            if trimmed.is_empty() {
                RawOutcome::Failed {
                    message: "hook exited with code 2 but did not write a reason to stderr"
                        .to_string(),
                }
            } else {
                RawOutcome::Exit2Block {
                    reason: trimmed.to_string(),
                }
            }
        }
        Some(code) => {
            let trimmed = result.stderr.trim();
            let message = if trimmed.is_empty() {
                format!("hook exited with code {code}")
            } else {
                trimmed.to_string()
            };
            RawOutcome::Failed { message }
        }
        None => {
            let trimmed = result.stderr.trim();
            let message = if trimmed.is_empty() {
                "hook terminated without exit code".to_string()
            } else {
                trimmed.to_string()
            };
            RawOutcome::Failed { message }
        }
    }
}

/// 当同步 Hook 失败且配置了 `onFailure: "block"` 时，将其折算为阻断信息。
pub fn failure_blocks(handler: &ConfiguredRuntimeHandler) -> bool {
    !handler.hook.spec.is_async()
        && handler.hook.on_failure == HookFailurePolicy::Block
        && handler.hook.event_name.supports_blocking()
}

pub fn make_parsed<T>(
    handler: &ConfiguredRuntimeHandler,
    run_id: String,
    duration_ms: u64,
    status: HookRunStatus,
    entries: Vec<HookOutputEntry>,
    data: T,
) -> ParsedHandler<T> {
    let mut summary = super::super::dispatcher::running_summary(handler, run_id);
    summary.duration_ms = duration_ms;
    summary.status = status;
    summary.entries = entries;
    ParsedHandler {
        summary,
        data,
        completion_order: 0,
    }
}

pub fn push_system_message(entries: &mut Vec<HookOutputEntry>, system_message: Option<String>) {
    if let Some(msg) = system_message
        && !msg.trim().is_empty()
    {
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Warning,
            text: msg.trim().to_string(),
        });
    }
}

pub fn push_context_entry(
    entries: &mut Vec<HookOutputEntry>,
    contexts: &mut Vec<PendingContext>,
    event_name: HookEventName,
    limit: Option<usize>,
    text: Option<String>,
) {
    if let Some(text) = text
        && !text.trim().is_empty()
    {
        let trimmed = text.trim().to_string();
        entries.push(HookOutputEntry {
            kind: HookOutputEntryKind::Context,
            text: trimmed.clone(),
        });
        contexts.push(PendingContext {
            event_name,
            text: trimmed,
            limit,
        });
    }
}

pub fn collect_summaries<T>(results: Vec<ParsedHandler<T>>) -> Vec<HookRunSummary> {
    results.into_iter().map(|item| item.summary).collect()
}

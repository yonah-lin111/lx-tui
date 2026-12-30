//! 将单次模型响应的工具流增量收敛为待调度调用（含畸形参数安全降级）。

use crate::chat::events::ChatDelta;
use crate::chat::tools;
use crate::chat::transport::tools::{
    TOOL_INPUT_TRUNCATED_CODE, TOOL_PROTOCOL_ERROR_CODE, normalize_tool_arguments,
};

use super::ReadyToolCall;

/// 单步内的一条待结算调用：参数协议已闭合。
///
/// 若参数 JSON 仍为畸形或非对象，`call.arguments_json` 会被规范化为安全空对象 `"{}"`
/// （避免污染 DB 与后续上下文回放），同时在 `malformed_error` 中记录简洁英文报错，
/// 由编排层绕过 `ToolExecutor` 直接走 `BeginTool -> FinishTool(Failed)` 回传给模型自纠。
pub(super) struct StepCall {
    pub(super) call: ReadyToolCall,
    pub(super) malformed_error: Option<String>,
}

impl StepCall {
    /// 参数合法且属于内置只读白名单时才允许进入并发读批次。
    pub(super) fn can_parallel(&self) -> bool {
        self.malformed_error.is_none() && tools::is_parallel_safe(&self.call.name)
    }

    /// 将协议层已确认的单个工具调用转为 `StepCall`（复用 `normalize_tool_arguments` 与 `malformed_error` 降级）。
    pub(super) fn from_confirmed(confirmed: crate::chat::transport::ConfirmedToolCall) -> Self {
        match normalize_tool_arguments(&confirmed.arguments_json) {
            Ok(normalized) => Self {
                call: ReadyToolCall {
                    call_id: confirmed.call_id,
                    name: confirmed.name,
                    arguments_json: normalized,
                    ordinal: confirmed.ordinal,
                    provider_metadata_json: confirmed.provider_metadata_json,
                },
                malformed_error: None,
            },
            Err(parse_err) => {
                let error = format!(
                    "Malformed JSON in tool arguments for `{}`: {parse_err}. Resend a valid JSON object matching the tool schema.",
                    confirmed.name
                );
                Self {
                    call: ReadyToolCall {
                        call_id: confirmed.call_id,
                        name: confirmed.name,
                        arguments_json: "{}".to_string(),
                        ordinal: confirmed.ordinal,
                        provider_metadata_json: confirmed.provider_metadata_json,
                    },
                    malformed_error: Some(error),
                }
            }
        }
    }
}

/// 把一次响应的全部工具输入聚合成待结算调用（按 ordinal 排序）。
///
/// 任一调用未闭合（`TOOL_INPUT_TRUNCATED_CODE`）或同响应内 call ID 重复/孤儿事件
/// （`TOOL_PROTOCOL_ERROR_CODE`）仍立即返回协议级错误；协议已闭合但参数 JSON 畸形
/// 或因输出上限截断（`truncated == true`）的调用会安全降级为带 `malformed_error` 的 [`StepCall`]。
pub(super) fn ready_calls(deltas: &[ChatDelta], truncated: bool) -> Result<Vec<StepCall>, String> {
    struct Open {
        ordinal: usize,
        call_id: String,
        name: String,
        arguments: String,
    }
    let mut open: Vec<Open> = Vec::new();
    let mut ready: Vec<StepCall> = Vec::new();
    for delta in deltas {
        match delta {
            ChatDelta::ToolInputStarted {
                call_id,
                name,
                ordinal,
            } => {
                let duplicated = open.iter().any(|call| call.call_id == *call_id)
                    || ready.iter().any(|item| item.call.call_id == *call_id);
                if duplicated {
                    return Err(TOOL_PROTOCOL_ERROR_CODE.to_string());
                }
                open.push(Open {
                    ordinal: *ordinal,
                    call_id: call_id.clone(),
                    name: name.clone(),
                    arguments: String::new(),
                });
            }
            ChatDelta::ToolInputDelta { call_id, chunk } => {
                let Some(call) = open.iter_mut().find(|call| call.call_id == *call_id) else {
                    return Err(TOOL_PROTOCOL_ERROR_CODE.to_string());
                };
                call.arguments.push_str(chunk);
            }
            ChatDelta::ToolInputEnded {
                call_id,
                arguments_json,
                provider_metadata_json,
            } => {
                let Some(index) = open.iter().position(|call| call.call_id == *call_id) else {
                    return Err(TOOL_PROTOCOL_ERROR_CODE.to_string());
                };
                let call = open.remove(index);
                if truncated {
                    let error = format!(
                        "Tool call `{}` was truncated because the response hit the output token limit. Split or shorten the tool arguments and resend a valid JSON object.",
                        call.name
                    );
                    ready.push(StepCall {
                        call: ReadyToolCall {
                            call_id: call.call_id,
                            name: call.name,
                            arguments_json: "{}".to_string(),
                            ordinal: call.ordinal,
                            provider_metadata_json: provider_metadata_json.clone(),
                        },
                        malformed_error: Some(error),
                    });
                    continue;
                }
                // 以 `ToolInputEnded` 携带的完整串为权威值（跨帧缓冲只用于展示）。
                let raw_arguments = if arguments_json.is_empty() {
                    call.arguments
                } else {
                    arguments_json.clone()
                };
                match normalize_tool_arguments(&raw_arguments) {
                    Ok(normalized) => ready.push(StepCall {
                        call: ReadyToolCall {
                            call_id: call.call_id,
                            name: call.name,
                            arguments_json: normalized,
                            ordinal: call.ordinal,
                            provider_metadata_json: provider_metadata_json.clone(),
                        },
                        malformed_error: None,
                    }),
                    Err(parse_err) => {
                        let error = format!(
                            "Malformed JSON in tool arguments for `{}`: {parse_err}. Resend a valid JSON object matching the tool schema.",
                            call.name
                        );
                        ready.push(StepCall {
                            call: ReadyToolCall {
                                call_id: call.call_id,
                                name: call.name,
                                arguments_json: "{}".to_string(),
                                ordinal: call.ordinal,
                                provider_metadata_json: provider_metadata_json.clone(),
                            },
                            malformed_error: Some(error),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    if !open.is_empty() {
        return Err(TOOL_INPUT_TRUNCATED_CODE.to_string());
    }
    ready.sort_by_key(|item| item.call.ordinal);
    Ok(ready)
}

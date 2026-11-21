//! OpenClaw 领域事件模型、RPC 回执类型与服务端推送帧归一化解析。

use serde_json::Value;

use crate::openclaw::protocol::{
    GatewayPolicy, OpenClawAgentInfo, OpenClawApprovalRequest, OpenClawConnStatus, OpenClawCronJob,
    OpenClawCronRunRow, OpenClawHistoryPage, OpenClawMcpServerInfo, OpenClawModelInfo,
    OpenClawQuestionRequest, OpenClawSessionRow, OpenClawSkillInfo, OpenClawTaskRow, OpenClawUsage,
    extract_text_from_value, first_bool, first_i64, first_raw_str, first_str, first_u64,
    parse_approval_request, parse_plan_steps, parse_question_request, parse_session_row,
    parse_task_row, parse_usage,
};

/// 工具调用生命周期阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolPhase {
    Start,
    Update,
    Result,
    Error,
}

/// 单轮对话终态分类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatTerminalOutcome {
    Final,
    Aborted,
    Error {
        message: String,
        kind: Option<String>,
    },
}

/// 显式 RPC 调用结果回投。
#[derive(Debug, Clone)]
pub enum OpenClawRpcResult {
    SessionCreated {
        pane: Option<crate::tiling::PaneId>,
        key: String,
        session: Option<OpenClawSessionRow>,
        attempt_id: u64,
    },
    SessionsListed {
        pane: Option<crate::tiling::PaneId>,
        sessions: Vec<OpenClawSessionRow>,
    },
    HistoryLoaded {
        pane: Option<crate::tiling::PaneId>,
        silent: bool,
        page: OpenClawHistoryPage,
    },
    SessionPatched {
        key: String,
        label: Option<String>,
        model: Option<String>,
    },
    SessionDeleted {
        key: String,
    },
    SessionReset {
        key: String,
    },
    SessionCompacted {
        key: String,
    },
    SessionRewound {
        key: String,
        entry_id: String,
    },
    SessionForked {
        pane: Option<crate::tiling::PaneId>,
        source_key: String,
        new_key: String,
    },
    SendAccepted {
        session_key: String,
        run_id: Option<String>,
    },
    Aborted {
        session_key: String,
        run_id: Option<String>,
    },
    TasksLoaded {
        tasks: Vec<OpenClawTaskRow>,
    },
    CronJobsLoaded {
        jobs: Vec<OpenClawCronJob>,
    },
    CronRunsLoaded {
        job_id: String,
        runs: Vec<OpenClawCronRunRow>,
    },
    TaskMutated {
        task_id: String,
        action: String,
    },
    CronMutated {
        job_id: String,
        action: String,
    },
    ApprovalResolved {
        id: String,
    },
    QuestionResolved {
        id: String,
    },
    RpcFailed {
        pane: Option<crate::tiling::PaneId>,
        op: String,
        session_key: Option<String>,
        attempt_id: Option<u64>,
        message: String,
    },
}

/// 归一化后的 OpenClaw 领域事件（由 WS 后台任务投递至主事件循环）。
#[derive(Debug, Clone)]
pub enum OpenClawEvent {
    ConnectionChanged {
        status: OpenClawConnStatus,
        server_version: Option<String>,
        policy: GatewayPolicy,
    },
    /// 握手成功后 Gateway 颁发的新设备令牌，供上层持久化写回对应主机配置。
    DeviceTokenIssued {
        device_token: String,
    },
    CatalogLoaded {
        agents: Vec<OpenClawAgentInfo>,
        models: Vec<OpenClawModelInfo>,
        sessions: Vec<OpenClawSessionRow>,
        tasks: Vec<OpenClawTaskRow>,
        cron_jobs: Vec<OpenClawCronJob>,
    },
    SkillsLoaded {
        agent_id: String,
        skills: Vec<OpenClawSkillInfo>,
    },
    McpServersLoaded {
        agent_id: Option<String>,
        from_config: bool,
        servers: Vec<OpenClawMcpServerInfo>,
    },
    /// 流式正文（仅来自 Gateway `chat` 事件，避免与 `agent.assistant` 双重累积）。
    ChatDelta {
        session_key: String,
        run_id: String,
        seq: u64,
        delta_text: String,
        replace: bool,
        phase_status: Option<String>,
    },
    ChatTerminal {
        session_key: String,
        run_id: String,
        outcome: ChatTerminalOutcome,
        usage: Option<OpenClawUsage>,
        final_text: Option<String>,
    },
    /// 思考增量（来自 `agent` stream = "thinking" | "reasoning"）。
    ThinkingDelta {
        session_key: String,
        run_id: String,
        delta: String,
        snapshot: Option<String>,
    },
    /// 工具调用过程（来自 `agent` stream = "tool"）。
    ToolEvent {
        session_key: String,
        run_id: String,
        call_id: String,
        name: String,
        phase: ToolPhase,
        args: Option<Value>,
        result_text: Option<String>,
        is_error: bool,
        duration_ms: Option<u64>,
    },
    /// Plan 步骤更新（来自 `agent` stream = "plan"）。
    PlanUpdated {
        session_key: String,
        run_id: String,
        explanation: Option<String>,
        steps: Vec<(String, String)>,
    },
    /// Token 用量增量汇报（来自 `agent` stream = "usage"）。
    UsageUpdated {
        session_key: String,
        run_id: String,
        usage: OpenClawUsage,
    },
    /// 会话索引变更（来自 `sessions.changed`）。
    SessionChanged {
        session_key: String,
        reason: Option<String>,
        row: Option<OpenClawSessionRow>,
        deleted: bool,
    },
    /// 会话操作状态（来自 `session.operation` 或 `agent.compaction`，如 compact start/end）。
    SessionOperation {
        session_key: String,
        operation: String,
        phase: String,
    },
    /// 任意会话收到新持久化消息（来自 `session.message`）。
    SessionMessage {
        session_key: String,
        agent_id: Option<String>,
        role: String,
        preview_text: String,
        message_id: Option<String>,
        sender_is_owner: bool,
    },
    /// 定时任务触发与完成（来自全局 `cron` 广播，含提醒文案 summary）。
    CronEvent {
        job_id: String,
        action: String,
        status: Option<String>,
        summary: Option<String>,
        job_name: Option<String>,
        session_key: Option<String>,
        next_run_at_ms: Option<i64>,
    },
    /// 后台任务实时增删改（来自全局 `task` 广播）。
    TaskEvent {
        action: String,
        task: Option<OpenClawTaskRow>,
        task_id: Option<String>,
    },
    /// 敏感命令执行审批请求（来自 `exec.approval.requested`）。
    ApprovalRequested(OpenClawApprovalRequest),
    ApprovalResolved {
        id: String,
    },
    /// Agent 交互式提问（来自 `question.requested`）。
    QuestionRequested(OpenClawQuestionRequest),
    QuestionResolved {
        id: String,
    },
    /// 显式 RPC 响应回投。
    RpcResult(OpenClawRpcResult),
}

/// 携带来源主机标识的 OpenClaw 领域事件包装（供多主机并行连接池分流）。
#[derive(Debug, Clone)]
pub struct GatewayOpenClawEvent {
    pub gateway_id: String,
    pub event: OpenClawEvent,
}

/// 将 Gateway 下行的 `event` 帧载荷归一化为 `OpenClawEvent`。
///
/// 心跳 `tick` 与 `agent.assistant`（已在 `connect` 声明 `chat-only-assistant-text`）返回 `None`。
pub fn parse_gateway_event(event_name: &str, payload: Option<&Value>) -> Option<OpenClawEvent> {
    let payload = payload?;
    match event_name {
        "chat" => parse_chat_event(payload),
        "agent" => parse_agent_event(payload),
        "sessions.changed" => parse_sessions_changed(payload),
        "session.message" => parse_session_message(payload),
        "session.operation" => parse_session_operation(payload),
        "cron" => parse_cron_event(payload),
        "task" => parse_task_event(payload),
        "exec.approval.requested" => {
            parse_approval_request(payload).map(OpenClawEvent::ApprovalRequested)
        }
        "exec.approval.resolved" => {
            let id = first_str(payload, &["id", "approvalId", "requestId"])?;
            Some(OpenClawEvent::ApprovalResolved { id })
        }
        "question.requested" => {
            parse_question_request(payload).map(OpenClawEvent::QuestionRequested)
        }
        "question.resolved" => {
            let id = first_str(payload, &["id", "questionId", "requestId"])?;
            Some(OpenClawEvent::QuestionResolved { id })
        }
        _ => None,
    }
}

fn parse_chat_event(payload: &Value) -> Option<OpenClawEvent> {
    let session_key = first_str(payload, &["sessionKey", "session_key", "key"])?;
    let run_id = first_str(payload, &["runId", "run_id"]).unwrap_or_default();
    let seq = first_u64(payload, &["seq"]).unwrap_or(0);
    let state = first_str(payload, &["state", "phase", "type"]).unwrap_or_default();
    let usage = payload.get("usage").and_then(parse_usage).or_else(|| {
        payload
            .get("message")
            .and_then(|m| m.get("usage"))
            .and_then(parse_usage)
    });

    match state.as_str() {
        "status" => {
            let phase_status = first_str(payload, &["status", "phase", "message", "text"]);
            Some(OpenClawEvent::ChatDelta {
                session_key,
                run_id,
                seq,
                delta_text: String::new(),
                replace: false,
                phase_status,
            })
        }
        "delta" => {
            let explicit_replace = first_bool(payload, &["replace"]).unwrap_or(false);
            let (delta_text, inferred_replace) = if let Some(d) = first_raw_str(payload, &["delta"])
            {
                (d, explicit_replace)
            } else if let Some(t) = first_raw_str(payload, &["text"]) {
                (t, explicit_replace)
            } else if let Some(msg_text) = payload.get("message").and_then(extract_text_from_value)
            {
                (msg_text, true)
            } else {
                (String::new(), explicit_replace)
            };
            let phase_status = first_str(payload, &["status"]);
            Some(OpenClawEvent::ChatDelta {
                session_key,
                run_id,
                seq,
                delta_text,
                replace: inferred_replace,
                phase_status,
            })
        }
        "replace" => {
            let text = first_raw_str(payload, &["text", "delta"])
                .or_else(|| payload.get("message").and_then(extract_text_from_value))
                .or_else(|| payload.get("content").and_then(extract_text_from_value))
                .unwrap_or_default();
            Some(OpenClawEvent::ChatDelta {
                session_key,
                run_id,
                seq,
                delta_text: text,
                replace: true,
                phase_status: first_str(payload, &["status"]),
            })
        }
        "final" => {
            let final_text = payload
                .get("message")
                .and_then(extract_text_from_value)
                .filter(|s| !s.is_empty())
                .or_else(|| first_raw_str(payload, &["text"]).filter(|s| !s.is_empty()));
            Some(OpenClawEvent::ChatTerminal {
                session_key,
                run_id,
                outcome: ChatTerminalOutcome::Final,
                usage,
                final_text,
            })
        }
        "aborted" => Some(OpenClawEvent::ChatTerminal {
            session_key,
            run_id,
            outcome: ChatTerminalOutcome::Aborted,
            usage,
            final_text: None,
        }),
        "error" => {
            let err_obj = payload.get("error");
            let message = first_str(payload, &["errorMessage", "message"])
                .or_else(|| err_obj.and_then(|e| first_str(e, &["message"])))
                .unwrap_or_else(|| "Gateway chat error".to_string());
            let kind = first_str(payload, &["errorKind", "kind"])
                .or_else(|| err_obj.and_then(|e| first_str(e, &["code", "kind"])));
            Some(OpenClawEvent::ChatTerminal {
                session_key,
                run_id,
                outcome: ChatTerminalOutcome::Error { message, kind },
                usage,
                final_text: None,
            })
        }
        _ => None,
    }
}

fn parse_agent_event(payload: &Value) -> Option<OpenClawEvent> {
    let stream = first_str(payload, &["stream", "kind"])?;
    // 禁止消费 agent.assistant，防止与 chat.delta 重复累加正文
    if stream == "assistant" {
        return None;
    }

    let session_key = first_str(payload, &["sessionKey", "session_key"]).or_else(|| {
        payload
            .get("data")
            .and_then(|d| first_str(d, &["sessionKey", "session_key"]))
    })?;
    let run_id = first_str(payload, &["runId", "run_id"])
        .or_else(|| {
            payload
                .get("data")
                .and_then(|d| first_str(d, &["runId", "run_id"]))
        })
        .unwrap_or_default();
    let seq = first_u64(payload, &["seq"]).unwrap_or(0);
    let data = payload.get("data").unwrap_or(payload);

    match stream.as_str() {
        "thinking" | "reasoning" => {
            let delta = first_raw_str(data, &["delta", "text", "thinking"]).unwrap_or_default();
            let snapshot = first_raw_str(data, &["snapshot", "fullText"]);
            if delta.is_empty() && snapshot.is_none() {
                return None;
            }
            Some(OpenClawEvent::ThinkingDelta {
                session_key,
                run_id,
                delta,
                snapshot,
            })
        }
        "tool" => parse_agent_tool(session_key, run_id, data),
        "plan" => {
            let explanation = first_str(data, &["explanation", "summary"]);
            let steps = data.get("steps").map(parse_plan_steps).unwrap_or_default();
            Some(OpenClawEvent::PlanUpdated {
                session_key,
                run_id,
                explanation,
                steps,
            })
        }
        "usage" => {
            let usage = data
                .get("usage")
                .and_then(parse_usage)
                .or_else(|| parse_usage(data))?;
            Some(OpenClawEvent::UsageUpdated {
                session_key,
                run_id,
                usage,
            })
        }
        "compaction" => {
            let phase = first_str(data, &["phase", "status"]).unwrap_or_else(|| "start".into());
            Some(OpenClawEvent::SessionOperation {
                session_key,
                operation: "compact".to_string(),
                phase,
            })
        }
        "lifecycle" => {
            let phase = first_str(data, &["phase", "status"]).unwrap_or_default();
            if phase == "error" {
                let message = first_str(data, &["error", "message"])
                    .unwrap_or_else(|| "Agent lifecycle error".to_string());
                return Some(OpenClawEvent::ChatTerminal {
                    session_key,
                    run_id,
                    outcome: ChatTerminalOutcome::Error {
                        message,
                        kind: Some("lifecycle".to_string()),
                    },
                    usage: None,
                    final_text: None,
                });
            }
            if phase == "end" || phase.is_empty() {
                return None;
            }
            let status_label =
                first_str(data, &["statusText", "label", "message"]).unwrap_or_else(|| match phase
                    .as_str()
                {
                    "start" | "started" => "Starting model...".to_string(),
                    "preparing" => "Preparing workspace...".to_string(),
                    other => other.to_string(),
                });
            Some(OpenClawEvent::ChatDelta {
                session_key,
                run_id,
                seq,
                delta_text: String::new(),
                replace: false,
                phase_status: Some(status_label),
            })
        }
        "error" => {
            let message = first_str(data, &["message", "error", "errorMessage"])
                .unwrap_or_else(|| "Agent execution error".to_string());
            let kind = first_str(data, &["kind", "code"]);
            Some(OpenClawEvent::ChatTerminal {
                session_key,
                run_id,
                outcome: ChatTerminalOutcome::Error { message, kind },
                usage: None,
                final_text: None,
            })
        }
        _ => None,
    }
}

fn parse_agent_tool(session_key: String, run_id: String, data: &Value) -> Option<OpenClawEvent> {
    let call_id = first_str(data, &["toolCallId", "callId", "id"])?;
    let name = first_str(data, &["name", "toolName"]).unwrap_or_else(|| "tool".to_string());
    let raw_phase = first_str(data, &["phase", "status", "state"]).unwrap_or_default();
    let is_error_flag = first_bool(data, &["isError", "is_error"]).unwrap_or(false);

    let phase = match raw_phase.to_ascii_lowercase().as_str() {
        "start" | "started" | "running" | "call" => ToolPhase::Start,
        "update" | "progress" | "partial" => ToolPhase::Update,
        "error" | "failed" => ToolPhase::Error,
        "result" | "end" | "done" | "completed" | "success" => {
            if is_error_flag {
                ToolPhase::Error
            } else {
                ToolPhase::Result
            }
        }
        _ => {
            if is_error_flag {
                ToolPhase::Error
            } else {
                ToolPhase::Update
            }
        }
    };
    let is_error = is_error_flag || phase == ToolPhase::Error;
    let args = data
        .get("args")
        .or_else(|| data.get("arguments"))
        .or_else(|| data.get("input"))
        .cloned();
    let result_text = data
        .get("result")
        .or_else(|| data.get("output"))
        .or_else(|| data.get("error"))
        .or_else(|| data.get("text"))
        .and_then(|v| extract_text_from_value(v).or_else(|| serde_json::to_string(v).ok()));
    let duration_ms = first_u64(data, &["durationMs", "duration_ms"]);

    Some(OpenClawEvent::ToolEvent {
        session_key,
        run_id,
        call_id,
        name,
        phase,
        args,
        result_text,
        is_error,
        duration_ms,
    })
}

fn parse_sessions_changed(payload: &Value) -> Option<OpenClawEvent> {
    let session_obj = payload.get("session").unwrap_or(payload);
    let session_key = first_str(payload, &["sessionKey", "key"])
        .or_else(|| first_str(session_obj, &["key", "sessionKey"]))?;
    let reason = first_str(payload, &["reason", "action"]);
    let deleted = first_bool(payload, &["deleted"]).unwrap_or(false)
        || reason.as_deref() == Some("deleted")
        || reason.as_deref() == Some("delete");
    let row = if deleted {
        None
    } else {
        parse_session_row(session_obj)
    };
    Some(OpenClawEvent::SessionChanged {
        session_key,
        reason,
        row,
        deleted,
    })
}

fn parse_session_message(payload: &Value) -> Option<OpenClawEvent> {
    let session_key = first_str(payload, &["sessionKey", "key"])?;
    let msg = payload.get("message");
    let agent_id = first_str(payload, &["agentId", "agent_id"])
        .or_else(|| msg.and_then(|m| first_str(m, &["agentId"])));
    let role = first_str(payload, &["role"])
        .or_else(|| msg.and_then(|m| first_str(m, &["role"])))
        .unwrap_or_else(|| "assistant".to_string());
    let preview_text = first_str(payload, &["preview", "previewText", "text", "summary"])
        .or_else(|| msg.and_then(extract_text_from_value))
        .unwrap_or_default();
    let message_id = first_str(payload, &["messageId", "id"])
        .or_else(|| msg.and_then(|m| first_str(m, &["id"])));
    let sender_is_owner =
        first_bool(payload, &["senderIsOwner", "sender_is_owner"]).unwrap_or(false);

    Some(OpenClawEvent::SessionMessage {
        session_key,
        agent_id,
        role,
        preview_text,
        message_id,
        sender_is_owner,
    })
}

fn parse_session_operation(payload: &Value) -> Option<OpenClawEvent> {
    let session_key = first_str(payload, &["sessionKey", "key"])?;
    let operation = first_str(payload, &["operation", "op"])?;
    let phase = first_str(payload, &["phase", "status"]).unwrap_or_else(|| "start".to_string());
    Some(OpenClawEvent::SessionOperation {
        session_key,
        operation,
        phase,
    })
}

fn parse_cron_event(payload: &Value) -> Option<OpenClawEvent> {
    let job_obj = payload.get("job");
    let job_id = first_str(payload, &["jobId", "id"])
        .or_else(|| job_obj.and_then(|j| first_str(j, &["id", "jobId"])))?;
    let action =
        first_str(payload, &["action", "event", "phase"]).unwrap_or_else(|| "updated".to_string());
    let status = first_str(payload, &["status", "outcome"]);
    let summary = first_str(payload, &["summary", "message", "text", "result"]).or_else(|| {
        payload
            .get("run")
            .and_then(|r| first_str(r, &["summary", "message"]))
    });
    let job_name = first_str(payload, &["jobName", "name"])
        .or_else(|| job_obj.and_then(|j| first_str(j, &["name", "label"])));
    let session_key = first_str(payload, &["sessionKey", "session_key"])
        .or_else(|| job_obj.and_then(|j| first_str(j, &["sessionKey", "session_key"])));
    let next_run_at_ms = first_i64(payload, &["nextRunAtMs", "nextRunAt"])
        .or_else(|| job_obj.and_then(|j| first_i64(j, &["nextRunAtMs", "nextRunAt"])));

    Some(OpenClawEvent::CronEvent {
        job_id,
        action,
        status,
        summary,
        job_name,
        session_key,
        next_run_at_ms,
    })
}

fn parse_task_event(payload: &Value) -> Option<OpenClawEvent> {
    let action = first_str(payload, &["action", "event"]).unwrap_or_else(|| "upserted".to_string());
    let task_val = payload.get("task").unwrap_or(payload);
    let task = if action == "deleted" {
        None
    } else {
        parse_task_row(task_val)
    };
    let task_id = first_str(payload, &["taskId", "id"])
        .or_else(|| first_str(task_val, &["taskId", "id"]))
        .or_else(|| task.as_ref().map(|t| t.id.clone()));
    if task.is_none() && task_id.is_none() {
        return None;
    }
    Some(OpenClawEvent::TaskEvent {
        action,
        task,
        task_id,
    })
}

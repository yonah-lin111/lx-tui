//! OpenClaw 握手、目录、会话、任务、定时与交互请求响应解析器。

use serde_json::Value;

use super::history::{
    extract_array, extract_model_id, extract_string_list, extract_text_from_value, first_bool,
    first_i64, first_str, first_str_obj, first_u64, first_u64_obj, first_usize,
};
use super::{
    GatewayPolicy, HelloOkInfo, OpenClawAgentInfo, OpenClawApprovalRequest, OpenClawCommandInfo,
    OpenClawCommandSource, OpenClawCronJob, OpenClawCronRunRow, OpenClawMcpServerInfo,
    OpenClawModelInfo, OpenClawQuestionItem, OpenClawQuestionOption, OpenClawQuestionRequest,
    OpenClawSessionRow, OpenClawSkillInfo, OpenClawTaskRow, OpenClawUsage,
};

/// 解析 `hello-ok` 响应载荷，缺失字段回退到安全默认值。
pub fn parse_hello_ok(payload: Option<&Value>) -> HelloOkInfo {
    let Some(obj) = payload.and_then(Value::as_object) else {
        return HelloOkInfo {
            server_version: None,
            policy: GatewayPolicy::default(),
            methods: Vec::new(),
            scopes: Vec::new(),
        };
    };

    let server_version = obj
        .get("server")
        .and_then(|s| first_str(s, &["version"]))
        .or_else(|| first_str_obj(obj, &["serverVersion", "version"]));

    let defaults = GatewayPolicy::default();
    let policy_val = obj.get("policy");
    let attachments_val = policy_val.and_then(|p| p.get("attachments"));
    let policy = GatewayPolicy {
        max_payload_bytes: policy_val
            .and_then(|p| first_usize(p, &["maxPayload", "maxPayloadBytes"]))
            .filter(|&v| v > 0)
            .unwrap_or(defaults.max_payload_bytes),
        tick_interval_ms: policy_val
            .and_then(|p| first_u64(p, &["tickIntervalMs", "tick_interval_ms"]))
            .filter(|&v| v > 0)
            .unwrap_or(defaults.tick_interval_ms),
        max_attachment_bytes: attachments_val
            .and_then(|a| first_usize(a, &["maxBytes", "maxAttachmentBytes"]))
            .filter(|&v| v > 0)
            .unwrap_or(defaults.max_attachment_bytes),
        max_image_bytes: attachments_val
            .and_then(|a| first_usize(a, &["maxImageBytes", "max_image_bytes"]))
            .filter(|&v| v > 0)
            .unwrap_or(defaults.max_image_bytes),
    };

    let methods = obj
        .get("features")
        .and_then(|f| f.get("methods"))
        .map(extract_string_list)
        .unwrap_or_default();
    let scopes = obj
        .get("auth")
        .and_then(|a| a.get("scopes"))
        .map(extract_string_list)
        .unwrap_or_default();

    HelloOkInfo {
        server_version,
        policy,
        methods,
        scopes,
    }
}

/// 解析 `agents.list` 响应。
pub fn parse_agents_list(payload: Option<&Value>) -> Vec<OpenClawAgentInfo> {
    let default_id = payload
        .and_then(|p| first_str(p, &["defaultId", "defaultAgentId", "default"]))
        .unwrap_or_default();
    extract_array(payload, &["agents", "items"])
        .into_iter()
        .filter_map(|item| {
            let id = first_str(item, &["id", "agentId"])?;
            let name = first_str(item, &["name", "displayName", "label"])
                .or_else(|| {
                    item.get("identity")
                        .and_then(|ident| first_str(ident, &["name", "displayName"]))
                })
                .unwrap_or_else(|| id.clone());
            let model = extract_model_id(item.get("model"))
                .or_else(|| first_str(item, &["defaultModel", "primaryModel"]));
            let is_default = first_bool(item, &["default", "isDefault", "is_default"])
                .unwrap_or_else(|| !default_id.is_empty() && id == default_id);
            Some(OpenClawAgentInfo {
                id,
                name,
                model,
                is_default,
            })
        })
        .collect()
}

/// 解析 `models.list` 响应。
pub fn parse_models_list(payload: Option<&Value>) -> Vec<OpenClawModelInfo> {
    extract_array(payload, &["models", "items"])
        .into_iter()
        .filter_map(|item| {
            let id = first_str(item, &["id", "model", "key"])?;
            let provider = first_str(item, &["provider", "providerId"]).or_else(|| {
                id.split_once('/')
                    .map(|(p, _)| p.to_string())
                    .filter(|p| !p.is_empty())
            });
            let label =
                first_str(item, &["label", "name", "displayName"]).unwrap_or_else(|| id.clone());
            let context_window = first_u64(item, &["contextWindow", "context_window", "maxTokens"]);
            let reasoning = first_bool(item, &["reasoning", "supportsReasoning"]).unwrap_or(false);
            Some(OpenClawModelInfo {
                id,
                provider,
                label,
                context_window,
                reasoning,
            })
        })
        .collect()
}

/// 解析 `commands.list` 响应。
pub fn parse_commands_list(payload: Option<&Value>) -> Vec<OpenClawCommandInfo> {
    extract_array(payload, &["commands", "items"])
        .into_iter()
        .filter_map(|item| {
            let raw_name = first_str(item, &["name", "command"])?;
            let name = raw_name.trim_start_matches('/').to_string();
            if name.is_empty() {
                return None;
            }
            let aliases = item
                .get("textAliases")
                .or_else(|| item.get("aliases"))
                .map(extract_string_list)
                .unwrap_or_default()
                .into_iter()
                .map(|a| a.trim_start_matches('/').to_string())
                .filter(|a| !a.is_empty() && a != &name)
                .collect();
            let description = first_str(item, &["description", "summary"]).unwrap_or_default();
            let source = match first_str(item, &["source", "kind"])
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str()
            {
                "skill" => OpenClawCommandSource::Skill,
                "plugin" => OpenClawCommandSource::Plugin,
                _ => OpenClawCommandSource::Native,
            };
            let accepts_args =
                first_bool(item, &["acceptsArgs", "accepts_args"]).unwrap_or_else(|| {
                    item.get("args")
                        .and_then(Value::as_array)
                        .is_some_and(|arr| !arr.is_empty())
                });
            let argument_hint = first_str(item, &["argumentHint", "argument_hint", "usage"])
                .or_else(|| synthesize_argument_hint(item.get("args")));

            Some(OpenClawCommandInfo {
                name,
                aliases,
                description,
                source,
                accepts_args,
                argument_hint,
            })
        })
        .collect()
}

/// 解析单条会话摘要。
pub fn parse_session_row(val: &Value) -> Option<OpenClawSessionRow> {
    let key = first_str(val, &["key", "sessionKey", "session_key"])?;
    let session_id = first_str(val, &["sessionId", "session_id", "id"]);
    let agent_id =
        first_str(val, &["agentId", "agent_id"]).or_else(|| infer_agent_from_session_key(&key));
    let label = first_str(val, &["label", "title", "name"]);
    let derived_title = first_str(val, &["derivedTitle", "derived_title", "displayName"]);
    let last_message = val
        .get("lastMessage")
        .or_else(|| val.get("last_message"))
        .or_else(|| val.get("lastMessagePreview"))
        .or_else(|| val.get("last_message_preview"))
        .and_then(extract_text_from_value);
    let updated_at_ms = first_i64(val, &["updatedAtMs", "updatedAt", "updated_at_ms"]);
    let active_run_ids = val
        .get("activeRunIds")
        .or_else(|| val.get("active_run_ids"))
        .map(extract_string_list)
        .unwrap_or_default();
    let has_active_run =
        first_bool(val, &["hasActiveRun", "has_active_run"]).unwrap_or(!active_run_ids.is_empty());
    let spawned_by = first_str(val, &["spawnedBy", "spawned_by"]);
    let model =
        extract_model_id(val.get("model")).or_else(|| first_str(val, &["modelId", "model_id"]));

    Some(OpenClawSessionRow {
        key,
        session_id,
        agent_id,
        label,
        derived_title,
        last_message,
        updated_at_ms,
        has_active_run,
        active_run_ids,
        spawned_by,
        model,
    })
}

/// 解析 `sessions.list` 或 `sessions.subscribe` 返回的会话列表。
pub fn parse_sessions_list(payload: Option<&Value>) -> Vec<OpenClawSessionRow> {
    // OpenClaw 2026.9.3 的 `sessions.subscribe` 将列表包裹在 `payload.list.sessions` 中。
    let target = payload.and_then(|p| p.get("list")).or(payload);
    extract_array(target, &["sessions", "items"])
        .into_iter()
        .filter_map(parse_session_row)
        .collect()
}

/// 解析单条任务行。
pub fn parse_task_row(val: &Value) -> Option<OpenClawTaskRow> {
    let id = first_str(val, &["id", "taskId", "task_id"])?;
    let title = first_str(val, &["title", "name", "label"]).unwrap_or_else(|| id.clone());
    let status = first_str(val, &["status", "state"]).unwrap_or_else(|| "unknown".to_string());
    let agent_id = first_str(val, &["agentId", "agent_id"]);
    let session_key = first_str(val, &["sessionKey", "session_key"]);
    let summary = first_str(
        val,
        &[
            "summary",
            "lastMessage",
            "message",
            "error",
            "progressSummary",
        ],
    );
    let progress = parse_progress_text(val.get("progress").or_else(|| val.get("progressSummary")));
    let started_at_ms = first_i64(
        val,
        &["startedAtMs", "startedAt", "createdAtMs", "createdAt"],
    );
    let updated_at_ms = first_i64(
        val,
        &["updatedAtMs", "updatedAt", "finishedAtMs", "endedAt"],
    );
    let lower_status = status.to_ascii_lowercase();
    let can_cancel = first_bool(val, &["canCancel", "can_cancel"]).unwrap_or(matches!(
        lower_status.as_str(),
        "running" | "queued" | "pending"
    ));
    let can_retry = first_bool(val, &["canRetry", "can_retry"]).unwrap_or(matches!(
        lower_status.as_str(),
        "failed" | "error" | "cancelled"
    ));

    Some(OpenClawTaskRow {
        id,
        title,
        status,
        agent_id,
        session_key,
        summary,
        progress,
        started_at_ms,
        updated_at_ms,
        can_cancel,
        can_retry,
    })
}

/// 解析 `tasks.list` 响应。
pub fn parse_tasks_list(payload: Option<&Value>) -> Vec<OpenClawTaskRow> {
    extract_array(payload, &["tasks", "items"])
        .into_iter()
        .filter_map(parse_task_row)
        .collect()
}

/// 解析 `cron.list` 响应。
pub fn parse_cron_list(payload: Option<&Value>) -> Vec<OpenClawCronJob> {
    extract_array(payload, &["jobs", "cronJobs", "items"])
        .into_iter()
        .filter_map(|item| {
            let id = first_str(item, &["id", "jobId", "job_id"])?;
            let name = first_str(item, &["name", "label", "title"]).unwrap_or_else(|| id.clone());
            let schedule_label = parse_schedule_label(item);
            let enabled = first_bool(item, &["enabled"]).unwrap_or(true);
            let agent_id = first_str(item, &["agentId", "agent_id"]);
            let session_key = first_str(item, &["sessionKey", "session_key"]);
            let state_val = item.get("state");
            let next_run_at_ms = first_i64(item, &["nextRunAtMs", "nextRunAt"])
                .or_else(|| state_val.and_then(|s| first_i64(s, &["nextRunAtMs", "nextRunAt"])));
            let last_run_at_ms = first_i64(item, &["lastRunAtMs", "lastRunAt"])
                .or_else(|| state_val.and_then(|s| first_i64(s, &["lastRunAtMs", "lastRunAt"])));
            let last_status = first_str(item, &["lastStatus", "lastRunStatus", "last_status"])
                .or_else(|| {
                    state_val.and_then(|s| first_str(s, &["lastStatus", "lastRunStatus", "status"]))
                });
            let last_summary = first_str(
                item,
                &[
                    "lastSummary",
                    "last_summary",
                    "summary",
                    "lastRunError",
                    "lastError",
                ],
            )
            .or_else(|| {
                state_val.and_then(|s| {
                    first_str(
                        s,
                        &[
                            "lastSummary",
                            "summary",
                            "lastDiagnosticSummary",
                            "lastError",
                        ],
                    )
                })
            });

            Some(OpenClawCronJob {
                id,
                name,
                schedule_label,
                enabled,
                agent_id,
                session_key,
                next_run_at_ms,
                last_run_at_ms,
                last_status,
                last_summary,
            })
        })
        .collect()
}

/// 解析 `cron.runs` 响应。
pub fn parse_cron_runs(payload: Option<&Value>) -> Vec<OpenClawCronRunRow> {
    extract_array(payload, &["runs", "entries", "items"])
        .into_iter()
        .enumerate()
        .map(|(idx, item)| {
            let id = first_str(item, &["id", "runId"]).unwrap_or_else(|| format!("run-{idx}"));
            let started_at_ms = first_i64(item, &["startedAtMs", "startedAt", "runAtMs", "ts"]);
            let finished_at_ms = first_i64(item, &["finishedAtMs", "finishedAt"]);
            let status =
                first_str(item, &["status", "outcome"]).unwrap_or_else(|| "unknown".to_string());
            let summary = first_str(item, &["summary", "error", "message"]);
            OpenClawCronRunRow {
                id,
                started_at_ms,
                finished_at_ms,
                status,
                summary,
            }
        })
        .collect()
}

/// 解析 `exec.approval.requested` 载荷。
pub fn parse_approval_request(payload: &Value) -> Option<OpenClawApprovalRequest> {
    let target = payload.get("request").unwrap_or(payload);
    let id = first_str(target, &["id", "approvalId", "requestId"])?;
    let command = first_str(target, &["command", "cmd", "commandText"])
        .or_else(|| {
            target
                .get("argv")
                .map(extract_string_list)
                .filter(|v| !v.is_empty())
                .map(|v| v.join(" "))
        })
        .unwrap_or_default();
    Some(OpenClawApprovalRequest {
        id,
        session_key: first_str(target, &["sessionKey", "session_key"]),
        agent_id: first_str(target, &["agentId", "agent_id"]),
        command,
        cwd: first_str(target, &["cwd", "workdir"]),
        reason: first_str(target, &["reason", "description", "summary"]),
        expires_at_ms: first_i64(target, &["expiresAtMs", "expiresAt"]),
    })
}

/// 解析 `question.requested` 载荷。
pub fn parse_question_request(payload: &Value) -> Option<OpenClawQuestionRequest> {
    let target = payload.get("request").unwrap_or(payload);
    let id = first_str(target, &["id", "questionId", "requestId"])?;
    let mut questions: Vec<OpenClawQuestionItem> = target
        .get("questions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .enumerate()
                .filter_map(|(idx, q)| parse_question_item(idx, q))
                .collect()
        })
        .unwrap_or_default();

    if questions.is_empty()
        && let Some(single) = parse_question_item(0, target)
    {
        questions.push(single);
    }

    Some(OpenClawQuestionRequest {
        id,
        session_key: first_str(target, &["sessionKey", "session_key"]),
        agent_id: first_str(target, &["agentId", "agent_id"]),
        questions,
    })
}

/// 解析 Token 用量。
pub fn parse_usage(val: &Value) -> Option<OpenClawUsage> {
    let obj = val.as_object()?;
    let input_tokens = first_u64_obj(
        obj,
        &["inputTokens", "input_tokens", "promptTokens", "input"],
    )
    .unwrap_or(0);
    let output_tokens = first_u64_obj(
        obj,
        &[
            "outputTokens",
            "output_tokens",
            "completionTokens",
            "output",
        ],
    )
    .unwrap_or(0);
    let cache_read_tokens =
        first_u64_obj(obj, &["cacheReadTokens", "cache_read_tokens", "cacheRead"]).unwrap_or(0);
    let total_tokens = first_u64_obj(obj, &["totalTokens", "total_tokens", "total"])
        .unwrap_or_else(|| input_tokens.saturating_add(output_tokens));

    if input_tokens == 0 && output_tokens == 0 && cache_read_tokens == 0 && total_tokens == 0 {
        return None;
    }
    Some(OpenClawUsage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        total_tokens,
    })
}

fn parse_question_item(idx: usize, val: &Value) -> Option<OpenClawQuestionItem> {
    let question = first_str(val, &["question", "prompt", "text"])?;
    let id = first_str(val, &["id", "key"]).unwrap_or_else(|| format!("q-{idx}"));
    let header = first_str(val, &["header", "title", "label"]).unwrap_or_else(|| id.clone());
    let multi_select = first_bool(val, &["multiSelect", "multi_select"]).unwrap_or(false);
    let options = val
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|opt| {
                    if let Some(text) = opt.as_str() {
                        return Some(OpenClawQuestionOption {
                            label: text.to_string(),
                            description: String::new(),
                        });
                    }
                    let label = first_str(opt, &["label", "value", "title"])?;
                    let description = first_str(opt, &["description", "hint"]).unwrap_or_default();
                    Some(OpenClawQuestionOption { label, description })
                })
                .collect()
        })
        .unwrap_or_default();

    Some(OpenClawQuestionItem {
        id,
        header,
        question,
        multi_select,
        options,
    })
}

fn synthesize_argument_hint(args: Option<&Value>) -> Option<String> {
    let arr = args?.as_array()?;
    let parts: Vec<String> = arr
        .iter()
        .filter_map(|arg| {
            let name = first_str(arg, &["name", "key"])?;
            let required = first_bool(arg, &["required"]).unwrap_or(false);
            let choices = arg
                .get("choices")
                .map(extract_string_list)
                .filter(|c| !c.is_empty());
            let inner = match choices {
                Some(list) => list.join("|"),
                None => name,
            };
            Some(if required {
                format!("<{inner}>")
            } else {
                format!("[{inner}]")
            })
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn parse_schedule_label(item: &Value) -> String {
    if let Some(label) = first_str(item, &["scheduleLabel", "schedule_label"]) {
        return label;
    }
    if let Some(sched) = item.get("schedule") {
        if let Some(s) = sched.as_str() {
            return s.to_string();
        }
        if let Some(expr) = first_str(sched, &["expr", "cron", "label"]) {
            return expr;
        }
        if let Some(every_ms) = first_u64(sched, &["everyMs", "every_ms"]) {
            return format_duration_ms(every_ms);
        }
        if let Some(at) = first_str(sched, &["at", "runAt"]) {
            return format!("at {at}");
        }
    }
    first_str(item, &["cron", "expr"]).unwrap_or_else(|| "scheduled".to_string())
}

fn format_duration_ms(ms: u64) -> String {
    if ms.is_multiple_of(3_600_000) && ms >= 3_600_000 {
        format!("every {}h", ms / 3_600_000)
    } else if ms.is_multiple_of(60_000) && ms >= 60_000 {
        format!("every {}m", ms / 60_000)
    } else if ms.is_multiple_of(1_000) && ms >= 1_000 {
        format!("every {}s", ms / 1_000)
    } else {
        format!("every {ms}ms")
    }
}

fn parse_progress_text(val: Option<&Value>) -> Option<String> {
    let val = val?;
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    if let Some(n) = val.as_u64() {
        return Some(format!("{n}%"));
    }
    if let Some(f) = val.as_f64() {
        let pct = if (0.0..=1.0).contains(&f) {
            (f * 100.0).round() as u64
        } else {
            f.round() as u64
        };
        return Some(format!("{pct}%"));
    }
    if let (Some(cur), Some(tot)) = (
        first_u64(val, &["current", "completed", "done"]),
        first_u64(val, &["total", "max"]),
    ) {
        return Some(format!("{cur}/{tot}"));
    }
    None
}

pub fn infer_agent_from_session_key(key: &str) -> Option<String> {
    let rest = key.strip_prefix("agent:")?;
    let agent = rest.split(':').next()?.trim();
    (!agent.is_empty()).then(|| agent.to_string())
}

/// 解析 `skills.status` 响应，过滤不可用技能并按名称去重排序。
pub fn parse_skills_status(payload: Option<&Value>) -> Vec<OpenClawSkillInfo> {
    let mut skills: Vec<OpenClawSkillInfo> = extract_array(payload, &["skills", "items"])
        .into_iter()
        .filter_map(|item| {
            let name = first_str(item, &["name"])?;
            let eligible = first_bool(item, &["eligible"]).unwrap_or(true);
            let disabled = first_bool(item, &["disabled"]).unwrap_or(false);
            let blocked_by_allowlist =
                first_bool(item, &["blockedByAllowlist", "blocked_by_allowlist"]).unwrap_or(false);
            let blocked_by_agent_filter =
                first_bool(item, &["blockedByAgentFilter", "blocked_by_agent_filter"])
                    .unwrap_or(false);
            if !eligible || disabled || blocked_by_allowlist || blocked_by_agent_filter {
                return None;
            }
            Some(OpenClawSkillInfo {
                name,
                description: first_str(item, &["description"]).unwrap_or_default(),
                file_path: first_str(item, &["filePath", "file_path"]),
                source: first_str(item, &["source"]),
                eligible,
                disabled,
            })
        })
        .collect();

    skills.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    skills.dedup_by(|a, b| a.name == b.name);
    skills
}

/// 从 `config.get` 响应中解析已启用的 MCP 服务列表。
pub fn parse_mcp_servers_from_config(payload: Option<&Value>) -> Vec<OpenClawMcpServerInfo> {
    let Some(payload) = payload else {
        return Vec::new();
    };
    let servers_obj = payload
        .get("config")
        .and_then(|c| c.get("mcp"))
        .and_then(|m| m.get("servers"))
        .or_else(|| {
            payload
                .get("parsed")
                .and_then(|p| p.get("mcp"))
                .and_then(|m| m.get("servers"))
        })
        .or_else(|| payload.get("mcp").and_then(|m| m.get("servers")))
        .or_else(|| payload.get("servers"))
        .and_then(Value::as_object);
    let Some(servers_obj) = servers_obj else {
        return Vec::new();
    };

    let mut servers: Vec<OpenClawMcpServerInfo> = servers_obj
        .iter()
        .filter_map(|(raw_name, val)| {
            let name = raw_name.trim().to_string();
            if name.is_empty() {
                return None;
            }
            if first_bool(val, &["enabled"]) == Some(false)
                || first_bool(val, &["disabled"]) == Some(true)
            {
                return None;
            }
            let transport = first_str(val, &["transport", "type"]);
            let command_detail = first_str(val, &["command", "cmd"]).map(|cmd| {
                let first_arg = val
                    .get("args")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                match first_arg {
                    Some(arg) => format!("{cmd} {arg}"),
                    None => cmd,
                }
            });
            let detail = first_str(val, &["description", "summary"])
                .or_else(|| first_str(val, &["url", "endpoint"]))
                .or(command_detail)
                .or_else(|| transport.clone())
                .unwrap_or_else(|| "MCP server".to_string());

            Some(OpenClawMcpServerInfo {
                name,
                detail,
                transport,
                enabled: true,
            })
        })
        .collect();

    servers.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    servers
}

/// 从 `tools.catalog` 响应的分组中提取 MCP 服务信息。
pub fn parse_mcp_servers_from_tools_catalog(payload: Option<&Value>) -> Vec<OpenClawMcpServerInfo> {
    let mut servers: Vec<OpenClawMcpServerInfo> = extract_array(payload, &["groups"])
        .into_iter()
        .filter_map(|group| {
            let source = first_str(group, &["source"]);
            let id = first_str(group, &["id"]).unwrap_or_default();
            if source.as_deref() != Some("mcp") && !id.starts_with("mcp:") {
                return None;
            }
            let name = first_str(group, &["label"])
                .unwrap_or_else(|| id.strip_prefix("mcp:").unwrap_or(&id).trim().to_string());
            if name.is_empty() {
                return None;
            }
            let tool_count = group
                .get("tools")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let detail = match tool_count {
                0 => "MCP server".to_string(),
                1 => "1 tool".to_string(),
                n => format!("{n} tools"),
            };
            let transport = first_str(group, &["transport", "type"]);
            Some(OpenClawMcpServerInfo {
                name,
                detail,
                transport,
                enabled: true,
            })
        })
        .collect();

    servers.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    servers
}

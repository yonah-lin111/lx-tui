//! `hybrid_agent` 工具执行结果模型（模型文本、UI 详情与 DB 回放共用唯一真相）。

use serde_json::{Value, json};

use crate::chat::agent::WaitMode;

use super::{ExternalAgentItemView, HYBRID_TOOL_NAME, truncate_report};

/// `hybrid_agent` 操作结果（模型文本、UI 详情与 DB 回放共用唯一真相）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HybridOutcome {
    Spawned {
        agent_id: String,
        provider: String,
        title: String,
        acp_session_id: String,
        cwd: String,
        model: Option<String>,
    },
    InputSent {
        agent_id: String,
        provider: String,
        status: String,
    },
    Waited {
        timed_out: bool,
        all: bool,
        mode: WaitMode,
        agents: Vec<ExternalAgentItemView>,
    },
    Interrupted {
        agent_id: String,
        provider: String,
        previous_status: String,
        status: String,
    },
    Resumed {
        agent_id: String,
        provider: String,
        acp_session_id: String,
        title: String,
        cwd: String,
        model: Option<String>,
        status: String,
    },
    ModelChanged {
        agent_id: String,
        provider: String,
        title: String,
        model: String,
        previous_model: Option<String>,
    },
    Closed {
        agent_id: String,
        provider: String,
        previous_status: String,
    },
    Listed {
        agents: Vec<ExternalAgentItemView>,
    },
}

impl HybridOutcome {
    /// 对应的稳定 `action` 名称。
    pub const fn action_name(&self) -> &'static str {
        match self {
            Self::Spawned { .. } => "spawn",
            Self::InputSent { .. } => "send",
            Self::Waited { .. } => "wait",
            Self::Interrupted { .. } => "interrupt",
            Self::Resumed { .. } => "resume",
            Self::ModelChanged { .. } => "set_model",
            Self::Closed { .. } => "close",
            Self::Listed { .. } => "list",
        }
    }

    /// 序列化为结构化 JSON（供 DB 落库与历史重载）。
    pub fn to_json(&self) -> Value {
        match self {
            Self::Spawned {
                agent_id,
                provider,
                title,
                acp_session_id,
                cwd,
                model,
            } => {
                let mut obj = json!({
                    "tool": HYBRID_TOOL_NAME,
                    "action": "spawn",
                    "agent_id": agent_id,
                    "provider": provider,
                    "title": title,
                    "acp_session_id": acp_session_id,
                    "cwd": cwd,
                });
                insert_opt_str(&mut obj, "model", model.as_deref());
                obj
            }
            Self::InputSent {
                agent_id,
                provider,
                status,
            } => json!({
                "tool": HYBRID_TOOL_NAME,
                "action": "send",
                "agent_id": agent_id,
                "provider": provider,
                "status": status,
            }),
            Self::Waited {
                timed_out,
                all,
                mode,
                agents,
            } => json!({
                "tool": HYBRID_TOOL_NAME,
                "action": "wait",
                "timed_out": timed_out,
                "all": all,
                "wait_for": mode.as_str(),
                "agents": serde_json::to_value(agents).unwrap_or_else(|_| Value::Array(Vec::new())),
            }),
            Self::Interrupted {
                agent_id,
                provider,
                previous_status,
                status,
            } => json!({
                "tool": HYBRID_TOOL_NAME,
                "action": "interrupt",
                "agent_id": agent_id,
                "provider": provider,
                "previous_status": previous_status,
                "status": status,
            }),
            Self::Resumed {
                agent_id,
                provider,
                acp_session_id,
                title,
                cwd,
                model,
                status,
            } => {
                let mut obj = json!({
                    "tool": HYBRID_TOOL_NAME,
                    "action": "resume",
                    "agent_id": agent_id,
                    "provider": provider,
                    "acp_session_id": acp_session_id,
                    "title": title,
                    "cwd": cwd,
                    "status": status,
                });
                insert_opt_str(&mut obj, "model", model.as_deref());
                obj
            }
            Self::ModelChanged {
                agent_id,
                provider,
                title,
                model,
                previous_model,
            } => {
                let mut obj = json!({
                    "tool": HYBRID_TOOL_NAME,
                    "action": "set_model",
                    "agent_id": agent_id,
                    "provider": provider,
                    "title": title,
                    "model": model,
                });
                insert_opt_str(&mut obj, "previous_model", previous_model.as_deref());
                obj
            }
            Self::Closed {
                agent_id,
                provider,
                previous_status,
            } => json!({
                "tool": HYBRID_TOOL_NAME,
                "action": "close",
                "agent_id": agent_id,
                "provider": provider,
                "previous_status": previous_status,
            }),
            Self::Listed { agents } => json!({
                "tool": HYBRID_TOOL_NAME,
                "action": "list",
                "agents": serde_json::to_value(agents).unwrap_or_else(|_| Value::Array(Vec::new())),
            }),
        }
    }

    /// 从结果 JSON 还原；结构不匹配时返回 `None`。
    pub fn from_json(value: &Value) -> Option<Self> {
        if value.get("tool").and_then(Value::as_str)? != HYBRID_TOOL_NAME {
            return None;
        }
        match value.get("action").and_then(Value::as_str)? {
            "spawn" => Some(Self::Spawned {
                agent_id: req_str(value, "agent_id")?,
                provider: req_str(value, "provider")?,
                title: str_or(value, "title", ""),
                acp_session_id: str_or(value, "acp_session_id", ""),
                cwd: str_or(value, "cwd", ""),
                model: opt_str(value, "model"),
            }),
            "send" => Some(Self::InputSent {
                agent_id: req_str(value, "agent_id")?,
                provider: req_str(value, "provider")?,
                status: req_str(value, "status")?,
            }),
            "wait" => {
                let agents_val = value.get("agents")?.clone();
                let agents: Vec<ExternalAgentItemView> = serde_json::from_value(agents_val).ok()?;
                Some(Self::Waited {
                    timed_out: value.get("timed_out")?.as_bool()?,
                    all: value.get("all").and_then(Value::as_bool).unwrap_or(false),
                    mode: WaitMode::parse(
                        value
                            .get("wait_for")
                            .and_then(Value::as_str)
                            .unwrap_or("all"),
                    ),
                    agents,
                })
            }
            "interrupt" => Some(Self::Interrupted {
                agent_id: req_str(value, "agent_id")?,
                provider: req_str(value, "provider")?,
                previous_status: req_str(value, "previous_status")?,
                status: str_or(value, "status", "idle"),
            }),
            "resume" => Some(Self::Resumed {
                agent_id: req_str(value, "agent_id")?,
                provider: req_str(value, "provider")?,
                acp_session_id: req_str(value, "acp_session_id")?,
                title: str_or(value, "title", ""),
                cwd: str_or(value, "cwd", ""),
                model: opt_str(value, "model"),
                status: req_str(value, "status")?,
            }),
            "set_model" => Some(Self::ModelChanged {
                agent_id: req_str(value, "agent_id")?,
                provider: req_str(value, "provider")?,
                title: str_or(value, "title", ""),
                model: req_str(value, "model")?,
                previous_model: opt_str(value, "previous_model"),
            }),
            "close" => Some(Self::Closed {
                agent_id: req_str(value, "agent_id")?,
                provider: req_str(value, "provider")?,
                previous_status: req_str(value, "previous_status")?,
            }),
            "list" => {
                let agents_val = value.get("agents")?.clone();
                let agents: Vec<ExternalAgentItemView> = serde_json::from_value(agents_val).ok()?;
                Some(Self::Listed { agents })
            }
            _ => None,
        }
    }

    /// 格式化为返回给主模型的英文工具结果文本。
    pub fn format_for_model(&self) -> String {
        match self {
            Self::Spawned {
                agent_id,
                provider,
                title,
                acp_session_id,
                cwd,
                model,
            } => {
                let model_part = fmt_opt_kv(", model", model.as_deref());
                format!(
                    "Spawned external agent `{agent_id}` ({provider}, acp_session_id={acp_session_id}, cwd={cwd}{model_part}) \
                     titled `{title}`. It is running in the background; you will be woken automatically with a \
                     `<background-result kind=\"external\">` notification when it finishes or fails. Keep working on \
                     non-overlapping tasks, or briefly tell the user what you launched and end your response. \
                     Never poll or block waiting for external agents.\n"
                )
            }
            Self::InputSent {
                agent_id,
                provider,
                status,
            } => format!(
                "Sent message to external agent `{agent_id}` ({provider}, status={status}). \
                 It is running in the background; you will be woken automatically with a \
                 `<background-result kind=\"external\">` notification when it finishes or fails. \
                 Never poll or block waiting for external agents; end your turn if no independent work remains.\n"
            ),
            Self::Waited {
                timed_out, agents, ..
            } => {
                let mut out = format!("timed_out: {timed_out}\n");
                if agents.is_empty() {
                    out.push_str("agents: (none)\n");
                    return out;
                }
                for agent in agents {
                    append_agent_item(&mut out, agent, true);
                }
                out
            }
            Self::Interrupted {
                agent_id,
                provider,
                previous_status,
                status,
            } => format!(
                "Interrupted external agent `{agent_id}` ({provider}, was {previous_status}, status={status}). \
                 Partial output is preserved; use `action=\"send\"` to continue or `action=\"close\"` to terminate.\n"
            ),
            Self::Resumed {
                agent_id,
                provider,
                acp_session_id,
                title,
                cwd,
                model,
                status,
            } => {
                let model_part = fmt_opt_kv(", model", model.as_deref());
                format!(
                    "Resumed external agent `{agent_id}` ({provider}, acp_session_id={acp_session_id}, cwd={cwd}{model_part}, status={status}) \
                     titled `{title}`.\n"
                )
            }
            Self::ModelChanged {
                agent_id,
                provider,
                model,
                previous_model,
                ..
            } => {
                let previous = previous_model
                    .as_deref()
                    .map(|prev| format!(" (was `{prev}`)"))
                    .unwrap_or_default();
                format!(
                    "Switched external agent `{agent_id}` ({provider}) to model `{model}`{previous}.\n"
                )
            }
            Self::Closed {
                agent_id,
                provider,
                previous_status,
            } => {
                format!("Closed external agent `{agent_id}` ({provider}, was {previous_status}).\n")
            }
            Self::Listed { agents } => {
                if agents.is_empty() {
                    return "external_agents: (none)\n".to_string();
                }
                let mut out = format!("external_agents: {}\n", agents.len());
                for agent in agents {
                    append_agent_item(&mut out, agent, false);
                }
                out
            }
        }
    }

    /// 供 UI 与日志使用的单行英文摘要。
    pub fn summary(&self) -> String {
        match self {
            Self::Spawned {
                provider, title, ..
            } => format!("Spawned {provider} · {title}"),
            Self::InputSent { agent_id, .. } => format!("Sent input to {agent_id}"),
            Self::Waited {
                timed_out, agents, ..
            } => {
                if *timed_out {
                    format!("Wait timed out ({} agent(s))", agents.len())
                } else {
                    format!("Waited {} agent(s)", agents.len())
                }
            }
            Self::Interrupted { agent_id, .. } => format!("Interrupted {agent_id}"),
            Self::Resumed {
                agent_id, provider, ..
            } => format!("Resumed {agent_id} ({provider})"),
            Self::ModelChanged {
                agent_id, model, ..
            } => {
                format!("Set {agent_id} model to {model}")
            }
            Self::Closed { agent_id, .. } => format!("Closed {agent_id}"),
            Self::Listed { agents } => format!("Listed {} external agent(s)", agents.len()),
        }
    }
}

/// 追加单个外部 Agent 条目到模型文本输出。
fn append_agent_item(out: &mut String, agent: &ExternalAgentItemView, include_report: bool) {
    let sid_part = fmt_opt_kv(" acp_session_id", agent.acp_session_id.as_deref());
    let model_part = fmt_opt_kv(" model", agent.model.as_deref());
    let activity_part = agent
        .live_activity
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|a| format!(" live_activity={a:?}"))
        .unwrap_or_default();
    let stopped_part = if agent.stopped_by_user {
        " stopped_by_user=true"
    } else {
        ""
    };
    out.push_str(&format!(
        "- agent_id={} provider={} status={}{} cwd={}{}{}{} title={:?}\n",
        agent.agent_id,
        agent.provider,
        agent.status,
        stopped_part,
        agent.cwd,
        sid_part,
        model_part,
        activity_part,
        agent.title,
    ));
    if let Some(error) = agent.error.as_deref().filter(|s| !s.is_empty()) {
        out.push_str(&format!("error: {error}\n"));
    }
    if include_report && let Some(report) = agent.report.as_deref() {
        let bounded = truncate_report(report);
        out.push_str("report:\n");
        out.push_str(&bounded);
        if !bounded.ends_with('\n') {
            out.push('\n');
        }
    }
}

fn fmt_opt_kv(key: &str, value: Option<&str>) -> String {
    value
        .filter(|s| !s.is_empty())
        .map(|v| format!("{key}={v}"))
        .unwrap_or_default()
}

fn insert_opt_str(obj: &mut Value, key: &str, value: Option<&str>) {
    if let Some(val) = value.filter(|s| !s.is_empty())
        && let Some(map) = obj.as_object_mut()
    {
        map.insert(key.to_string(), Value::String(val.to_string()));
    }
}

fn req_str(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn str_or(value: &Value, key: &str, default: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_string()
}

fn opt_str(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

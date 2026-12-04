//! Web Settings `Agents` 页 HTTP API：状态快照、异步远端检查、安装/更新任务与日志轮询。

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::settings::agents::{
    AgentActionKind, AgentCardView, AgentJobView, InstallTargetId, JobStartError,
};

use super::ServiceState;
use super::handlers::{Request, Response};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckUpdatesRequest {
    #[serde(default = "default_force")]
    force: bool,
}

const fn default_force() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentActionRequest {
    target: String,
    action: AgentActionKind,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentsSnapshotResponse {
    agents: Vec<AgentCardView>,
    jobs: Vec<AgentJobView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckUpdatesResponse {
    agents: Vec<AgentCardView>,
    checked_at_ms: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JobSingleResponse {
    job: AgentJobView,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JobPollResponse {
    job: AgentJobView,
    agents: Option<Vec<AgentCardView>>,
}

/// 分派 `/api/agents*` 路由。
pub(super) async fn route(request: &Request, state: &Arc<ServiceState>) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/agents") => get_agents(state).await,
        ("POST", "/api/agents/check-updates") => check_updates(request, state).await,
        ("POST", "/api/agents/action") => start_action(request, state).await,
        ("GET", path) if path.starts_with("/api/agents/jobs/") => {
            let Some(job_id) = path.strip_prefix("/api/agents/jobs/") else {
                return Response::error(404, "not found");
            };
            if job_id.is_empty() || job_id.contains('/') {
                return Response::error(404, "not found");
            }
            get_job(state, job_id).await
        }
        ("POST", path) if path.starts_with("/api/agents/jobs/") && path.ends_with("/cancel") => {
            let Some(rest) = path
                .strip_prefix("/api/agents/jobs/")
                .and_then(|s| s.strip_suffix("/cancel"))
            else {
                return Response::error(404, "not found");
            };
            if rest.is_empty() || rest.contains('/') {
                return Response::error(404, "not found");
            }
            cancel_job(state, rest)
        }
        _ => Response::error(404, "not found"),
    }
}

async fn get_agents(state: &ServiceState) -> Response {
    let (agents, jobs) = state.agents().snapshot().await;
    json_response(200, &AgentsSnapshotResponse { agents, jobs })
}

async fn check_updates(request: &Request, state: &ServiceState) -> Response {
    let force = if request.body.trim().is_empty() {
        true
    } else {
        match serde_json::from_str::<CheckUpdatesRequest>(&request.body) {
            Ok(parsed) => parsed.force,
            Err(err) => return Response::error(400, &format!("invalid request: {err}")),
        }
    };
    let (agents, checked_at_ms) = state.agents().check_updates(force).await;
    json_response(
        200,
        &CheckUpdatesResponse {
            agents,
            checked_at_ms,
        },
    )
}

async fn start_action(request: &Request, state: &ServiceState) -> Response {
    let parsed: AgentActionRequest = match serde_json::from_str(&request.body) {
        Ok(req) => req,
        Err(err) => return Response::error(400, &format!("invalid request: {err}")),
    };
    let Some(target) = InstallTargetId::parse(&parsed.target) else {
        return Response::error(400, "unknown agent target");
    };
    match state
        .agents()
        .start_job(target, parsed.action, state.sender().clone())
        .await
    {
        Ok(job) => json_response(202, &JobSingleResponse { job }),
        Err(JobStartError::Conflict(msg)) => Response::error(409, &msg),
        Err(JobStartError::MissingPrerequisite(msg)) => Response::error(400, &msg),
    }
}

async fn get_job(state: &ServiceState, job_id: &str) -> Response {
    let Some((job, agents)) = state.agents().get_job(job_id).await else {
        return Response::error(404, "job not found");
    };
    json_response(200, &JobPollResponse { job, agents })
}

fn cancel_job(state: &ServiceState, job_id: &str) -> Response {
    let Some(job) = state.agents().cancel_job(job_id) else {
        return Response::error(404, "job not found");
    };
    json_response(200, &JobSingleResponse { job })
}

fn json_response(status: u16, value: &impl Serialize) -> Response {
    match serde_json::to_string(value) {
        Ok(body) => Response::json(status, body),
        Err(err) => Response::error(500, &format!("serialize failed: {err}")),
    }
}

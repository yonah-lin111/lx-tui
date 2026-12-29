//! TUI 侧 Daemon HTTP 客户端：封装鉴权 REST RPC 与按需发现/重连。

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use super::discovery::{EnsureOutcome, base_url, ensure_daemon};
use super::protocol::{
    ActiveSessionsResponse, AsyncAskAnswerRequest, AttentionReply, BackgroundControlRequest,
    FavoriteRequest, FavoriteResponse, RenameRequest, ServiceInfo, SessionSnapshotResponse,
    StartTurnRequest, StartTurnResponse, SteerRequest,
};

const RPC_TIMEOUT: Duration = Duration::from_secs(10);

/// 线程安全的 Daemon HTTP 客户端（自动跟随 Daemon 重启与端口变更）。
#[derive(Clone)]
pub struct DaemonClient {
    db_path: PathBuf,
    http: reqwest::Client,
    current: Arc<RwLock<Option<ServiceInfo>>>,
}

impl DaemonClient {
    /// 构造指向指定数据库的客户端（不阻塞初始化网络连接）。
    pub fn new(db_path: PathBuf) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|e| format!("failed to build daemon http client: {e}"))?;
        Ok(Self {
            db_path,
            http,
            current: Arc::new(RwLock::new(None)),
        })
    }

    /// 构造绑定固定 `ServiceInfo` 的客户端（供集成测试与显式连接使用）。
    pub fn with_service(db_path: PathBuf, info: ServiceInfo) -> Result<Self, String> {
        let client = Self::new(db_path)?;
        client.set_service(info);
        Ok(client)
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn set_service(&self, info: ServiceInfo) {
        if let Ok(mut guard) = self.current.write() {
            *guard = Some(info);
        }
    }

    pub fn current_service(&self) -> Option<ServiceInfo> {
        self.current.read().ok().and_then(|g| g.clone())
    }

    /// 清空已缓存的 `ServiceInfo`，迫使下一次 RPC 或 SSE 重连重新发现/拉起 Daemon。
    pub fn invalidate_service(&self) {
        if let Ok(mut guard) = self.current.write() {
            *guard = None;
        }
    }

    /// 确保连接到健康 Daemon，必要时自动拉起并缓存最新 `ServiceInfo`。
    pub async fn ensure_connected(&self) -> Result<EnsureOutcome, String> {
        let outcome = ensure_daemon(&self.http, &self.db_path).await?;
        self.set_service(outcome.info.clone());
        Ok(outcome)
    }

    async fn resolve_service(&self) -> Result<ServiceInfo, String> {
        if let Some(info) = self.current_service() {
            return Ok(info);
        }
        Ok(self.ensure_connected().await?.info)
    }

    async fn send_authed(
        &self,
        op: &'static str,
        req: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, String> {
        let resp = match req.timeout(RPC_TIMEOUT).send().await {
            Ok(resp) => resp,
            Err(err) => {
                self.invalidate_service();
                return Err(format!("{op} failed: {err}"));
            }
        };
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            self.invalidate_service();
        }
        Ok(resp)
    }

    /// 拉取全部运行中/待办会话摘要（携带原子 `seq`）。
    pub async fn active_sessions(&self) -> Result<ActiveSessionsResponse, String> {
        let info = self.resolve_service().await?;
        let url = format!("{}/api/sessions/active", base_url(&info));
        let resp = self
            .send_authed(
                "active_sessions",
                self.http.get(&url).bearer_auth(&info.token),
            )
            .await?;
        parse_json_response(resp).await
    }

    /// 拉取单个会话的实时内存投影快照（携带 `snapshot_seq`）。
    pub async fn session_snapshot(
        &self,
        session_id: &str,
    ) -> Result<SessionSnapshotResponse, String> {
        let info = self.resolve_service().await?;
        let url = format!("{}/api/sessions/{session_id}/snapshot", base_url(&info));
        let resp = self
            .send_authed(
                "session_snapshot",
                self.http.get(&url).bearer_auth(&info.token),
            )
            .await?;
        parse_json_response(resp).await
    }

    /// 发起新一轮对话（`session_id == None` 时由 Daemon 新建会话）。
    pub async fn start_turn(
        &self,
        session_id: Option<&str>,
        req: &StartTurnRequest,
    ) -> Result<StartTurnResponse, String> {
        let info = self.resolve_service().await?;
        let sid = session_id.unwrap_or("new");
        let url = format!("{}/api/sessions/{sid}/turns", base_url(&info));
        let resp = self
            .send_authed(
                "start_turn",
                self.http.post(&url).bearer_auth(&info.token).json(req),
            )
            .await?;
        parse_json_response(resp).await
    }

    /// 显式停止指定会话的活跃轮次（仅用户按 `Esc` 等显式动作调用）。
    pub async fn cancel_session(&self, session_id: &str) -> Result<bool, String> {
        let info = self.resolve_service().await?;
        let url = format!("{}/api/sessions/{session_id}/cancel", base_url(&info));
        let resp = self
            .send_authed(
                "cancel_session",
                self.http.post(&url).bearer_auth(&info.token),
            )
            .await?;
        let val: serde_json::Value = parse_json_response(resp).await?;
        Ok(val["cancelled"].as_bool().unwrap_or(false))
    }

    /// 受保护的定向取消（供未答快速撤回专用）；旧版 Daemon 不支持该路由（404/405）时安全返回 `Ok(false)`，
    /// 绝不降级为无条件 `cancel_session`。
    pub async fn cancel_session_if_matches(
        &self,
        session_id: &str,
        expected_generation: u64,
        expected_assistant_message_id: &str,
    ) -> Result<bool, String> {
        let info = self.resolve_service().await?;
        let url = format!("{}/api/sessions/{session_id}/cancel-turn", base_url(&info));
        let body = serde_json::json!({
            "expected_generation": expected_generation,
            "expected_assistant_message_id": expected_assistant_message_id,
        });
        let resp = self
            .send_authed(
                "cancel_session_if_matches",
                self.http.post(&url).bearer_auth(&info.token).json(&body),
            )
            .await?;
        if matches!(
            resp.status(),
            reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::METHOD_NOT_ALLOWED
        ) {
            return Ok(false);
        }
        let val: serde_json::Value = parse_json_response(resp).await?;
        Ok(val["cancelled"].as_bool().unwrap_or(false))
    }

    /// 向运行中会话注入引导/排队消息。
    pub async fn submit_steer(
        &self,
        session_id: &str,
        steer_id: Option<String>,
        text: String,
    ) -> Result<(), String> {
        let info = self.resolve_service().await?;
        let url = format!("{}/api/sessions/{session_id}/steer", base_url(&info));
        let resp = self
            .send_authed(
                "submit_steer",
                self.http
                    .post(&url)
                    .bearer_auth(&info.token)
                    .json(&SteerRequest { text, steer_id }),
            )
            .await?;
        let _: serde_json::Value = parse_json_response(resp).await?;
        Ok(())
    }

    /// 撤销尚未被 Daemon 消费的 steer：返回 `Ok(true)` 表示已撤销，`Ok(false)` 表示返回 409（已被消费）。
    pub async fn cancel_steer(&self, session_id: &str, steer_id: &str) -> Result<bool, String> {
        let info = self.resolve_service().await?;
        let url = format!(
            "{}/api/sessions/{session_id}/steer/{steer_id}",
            base_url(&info)
        );
        let resp = self
            .send_authed(
                "cancel_steer",
                self.http.delete(&url).bearer_auth(&info.token),
            )
            .await?;
        if resp.status() == reqwest::StatusCode::CONFLICT {
            return Ok(false);
        }
        let _: serde_json::Value = parse_json_response(resp).await?;
        Ok(true)
    }

    /// 查询某会话在 Daemon 侧运行中的后台 Shell 进程快照与选中进程输出尾部。
    pub async fn list_session_processes(
        &self,
        session_id: &str,
        active_process_id: Option<u64>,
    ) -> Result<super::protocol::SessionProcessesResponse, String> {
        let info = self.resolve_service().await?;
        let mut url = format!("{}/api/sessions/{session_id}/processes", base_url(&info));
        if let Some(id) = active_process_id {
            url.push_str(&format!("?active={id}"));
        }
        let resp = self
            .send_authed(
                "list_session_processes",
                self.http.get(&url).bearer_auth(&info.token),
            )
            .await?;
        parse_json_response(resp).await
    }

    /// 转发后台任务控制指令（停止外部代理/子代理/后台进程、`Ctrl+B` 后台化前台命令）。
    pub async fn control_background(
        &self,
        session_id: &str,
        req: BackgroundControlRequest,
    ) -> Result<(), String> {
        let info = self.resolve_service().await?;
        let url = format!(
            "{}/api/sessions/{session_id}/background/control",
            base_url(&info)
        );
        let resp = self
            .send_authed(
                "control_background",
                self.http.post(&url).bearer_auth(&info.token).json(&req),
            )
            .await?;
        let _: serde_json::Value = parse_json_response(resp).await?;
        Ok(())
    }

    /// 通知守护进程从 DB 重新广播会话工作模式与待审状态，使同会话多客户端实时同步。
    pub async fn sync_work_mode(&self, session_id: &str) -> Result<(), String> {
        let info = self.resolve_service().await?;
        let url = format!(
            "{}/api/sessions/{session_id}/work-mode/sync",
            base_url(&info)
        );
        let resp = self
            .send_authed(
                "sync_work_mode",
                self.http.post(&url).bearer_auth(&info.token),
            )
            .await?;
        let _: serde_json::Value = parse_json_response(resp).await?;
        Ok(())
    }

    /// 提交异步提问答案（忙时步边界注入，闲时起合成轮）。
    pub async fn answer_async_ask(
        &self,
        session_id: &str,
        call_id: &str,
        req: &AsyncAskAnswerRequest,
    ) -> Result<(), String> {
        let info = self.resolve_service().await?;
        let url = format!(
            "{}/api/sessions/{session_id}/ask-async/{call_id}/answer",
            base_url(&info)
        );
        let resp = self
            .send_authed(
                "answer_async_ask",
                self.http.post(&url).bearer_auth(&info.token).json(req),
            )
            .await?;
        let _: serde_json::Value = parse_json_response(resp).await?;
        Ok(())
    }

    /// 显式取消一条异步提问（不发答案、不打断主轮）。
    pub async fn dismiss_async_ask(&self, session_id: &str, call_id: &str) -> Result<(), String> {
        let info = self.resolve_service().await?;
        let url = format!(
            "{}/api/sessions/{session_id}/ask-async/{call_id}/dismiss",
            base_url(&info)
        );
        let resp = self
            .send_authed(
                "dismiss_async_ask",
                self.http.post(&url).bearer_auth(&info.token),
            )
            .await?;
        let _: serde_json::Value = parse_json_response(resp).await?;
        Ok(())
    }

    /// `/rewind` 撤销回答注入后，重新把原异步提问登记回 Daemon 待答队列。
    pub async fn requeue_async_ask(
        &self,
        session_id: &str,
        call_id: &str,
        questions: &[crate::chat::tools::ask::AskQuestion],
    ) -> Result<(), String> {
        let info = self.resolve_service().await?;
        let url = format!(
            "{}/api/sessions/{session_id}/ask-async/{call_id}/requeue",
            base_url(&info)
        );
        let body = crate::daemon::protocol::AsyncAskRequeueRequest {
            questions: questions.to_vec(),
        };
        let resp = self
            .send_authed(
                "requeue_async_ask",
                self.http.post(&url).bearer_auth(&info.token).json(&body),
            )
            .await?;
        let _: serde_json::Value = parse_json_response(resp).await?;
        Ok(())
    }

    /// 提交对等审批或 `ask` 回执。
    pub async fn reply_attention(
        &self,
        session_id: &str,
        request_id: &str,
        reply: &AttentionReply,
    ) -> Result<bool, String> {
        let info = self.resolve_service().await?;
        let kind = match reply {
            AttentionReply::SandboxApproval { .. } => "approval",
            AttentionReply::AskUser { .. } => "ask",
        };
        let url = format!(
            "{}/api/sessions/{session_id}/{kind}/{request_id}/reply",
            base_url(&info)
        );
        let resp = self
            .send_authed(
                "reply_attention",
                self.http.post(&url).bearer_auth(&info.token).json(reply),
            )
            .await?;
        let val: serde_json::Value = parse_json_response(resp).await?;
        Ok(val["applied"].as_bool().unwrap_or(false))
    }

    /// 切换或显式设置会话收藏状态。
    pub async fn set_favorite(
        &self,
        workspace: &Path,
        session_id: &str,
        is_favorite: Option<bool>,
    ) -> Result<FavoriteResponse, String> {
        let info = self.resolve_service().await?;
        let url = format!("{}/api/sessions/{session_id}/favorite", base_url(&info));
        let resp = self
            .send_authed(
                "set_favorite",
                self.http
                    .post(&url)
                    .bearer_auth(&info.token)
                    .json(&FavoriteRequest {
                        workspace: workspace.to_string_lossy().into_owned(),
                        is_favorite,
                    }),
            )
            .await?;
        parse_json_response(resp).await
    }

    /// 重命名会话。
    pub async fn rename_session(
        &self,
        workspace: &Path,
        session_id: &str,
        title: String,
    ) -> Result<(), String> {
        let info = self.resolve_service().await?;
        let url = format!("{}/api/sessions/{session_id}/rename", base_url(&info));
        let resp = self
            .send_authed(
                "rename_session",
                self.http
                    .post(&url)
                    .bearer_auth(&info.token)
                    .json(&RenameRequest {
                        workspace: workspace.to_string_lossy().into_owned(),
                        title,
                    }),
            )
            .await?;
        let _: serde_json::Value = parse_json_response(resp).await?;
        Ok(())
    }

    /// 删除会话。
    pub async fn delete_session(&self, workspace: &Path, session_id: &str) -> Result<(), String> {
        let info = self.resolve_service().await?;
        let ws = percent_encode(&workspace.to_string_lossy());
        let url = format!(
            "{}/api/sessions/{session_id}?workspace={ws}",
            base_url(&info)
        );
        let resp = self
            .send_authed(
                "delete_session",
                self.http.delete(&url).bearer_auth(&info.token),
            )
            .await?;
        let _: serde_json::Value = parse_json_response(resp).await?;
        Ok(())
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

async fn parse_json_response<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
) -> Result<T, String> {
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("daemon HTTP {status}: {body}"));
    }
    resp.json::<T>()
        .await
        .map_err(|e| format!("daemon response decode failed: {e}"))
}

#[cfg(test)]
mod tests;

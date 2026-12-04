//! 远端最新版本并发检测与 60 秒内存 TTL 缓存（单源失败隔离降级，绝不阻塞本地探测）。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::InstallTargetId;
use super::detect::extract_semver;

/// 远端版本缓存有效期（避免来回切换 Tab 触发 GitHub/npm 限流）。
const REMOTE_CACHE_TTL: Duration = Duration::from_secs(60);
/// 单个远端版本查询超时。
const REMOTE_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

/// 单个目标的远端最新版本状态。
#[derive(Debug, Clone)]
pub struct RemoteVersionInfo {
    pub latest_version: Option<String>,
    pub status: &'static str,
    pub error: Option<String>,
}

/// 远端版本内存缓存。
#[derive(Debug, Default)]
pub struct RemoteVersionCache {
    entries: HashMap<InstallTargetId, RemoteVersionInfo>,
    checked_at: Option<Instant>,
    checked_at_ms: i64,
}

impl RemoteVersionCache {
    pub fn snapshot(&self) -> HashMap<InstallTargetId, RemoteVersionInfo> {
        self.entries.clone()
    }

    /// 标记缓存需在下次手动检查时刷新，但保留已有远端版本条目以便立即重算 `Up to date`。
    pub fn invalidate_target(&mut self, _target: InstallTargetId) {
        self.checked_at = None;
    }

    fn is_fresh(&self) -> bool {
        self.checked_at
            .is_some_and(|at| at.elapsed() < REMOTE_CACHE_TTL)
            && self.entries.len() == InstallTargetId::ALL.len()
    }
}

/// 并发查询全部 6 个目标的远端最新版本（`force = false` 时优先命中 60s 缓存）。
pub async fn check_all_remote_versions(
    force: bool,
    cache: &std::sync::Mutex<RemoteVersionCache>,
) -> (HashMap<InstallTargetId, RemoteVersionInfo>, i64) {
    if !force
        && let Ok(guard) = cache.lock()
        && guard.is_fresh()
    {
        return (guard.entries.clone(), guard.checked_at_ms);
    }

    let client = match shared_remote_http_client() {
        Ok(c) => c,
        Err(err_msg) => {
            let mut map = HashMap::new();
            for target in InstallTargetId::ALL {
                map.insert(
                    target,
                    if target == InstallTargetId::Agy {
                        agy_cli_managed()
                    } else {
                        RemoteVersionInfo {
                            latest_version: None,
                            status: "error",
                            error: Some(err_msg.clone()),
                        }
                    },
                );
            }
            let now_ms = current_unix_ms();
            return (map, now_ms);
        }
    };

    let (r_opencode, r_codex, r_codex_acp, r_claude, r_claude_acp) = tokio::join!(
        fetch_opencode_latest(client),
        fetch_npm_latest(client, "@openai/codex"),
        fetch_npm_latest(client, "@agentclientprotocol/codex-acp"),
        fetch_npm_latest(client, "@anthropic-ai/claude-code"),
        fetch_npm_latest(client, "@agentclientprotocol/claude-agent-acp"),
    );

    let any_succeeded = [
        &r_opencode,
        &r_codex,
        &r_codex_acp,
        &r_claude,
        &r_claude_acp,
    ]
    .iter()
    .any(|info| info.status == "ok");

    let mut entries = HashMap::with_capacity(6);
    entries.insert(InstallTargetId::OpenCode, r_opencode);
    entries.insert(InstallTargetId::Codex, r_codex);
    entries.insert(InstallTargetId::CodexAcp, r_codex_acp);
    entries.insert(InstallTargetId::Claude, r_claude);
    entries.insert(InstallTargetId::ClaudeAgentAcp, r_claude_acp);
    entries.insert(InstallTargetId::Agy, agy_cli_managed());

    let now_ms = current_unix_ms();
    if let Ok(mut guard) = cache.lock() {
        guard.entries = entries.clone();
        // 离线全失败时不写 checked_at，避免 60s 内持续命中错误缓存。
        guard.checked_at = any_succeeded.then(Instant::now);
        guard.checked_at_ms = now_ms;
    }
    (entries, now_ms)
}

fn agy_cli_managed() -> RemoteVersionInfo {
    RemoteVersionInfo {
        latest_version: None,
        status: "cli_managed",
        error: None,
    }
}

fn shared_remote_http_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(REMOTE_REQUEST_TIMEOUT)
                .user_agent(format!("lx-tui/{}", env!("CARGO_PKG_VERSION")))
                .build()
                .map_err(|err| format!("http client unavailable: {err}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

async fn fetch_npm_latest(client: &reqwest::Client, package: &str) -> RemoteVersionInfo {
    let url = format!("https://registry.npmjs.org/{package}/latest");
    let res = match client.get(&url).send().await {
        Ok(r) => r,
        Err(err) => {
            return RemoteVersionInfo {
                latest_version: None,
                status: "error",
                error: Some(short_reqwest_error(&err)),
            };
        }
    };
    if !res.status().is_success() {
        return RemoteVersionInfo {
            latest_version: None,
            status: "error",
            error: Some(format!("HTTP {}", res.status().as_u16())),
        };
    }
    let body = match res.json::<Value>().await {
        Ok(v) => v,
        Err(err) => {
            return RemoteVersionInfo {
                latest_version: None,
                status: "error",
                error: Some(format!("invalid JSON: {err}")),
            };
        }
    };
    let version = body
        .get("version")
        .and_then(Value::as_str)
        .and_then(extract_semver);
    match version {
        Some(ver) => RemoteVersionInfo {
            latest_version: Some(ver),
            status: "ok",
            error: None,
        },
        None => RemoteVersionInfo {
            latest_version: None,
            status: "error",
            error: Some("missing version field".to_string()),
        },
    }
}

async fn fetch_opencode_latest(client: &reqwest::Client) -> RemoteVersionInfo {
    let gh_url = "https://api.github.com/repos/anomalyco/opencode/releases/latest";
    if let Ok(res) = client
        .get(gh_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        && res.status().is_success()
        && let Ok(body) = res.json::<Value>().await
        && let Some(tag) = body.get("tag_name").and_then(Value::as_str)
        && let Some(ver) = extract_semver(tag)
    {
        return RemoteVersionInfo {
            latest_version: Some(ver),
            status: "ok",
            error: None,
        };
    }

    // GitHub 失败或限流时回退 npm `opencode-ai`；仅在合理主版本时使用。
    let npm = fetch_npm_latest(client, "opencode-ai").await;
    if npm.latest_version.is_some() {
        return npm;
    }
    RemoteVersionInfo {
        latest_version: None,
        status: "error",
        error: npm
            .error
            .or_else(|| Some("failed to query GitHub release".to_string())),
    }
}

fn short_reqwest_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        "request timed out".to_string()
    } else if err.is_connect() {
        "network unreachable".to_string()
    } else {
        "request failed".to_string()
    }
}

pub(crate) fn current_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

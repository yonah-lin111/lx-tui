//! 三层 Hook 配置发现、字段校验、正则 matcher 预检与仓库哈希信任判定。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::schema::{
    HookEventName, HookFailurePolicy, HookHandlerConfig, HookSource, HookTrustStatus, HooksFile,
    HooksStateFile, MatcherGroup, compute_hook_hash,
};
use super::{
    hooks_state_path, load_hooks_file, load_hooks_state, project_local_hooks_path, repo_hooks_path,
    resolve_repo_root, user_hooks_path,
};

pub const DEFAULT_HOOK_TIMEOUT_SEC: u64 = 600;
pub const SHORT_EVENT_DEFAULT_TIMEOUT_SEC: u64 = 1;
pub const SHORT_EVENT_MAX_TIMEOUT_SEC: u64 = 3;
pub const PROMPT_DEFAULT_TIMEOUT_SEC: u64 = 30;
pub const PROMPT_MAX_TIMEOUT_SEC: u64 = 120;
pub const AGENT_DEFAULT_TIMEOUT_SEC: u64 = 60;
pub const AGENT_MAX_TIMEOUT_SEC: u64 = 300;
pub const AGENT_DEFAULT_MAX_STEPS: usize = 10;
pub const AGENT_MAX_STEPS_LIMIT: usize = 25;
pub const DEFAULT_ADDITIONAL_CONTEXT_LIMIT: usize = 2_500;
pub const MAX_MCP_ADDITIONAL_CONTEXT_LIMIT: usize = 10_000;

/// 显式路径集合（供生产默认路径与测试隔离路径共用）。
#[derive(Debug, Clone, Default)]
pub struct HookDiscoveryPaths {
    pub user_path: Option<PathBuf>,
    pub project_local_path: Option<PathBuf>,
    pub repo_path: Option<PathBuf>,
    pub repo_root: Option<PathBuf>,
    pub state_path: Option<PathBuf>,
}

/// 已规范化、可直接被运行时引擎调度的 handler 规格。
#[derive(Debug, Clone, PartialEq)]
pub enum NormalizedHandlerSpec {
    Command {
        command: String,
        command_windows: Option<String>,
        is_async: bool,
        additional_context_limit: Option<usize>,
    },
    McpTool {
        server: String,
        tool: String,
        input: Map<String, Value>,
        is_async: bool,
        additional_context_limit: Option<usize>,
    },
    Prompt {
        prompt: String,
        model: Option<String>,
    },
    Agent {
        prompt: String,
        model: Option<String>,
        max_steps: usize,
    },
}

impl NormalizedHandlerSpec {
    /// 是否实际以异步后台池运行。
    pub const fn is_async(&self) -> bool {
        match self {
            Self::Command { is_async, .. } | Self::McpTool { is_async, .. } => *is_async,
            Self::Prompt { .. } | Self::Agent { .. } => false,
        }
    }
}

/// 一条已验证且允许执行的 Hook（`enabled && trust_status == Trusted`）。
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredHook {
    pub key: String,
    pub event_name: HookEventName,
    pub matcher: Option<String>,
    pub source: HookSource,
    pub source_path: PathBuf,
    pub display_order: i64,
    pub content_hash: String,
    pub timeout_sec: u64,
    pub status_message: Option<String>,
    pub on_failure: HookFailurePolicy,
    pub spec: NormalizedHandlerSpec,
}

/// 用于 `/hooks`、审查弹窗与 Web 设置页展示的完整条目（含禁用与未信任项）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookListEntry {
    pub key: String,
    pub event_name: HookEventName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    pub source: HookSource,
    pub source_path: PathBuf,
    pub handler_type: String,
    pub summary: String,
    pub is_async: bool,
    pub timeout_sec: u64,
    pub on_failure: HookFailurePolicy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_message: Option<String>,
    pub content_hash: String,
    pub trust_status: HookTrustStatus,
    pub enabled: bool,
    pub runnable: bool,
}

/// 三层 Hook 配置发现的完整结果。
#[derive(Debug, Clone, Default)]
pub struct DiscoveryReport {
    pub repo_root: Option<PathBuf>,
    pub user_path: Option<PathBuf>,
    pub project_local_path: Option<PathBuf>,
    pub repo_path: Option<PathBuf>,
    pub state_path: Option<PathBuf>,
    /// 仅包含 `enabled && Trusted` 的可执行 handler（按 `User -> ProjectLocal -> Repo` 顺序）。
    pub handlers: Vec<DiscoveredHook>,
    /// 全部有效发现的条目（含禁用 / `Untrusted` / `Modified`）。
    pub entries: Vec<HookListEntry>,
    /// 发现期语法损坏、字段非法、自动降级告警。
    pub warnings: Vec<String>,
    /// 尚未批准或已修改的仓库级 Hook 数量。
    pub pending_review_count: usize,
    /// 当前未信任/已修改仓库 Hook 的聚合指纹（用于会话内“每个指纹弹一次”去重）。
    pub pending_review_fingerprint: Option<String>,
}

/// 按工作区路径构造默认的三层发现路径并执行发现。
pub fn discover_hooks_for_workspace(workspace_cwd: Option<&Path>) -> DiscoveryReport {
    let mut paths = HookDiscoveryPaths {
        user_path: user_hooks_path().ok(),
        state_path: hooks_state_path().ok(),
        ..HookDiscoveryPaths::default()
    };
    if let Some(cwd) = workspace_cwd {
        let repo_root = resolve_repo_root(cwd);
        paths.project_local_path = project_local_hooks_path(&repo_root).ok();
        paths.repo_path = Some(repo_hooks_path(&repo_root));
        paths.repo_root = Some(repo_root);
    }
    discover_hooks_from_paths(&paths)
}

/// 从指定路径集合执行三层发现、校验与信任判定。
pub fn discover_hooks_from_paths(paths: &HookDiscoveryPaths) -> DiscoveryReport {
    let mut report = DiscoveryReport {
        repo_root: paths.repo_root.clone(),
        user_path: paths.user_path.clone(),
        project_local_path: paths.project_local_path.clone(),
        repo_path: paths.repo_path.clone(),
        state_path: paths.state_path.clone(),
        ..DiscoveryReport::default()
    };

    let state = match paths.state_path.as_deref() {
        Some(path) => match load_hooks_state(path) {
            Ok(state) => state,
            Err(error) => {
                report.warnings.push(format!(
                    "failed to load hooks state {}: {error}",
                    path.display()
                ));
                HooksStateFile::default()
            }
        },
        None => HooksStateFile::default(),
    };

    let mut display_order = 0_i64;
    let scope_id = paths
        .repo_root
        .as_deref()
        .and_then(crate::platform::path_text::scope_dir_name)
        .unwrap_or_else(|| "unknown".to_string());
    let canonical_repo = paths
        .repo_root
        .as_deref()
        .map(|root| {
            std::fs::canonicalize(root)
                .unwrap_or_else(|_| root.to_path_buf())
                .to_string_lossy()
                .into_owned()
        })
        .unwrap_or_default();

    let layers: [(HookSource, Option<&Path>, String); 3] = [
        (
            HookSource::User,
            paths.user_path.as_deref(),
            "user".to_string(),
        ),
        (
            HookSource::ProjectLocal,
            paths.project_local_path.as_deref(),
            format!("project:{scope_id}"),
        ),
        (
            HookSource::Repo,
            paths.repo_path.as_deref(),
            format!("repo:{canonical_repo}"),
        ),
    ];

    for (source, maybe_path, key_prefix) in layers {
        let Some(path) = maybe_path else {
            continue;
        };
        let file = match load_hooks_file(path) {
            Ok(Some(file)) => file,
            Ok(None) => continue,
            Err(error) => {
                report.warnings.push(format!(
                    "failed to load hooks config {}: {error}",
                    path.display()
                ));
                continue;
            }
        };
        collect_file_hooks(
            &file,
            source,
            path,
            &key_prefix,
            &state,
            &mut display_order,
            &mut report,
        );
    }

    finalize_review_summary(&mut report);
    report
}

/// 校验一份 `HooksFile`（供 Web 设置页保存前检查与 `/api/hooks/validate` 使用）。
///
/// 返回错误列表；空列表表示全部条目校验通过。
pub fn validate_hooks_file(file: &HooksFile) -> Vec<String> {
    let mut errors = Vec::new();
    let dummy_path = Path::new("<hooks>");
    for event in HookEventName::ALL {
        let groups = file.hooks.groups_for(event);
        for (group_idx, group) in groups.iter().enumerate() {
            if let Err(err) = normalize_and_validate_matcher(event, group.matcher.as_deref()) {
                errors.push(format!(
                    "{}[{group_idx}].matcher: {err}",
                    event.pascal_name()
                ));
            }
            for (handler_idx, handler) in group.hooks.iter().enumerate() {
                let mut local_warnings = Vec::new();
                if let Err(err) = normalize_handler(event, handler, dummy_path, &mut local_warnings)
                {
                    errors.push(format!(
                        "{}[{group_idx}].hooks[{handler_idx}]: {err}",
                        event.pascal_name()
                    ));
                }
            }
        }
    }
    errors
}

/// 判断 matcher 文本是否为有效匹配器（支持 `None`/`""`/`"*"`、精确标识符或合法 Regex）。
pub fn is_simple_matcher_pattern(pattern: &str) -> bool {
    pattern
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '|')
}

fn collect_file_hooks(
    file: &HooksFile,
    source: HookSource,
    source_path: &Path,
    key_prefix: &str,
    state: &HooksStateFile,
    display_order: &mut i64,
    report: &mut DiscoveryReport,
) {
    for event in HookEventName::ALL {
        let groups = file.hooks.groups_for(event);
        append_matcher_groups(
            event,
            groups,
            source,
            source_path,
            key_prefix,
            state,
            display_order,
            report,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn append_matcher_groups(
    event: HookEventName,
    groups: &[MatcherGroup],
    source: HookSource,
    source_path: &Path,
    key_prefix: &str,
    state: &HooksStateFile,
    display_order: &mut i64,
    report: &mut DiscoveryReport,
) {
    for (group_idx, group) in groups.iter().enumerate() {
        if !event.supports_matcher()
            && group
                .matcher
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
        {
            report.warnings.push(format!(
                "ignoring matcher on {} hook in {}",
                event.pascal_name(),
                source_path.display()
            ));
        }
        let matcher = match normalize_and_validate_matcher(event, group.matcher.as_deref()) {
            Ok(matcher) => matcher,
            Err(err) => {
                report.warnings.push(format!(
                    "invalid matcher {:?} in {}: {err}",
                    group.matcher,
                    source_path.display()
                ));
                continue;
            }
        };

        for (handler_idx, raw_handler) in group.hooks.iter().enumerate() {
            let normalized =
                match normalize_handler(event, raw_handler, source_path, &mut report.warnings) {
                    Ok(normalized) => normalized,
                    Err(err) => {
                        report.warnings.push(format!(
                            "skipping {} hook in {}: {err}",
                            event.pascal_name(),
                            source_path.display()
                        ));
                        continue;
                    }
                };

            let key = format!("{key_prefix}:{}:{group_idx}:{handler_idx}", event.label());
            let content_hash = compute_hook_hash(event, group.matcher.as_deref(), raw_handler);
            let entry_state = state.hooks.get(&key);
            let enabled = entry_state.and_then(|s| s.enabled).unwrap_or(true);
            let trust_status = match source {
                HookSource::User | HookSource::ProjectLocal => HookTrustStatus::Trusted,
                HookSource::Repo => match entry_state.and_then(|s| s.trusted_hash.as_deref()) {
                    Some(trusted) if trusted == content_hash => HookTrustStatus::Trusted,
                    Some(_) => HookTrustStatus::Modified,
                    None => HookTrustStatus::Untrusted,
                },
            };
            let runnable = enabled && trust_status == HookTrustStatus::Trusted;

            let summary = raw_handler.summary_text();
            let is_async = normalized.spec.is_async();

            report.entries.push(HookListEntry {
                key: key.clone(),
                event_name: event,
                matcher: matcher.clone(),
                source,
                source_path: source_path.to_path_buf(),
                handler_type: raw_handler.handler_type_str().to_string(),
                summary,
                is_async,
                timeout_sec: normalized.timeout_sec,
                on_failure: normalized.on_failure,
                status_message: normalized.status_message.clone(),
                content_hash: content_hash.clone(),
                trust_status,
                enabled,
                runnable,
            });

            if runnable {
                report.handlers.push(DiscoveredHook {
                    key,
                    event_name: event,
                    matcher: matcher.clone(),
                    source,
                    source_path: source_path.to_path_buf(),
                    display_order: *display_order,
                    content_hash,
                    timeout_sec: normalized.timeout_sec,
                    status_message: normalized.status_message,
                    on_failure: normalized.on_failure,
                    spec: normalized.spec,
                });
                *display_order += 1;
            }
        }
    }
}

struct NormalizedHook {
    timeout_sec: u64,
    status_message: Option<String>,
    on_failure: HookFailurePolicy,
    spec: NormalizedHandlerSpec,
}

fn normalize_and_validate_matcher(
    event: HookEventName,
    raw_matcher: Option<&str>,
) -> Result<Option<String>, String> {
    if !event.supports_matcher() {
        return Ok(None);
    }
    let Some(trimmed) = raw_matcher.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    if trimmed == "*" {
        return Ok(Some("*".to_string()));
    }
    if !is_simple_matcher_pattern(trimmed) {
        regex::Regex::new(trimmed).map_err(|err| err.to_string())?;
    }
    Ok(Some(trimmed.to_string()))
}

fn normalize_handler(
    event: HookEventName,
    handler: &HookHandlerConfig,
    source_path: &Path,
    warnings: &mut Vec<String>,
) -> Result<NormalizedHook, String> {
    let on_failure = handler.on_failure();
    let status_message = handler
        .status_message()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string);

    match handler {
        HookHandlerConfig::Command {
            command,
            command_windows,
            timeout_sec,
            is_async,
            additional_context_limit,
            ..
        } => {
            if command.trim().is_empty()
                && command_windows
                    .as_deref()
                    .is_none_or(|win| win.trim().is_empty())
            {
                return Err("hook command must not be empty".to_string());
            }
            let runs_async = normalize_async(event, *is_async, source_path, warnings);
            validate_on_failure(event, runs_async, on_failure)?;
            let timeout_sec = normalize_command_timeout(event, *timeout_sec, source_path, warnings);
            let limit = normalize_context_limit(
                event,
                false,
                *additional_context_limit,
                source_path,
                warnings,
            );
            Ok(NormalizedHook {
                timeout_sec,
                status_message,
                on_failure,
                spec: NormalizedHandlerSpec::Command {
                    command: command.clone(),
                    command_windows: command_windows.clone(),
                    is_async: runs_async,
                    additional_context_limit: limit,
                },
            })
        }
        HookHandlerConfig::McpTool {
            server,
            tool,
            input,
            timeout_sec,
            is_async,
            additional_context_limit,
            ..
        } => {
            if server.trim().is_empty() || tool.trim().is_empty() {
                return Err("MCP tool hook server and tool must not be empty".to_string());
            }
            let runs_async = normalize_async(event, *is_async, source_path, warnings);
            validate_on_failure(event, runs_async, on_failure)?;
            let timeout_sec = normalize_command_timeout(event, *timeout_sec, source_path, warnings);
            let limit = normalize_context_limit(
                event,
                true,
                *additional_context_limit,
                source_path,
                warnings,
            );
            Ok(NormalizedHook {
                timeout_sec,
                status_message,
                on_failure,
                spec: NormalizedHandlerSpec::McpTool {
                    server: server.trim().to_string(),
                    tool: tool.trim().to_string(),
                    input: input.clone(),
                    is_async: runs_async,
                    additional_context_limit: limit,
                },
            })
        }
        HookHandlerConfig::Prompt {
            prompt,
            model,
            timeout_sec,
            ..
        } => {
            if prompt.trim().is_empty() {
                return Err("prompt hook prompt must not be empty".to_string());
            }
            validate_on_failure(event, false, on_failure)?;
            let timeout_sec = normalize_llm_timeout(
                event,
                *timeout_sec,
                PROMPT_DEFAULT_TIMEOUT_SEC,
                PROMPT_MAX_TIMEOUT_SEC,
                source_path,
                warnings,
            );
            Ok(NormalizedHook {
                timeout_sec,
                status_message,
                on_failure,
                spec: NormalizedHandlerSpec::Prompt {
                    prompt: prompt.trim().to_string(),
                    model: model
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                },
            })
        }
        HookHandlerConfig::Agent {
            prompt,
            model,
            timeout_sec,
            max_steps,
            ..
        } => {
            if prompt.trim().is_empty() {
                return Err("agent hook prompt must not be empty".to_string());
            }
            validate_on_failure(event, false, on_failure)?;
            let timeout_sec = normalize_llm_timeout(
                event,
                *timeout_sec,
                AGENT_DEFAULT_TIMEOUT_SEC,
                AGENT_MAX_TIMEOUT_SEC,
                source_path,
                warnings,
            );
            let steps = normalize_agent_max_steps(*max_steps, source_path, warnings);
            Ok(NormalizedHook {
                timeout_sec,
                status_message,
                on_failure,
                spec: NormalizedHandlerSpec::Agent {
                    prompt: prompt.trim().to_string(),
                    model: model
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    max_steps: steps,
                },
            })
        }
    }
}

fn validate_on_failure(
    event: HookEventName,
    runs_async: bool,
    on_failure: HookFailurePolicy,
) -> Result<(), String> {
    if on_failure == HookFailurePolicy::Block && (runs_async || !event.supports_blocking()) {
        return Err(
            "onFailure:block requires a synchronous hook that supports blocking".to_string(),
        );
    }
    Ok(())
}

fn normalize_async(
    event: HookEventName,
    is_async: bool,
    source_path: &Path,
    warnings: &mut Vec<String>,
) -> bool {
    if is_async && !event.supports_async() {
        warnings.push(format!(
            "running async {} hook synchronously in {}",
            event.label(),
            source_path.display()
        ));
        return false;
    }
    is_async
}

fn normalize_command_timeout(
    event: HookEventName,
    configured: Option<u64>,
    source_path: &Path,
    warnings: &mut Vec<String>,
) -> u64 {
    if matches!(event, HookEventName::SessionEnd | HookEventName::Interrupt) {
        let raw = configured.unwrap_or(SHORT_EVENT_DEFAULT_TIMEOUT_SEC);
        let clamped = raw.clamp(1, SHORT_EVENT_MAX_TIMEOUT_SEC);
        if clamped != raw {
            warnings.push(format!(
                "clamping {} hook timeout from {raw}s to {clamped}s in {}",
                event.label(),
                source_path.display()
            ));
        }
        return clamped;
    }
    match configured {
        Some(0) => {
            warnings.push(format!(
                "raising {} hook timeout from 0s to 1s in {}",
                event.label(),
                source_path.display()
            ));
            1
        }
        Some(sec) => sec,
        None => DEFAULT_HOOK_TIMEOUT_SEC,
    }
}

fn normalize_llm_timeout(
    event: HookEventName,
    configured: Option<u64>,
    default_sec: u64,
    max_sec: u64,
    source_path: &Path,
    warnings: &mut Vec<String>,
) -> u64 {
    let effective_max = if matches!(event, HookEventName::SessionEnd | HookEventName::Interrupt) {
        SHORT_EVENT_MAX_TIMEOUT_SEC
    } else {
        max_sec
    };
    let effective_default = if matches!(event, HookEventName::SessionEnd | HookEventName::Interrupt)
    {
        SHORT_EVENT_DEFAULT_TIMEOUT_SEC
    } else {
        default_sec
    };
    let raw = configured.unwrap_or(effective_default);
    let clamped = raw.clamp(1, effective_max);
    if clamped != raw {
        warnings.push(format!(
            "clamping {} LLM hook timeout from {raw}s to {clamped}s in {}",
            event.label(),
            source_path.display()
        ));
    }
    clamped
}

fn normalize_agent_max_steps(
    configured: Option<usize>,
    source_path: &Path,
    warnings: &mut Vec<String>,
) -> usize {
    let raw = configured.unwrap_or(AGENT_DEFAULT_MAX_STEPS);
    let clamped = raw.clamp(1, AGENT_MAX_STEPS_LIMIT);
    if clamped != raw {
        warnings.push(format!(
            "clamping agent hook maxSteps from {raw} to {clamped} in {}",
            source_path.display()
        ));
    }
    clamped
}

fn normalize_context_limit(
    event: HookEventName,
    is_mcp: bool,
    configured: Option<usize>,
    source_path: &Path,
    warnings: &mut Vec<String>,
) -> Option<usize> {
    if !event.supports_additional_context() {
        if configured.is_some() {
            warnings.push(format!(
                "ignoring additionalContextLimit on {} hook in {}",
                event.label(),
                source_path.display()
            ));
        }
        return None;
    }
    match configured {
        Some(0) => None,
        Some(limit) if is_mcp => {
            let clamped = limit.clamp(1, MAX_MCP_ADDITIONAL_CONTEXT_LIMIT);
            if clamped != limit {
                warnings.push(format!(
                    "clamping MCP hook additionalContextLimit from {limit} to {clamped} in {}",
                    source_path.display()
                ));
            }
            Some(clamped)
        }
        Some(limit) => Some(limit),
        None => Some(DEFAULT_ADDITIONAL_CONTEXT_LIMIT),
    }
}

fn finalize_review_summary(report: &mut DiscoveryReport) {
    let pending: BTreeMap<&str, &str> = report
        .entries
        .iter()
        .filter(|entry| {
            entry.source == HookSource::Repo && entry.trust_status != HookTrustStatus::Trusted
        })
        .map(|entry| (entry.key.as_str(), entry.content_hash.as_str()))
        .collect();
    report.pending_review_count = pending.len();
    if pending.is_empty() {
        report.pending_review_fingerprint = None;
        return;
    }
    let bytes = serde_json::to_vec(&pending).unwrap_or_default();
    let digest = Sha256::digest(bytes);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    report.pending_review_fingerprint = Some(out);
}

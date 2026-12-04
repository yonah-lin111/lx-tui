//! 外部 Agent CLI 与 ACP 适配器的本机离线状态探测与版本解析。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use crate::chat::hybrid::find_spec;
use crate::detect::{AgentKind, launch_names};
use crate::platform::{
    InstallSource, configure_background_pipe_command, configure_isolated_process_group,
    find_executable, force_kill_process_group, infer_install_source, install_command_spec,
    update_command_spec,
};

use super::remote::RemoteVersionInfo;
use super::{AgentCardView, ComponentStatusView, InstallTargetId, ManagedAgentId};

/// 单次 `--version` 探测子进程超时（防止异常二进制挂起）。
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// 本地组件原始探测结果（用于组装卡片及构造同源更新命令）。
#[derive(Debug, Clone)]
pub struct LocalTargetProbe {
    pub target: InstallTargetId,
    pub installed: bool,
    pub command: Option<String>,
    pub binary_path: Option<PathBuf>,
    pub install_source: Option<InstallSource>,
    pub current_version: Option<String>,
}

/// 某组件的 PATH 候选命令表。
pub fn target_launch_names(target: InstallTargetId) -> &'static [&'static str] {
    match target {
        InstallTargetId::OpenCode => launch_names(AgentKind::OpenCode),
        InstallTargetId::Codex => launch_names(AgentKind::Codex),
        InstallTargetId::CodexAcp => find_spec("codex")
            .map(|s| s.acp_launch_names)
            .unwrap_or(&["codex-acp"]),
        InstallTargetId::Claude => launch_names(AgentKind::Claude),
        InstallTargetId::ClaudeAgentAcp => find_spec("claude")
            .map(|s| s.acp_launch_names)
            .unwrap_or(&["claude-agent-acp"]),
        InstallTargetId::Agy => launch_names(AgentKind::Antigravity),
    }
}

/// 并发探测单个安装目标的本机安装与版本状态。
pub async fn probe_single_target(target: InstallTargetId) -> LocalTargetProbe {
    let names = target_launch_names(target);
    let found = tokio::task::spawn_blocking(move || find_executable(names))
        .await
        .ok()
        .flatten();
    let Some((command, binary_path)) = found else {
        return LocalTargetProbe {
            target,
            installed: false,
            command: None,
            binary_path: None,
            install_source: None,
            current_version: None,
        };
    };
    let path_for_source = binary_path.clone();
    let install_source =
        tokio::task::spawn_blocking(move || infer_install_source(&path_for_source))
            .await
            .ok();
    let current_version = probe_local_version(target, &binary_path).await;
    LocalTargetProbe {
        target,
        installed: true,
        command: Some(command),
        binary_path: Some(binary_path),
        install_source,
        current_version,
    }
}

/// 并发探测全部 6 个本机组件，并合并远端缓存与活跃 Job 状态生成 4 张卡片。
pub async fn detect_all_agents(
    remote_entries: &HashMap<InstallTargetId, RemoteVersionInfo>,
    active_jobs: &HashMap<InstallTargetId, String>,
) -> Vec<AgentCardView> {
    let (p_opencode, p_codex, p_codex_acp, p_claude, p_claude_acp, p_agy) = tokio::join!(
        probe_single_target(InstallTargetId::OpenCode),
        probe_single_target(InstallTargetId::Codex),
        probe_single_target(InstallTargetId::CodexAcp),
        probe_single_target(InstallTargetId::Claude),
        probe_single_target(InstallTargetId::ClaudeAgentAcp),
        probe_single_target(InstallTargetId::Agy),
    );
    let mut probes = HashMap::with_capacity(6);
    for probe in [
        p_opencode,
        p_codex,
        p_codex_acp,
        p_claude,
        p_claude_acp,
        p_agy,
    ] {
        probes.insert(probe.target, probe);
    }

    ManagedAgentId::ALL
        .iter()
        .map(|&agent| build_card(agent, &probes, remote_entries, active_jobs))
        .collect()
}

fn build_card(
    agent: ManagedAgentId,
    probes: &HashMap<InstallTargetId, LocalTargetProbe>,
    remote_entries: &HashMap<InstallTargetId, RemoteVersionInfo>,
    active_jobs: &HashMap<InstallTargetId, String>,
) -> AgentCardView {
    let cli = build_component_view(agent.cli_target(), probes, remote_entries, active_jobs);
    let adapter = agent
        .adapter_target()
        .map(|target| build_component_view(target, probes, remote_entries, active_jobs));
    let hybrid_ready = match &adapter {
        Some(adp) => adp.installed,
        None => cli.installed,
    };
    AgentCardView {
        id: agent.as_str(),
        display_name: agent.display_name(),
        description: agent.description(),
        acp_mode: agent.acp_mode(),
        acp_type_label: agent.acp_type_label(),
        acp_type_detail: agent.acp_type_detail(),
        hybrid_ready,
        cli,
        adapter,
    }
}

fn build_component_view(
    target: InstallTargetId,
    probes: &HashMap<InstallTargetId, LocalTargetProbe>,
    remote_entries: &HashMap<InstallTargetId, RemoteVersionInfo>,
    active_jobs: &HashMap<InstallTargetId, String>,
) -> ComponentStatusView {
    let probe = probes.get(&target);
    let installed = probe.is_some_and(|p| p.installed);
    let command = probe.and_then(|p| p.command.clone());
    let binary_path = probe.and_then(|p| p.binary_path.as_deref());
    let install_source = probe.and_then(|p| p.install_source);
    let current_version = probe.and_then(|p| p.current_version.clone());

    let remote = remote_entries.get(&target);
    let latest_version = remote.and_then(|r| r.latest_version.clone());
    let remote_status = remote.map_or("idle", |r| r.status);
    let remote_error = remote.and_then(|r| r.error.clone());
    let update_available = match (current_version.as_deref(), latest_version.as_deref()) {
        (Some(cur), Some(lat)) => is_newer_version(cur, lat),
        _ => false,
    };

    let install_cmd = install_command_spec(target).display;
    let update_cmd =
        update_command_spec(target, binary_path, command.as_deref(), install_source).display;

    ComponentStatusView {
        target_id: target.as_str(),
        label: target.label(),
        installed,
        command,
        binary_path: binary_path.map(|p| p.to_string_lossy().into_owned()),
        install_source: install_source.map(InstallSource::as_str),
        current_version,
        latest_version,
        update_available,
        remote_status,
        remote_error,
        install_command: install_cmd,
        update_command: update_cmd,
        active_job_id: active_jobs.get(&target).cloned(),
    }
}

async fn probe_local_version(target: InstallTargetId, binary_path: &Path) -> Option<String> {
    // npm ACP 适配器优先直接读同目录包的 package.json（零子进程开销、毫秒级）。
    if matches!(
        target,
        InstallTargetId::CodexAcp | InstallTargetId::ClaudeAgentAcp
    ) {
        let path_owned = binary_path.to_path_buf();
        let pkg_ver = tokio::task::spawn_blocking(move || read_npm_adapter_version(&path_owned))
            .await
            .ok()
            .flatten();
        if pkg_ver.is_some() {
            return pkg_ver;
        }
    }
    run_version_flag(binary_path).await
}

/// 沿符号链接规范路径向上查找 npm 包的 `package.json` 版本号。
pub(crate) fn read_npm_adapter_version(binary_path: &Path) -> Option<String> {
    let resolved = std::fs::canonicalize(binary_path).ok()?;
    let mut dir = resolved.parent();
    for _ in 0..4 {
        let Some(current) = dir else {
            break;
        };
        let pkg_path = current.join("package.json");
        if pkg_path.is_file()
            && let Ok(raw) = std::fs::read_to_string(&pkg_path)
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw)
            && let Some(ver) = json.get("version").and_then(serde_json::Value::as_str)
            && let Some(parsed) = extract_semver(ver)
        {
            return Some(parsed);
        }
        dir = current.parent();
    }
    None
}

async fn run_version_flag(binary_path: &Path) -> Option<String> {
    use tokio::io::AsyncReadExt;

    let mut cmd = tokio::process::Command::new(binary_path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_background_pipe_command(&mut cmd);
    configure_isolated_process_group(&mut cmd);

    let mut child = cmd.spawn().ok()?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let mut out = Vec::new();
    let mut err = Vec::new();

    let res = tokio::time::timeout(VERSION_PROBE_TIMEOUT, async {
        let read_out = async {
            if let Some(ref mut p) = stdout_pipe {
                let _ = p.read_to_end(&mut out).await;
            }
        };
        let read_err = async {
            if let Some(ref mut p) = stderr_pipe {
                let _ = p.read_to_end(&mut err).await;
            }
        };
        let (_, _, wait) = tokio::join!(read_out, read_err, child.wait());
        wait
    })
    .await;

    let Ok(Ok(status)) = res else {
        force_kill_process_group(&mut child);
        let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
        return None;
    };
    if !status.success() && out.is_empty() {
        return None;
    }
    let combined = if out.is_empty() {
        String::from_utf8_lossy(&err).into_owned()
    } else {
        String::from_utf8_lossy(&out).into_owned()
    };
    extract_semver(&combined)
}

/// 从 CLI 输出中提取首个合法 semver（如 `codex-cli 0.167.1` -> `0.167.1`，`opencode v2.4.3` -> `2.4.3`）。
pub fn extract_semver(raw: &str) -> Option<String> {
    for token in raw.split(|c: char| {
        c.is_whitespace() || matches!(c, '(' | ')' | ',' | '[' | ']' | '"' | '\'' | '=' | ':')
    }) {
        let trimmed = token
            .trim()
            .trim_end_matches(['.', ';', '!', '?'])
            .trim_start_matches(['v', 'V']);
        if trimmed.is_empty() {
            continue;
        }
        // 剥离 SemVer `+build` 元数据（不参与版本比较）。
        let without_build = trimmed.split_once('+').map_or(trimmed, |(left, _)| left);
        let (core, pre) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_build, None),
        };
        let mut parts = core.split('.');
        let (Some(maj), Some(min), Some(pat), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if [maj, min, pat]
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            && maj.parse::<u64>().is_ok()
            && min.parse::<u64>().is_ok()
            && pat.parse::<u64>().is_ok()
        {
            return Some(match pre {
                Some(p) if !p.is_empty() => format!("{maj}.{min}.{pat}-{p}"),
                _ => format!("{maj}.{min}.{pat}"),
            });
        }
    }
    None
}

/// 比较两个 semver，`latest > current` 返回 `true`（遵循 SemVer 2.0 预发布标识符比较）。
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let Some(cur) = parse_semver_key(current) else {
        return false;
    };
    let Some(lat) = parse_semver_key(latest) else {
        return false;
    };
    lat > cur
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreIdentifier {
    Numeric(u64),
    Alpha(String),
}

impl Ord for PreIdentifier {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            // SemVer 2.0: numeric identifiers always have lower precedence than non-numeric.
            (Self::Numeric(_), Self::Alpha(_)) => Ordering::Less,
            (Self::Alpha(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::Alpha(a), Self::Alpha(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdentifier {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SemverKey {
    major: u64,
    minor: u64,
    patch: u64,
    /// 正式版（true）恒大于同主次修订的 prerelease（false）。
    is_stable: bool,
    pre: Vec<PreIdentifier>,
}

fn parse_semver_key(raw: &str) -> Option<SemverKey> {
    let clean = extract_semver(raw)?;
    let (core, pre) = match clean.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (clean.as_str(), None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    let pre_parts = pre
        .map(|raw_pre| {
            raw_pre
                .split('.')
                .map(|seg| match seg.parse::<u64>() {
                    Ok(n) if seg.bytes().all(|b| b.is_ascii_digit()) => PreIdentifier::Numeric(n),
                    _ => PreIdentifier::Alpha(seg.to_string()),
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Some(SemverKey {
        major,
        minor,
        patch,
        is_stable: pre.is_none(),
        pre: pre_parts,
    })
}

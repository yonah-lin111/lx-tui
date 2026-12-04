use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc;

use super::detect::{extract_semver, is_newer_version, read_npm_adapter_version};
use super::jobs::{AgentJobManager, strip_ansi_line};
use super::{AgentActionKind, InstallTargetId, ManagedAgentId};
use crate::platform::{
    InstallSource, infer_install_source, install_command_spec, update_command_spec,
};
use crate::settings::service::SettingsEvent;

fn temp_dir(name: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("lx-settings-agents-{name}-{nanos}"));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn extract_semver_parses_real_cli_outputs_and_rejects_garbage() {
    assert_eq!(
        extract_semver("codex-cli 0.167.1").as_deref(),
        Some("0.167.1")
    );
    assert_eq!(
        extract_semver("2.1.331 (Claude Code)").as_deref(),
        Some("2.1.331")
    );
    assert_eq!(
        extract_semver("opencode v2.4.3\n").as_deref(),
        Some("2.4.3")
    );
    assert_eq!(extract_semver("1.5.9").as_deref(), Some("1.5.9"));
    assert_eq!(
        extract_semver("v0.174.0-alpha.1").as_deref(),
        Some("0.174.0-alpha.1")
    );
    assert_eq!(extract_semver("no version here"), None);
    assert_eq!(extract_semver("1.2"), None);
}

#[test]
fn is_newer_version_handles_major_minor_patch_and_prerelease() {
    assert!(is_newer_version("0.167.1", "0.174.0"));
    assert!(is_newer_version("v1.5.9", "1.6.0"));
    assert!(is_newer_version("2.4.3", "3.0.0"));
    assert!(is_newer_version("1.0.0-alpha.1", "1.0.0"));
    assert!(!is_newer_version("1.0.0", "1.0.0-alpha.1"));
    assert!(!is_newer_version("2.4.3", "2.4.3"));
    assert!(!is_newer_version("2.4.3", "1.9.9"));
    assert!(!is_newer_version("invalid", "1.0.0"));
}

#[test]
fn infer_install_source_and_update_commands_respect_package_manager() {
    assert_eq!(
        infer_install_source(Path::new(
            "/Users/demo/.nvm/versions/node/v24.22.3/bin/codex"
        )),
        InstallSource::Npm
    );
    assert_eq!(
        infer_install_source(Path::new(
            "/usr/local/lib/node_modules/@openai/codex/bin.js"
        )),
        InstallSource::Npm
    );
    assert_eq!(
        infer_install_source(Path::new("/opt/homebrew/bin/opencode")),
        InstallSource::Homebrew
    );
    assert_eq!(
        infer_install_source(Path::new("/Users/demo/.local/bin/claude")),
        InstallSource::Native
    );

    let codex_npm_update = update_command_spec(
        InstallTargetId::Codex,
        Some(Path::new("/Users/demo/.nvm/versions/node/v24/bin/codex")),
        Some("codex"),
        Some(InstallSource::Npm),
    );
    assert_eq!(
        codex_npm_update.display,
        "npm install -g @openai/codex@latest"
    );

    let claude_native_update = update_command_spec(
        InstallTargetId::Claude,
        Some(Path::new("/Users/demo/.local/bin/claude")),
        Some("claude"),
        Some(InstallSource::Native),
    );
    assert_eq!(claude_native_update.display, "claude update");

    let opencode_update = update_command_spec(
        InstallTargetId::OpenCode,
        Some(Path::new("/usr/local/bin/opencode")),
        Some("opencode"),
        Some(InstallSource::Native),
    );
    assert_eq!(opencode_update.display, "opencode upgrade");

    let codex_acp_install = install_command_spec(InstallTargetId::CodexAcp);
    assert_eq!(
        codex_acp_install.display,
        "npm install -g @agentclientprotocol/codex-acp@latest"
    );
    assert_eq!(ManagedAgentId::ALL.len(), 4);
    assert_eq!(InstallTargetId::ALL.len(), 6);
}

#[test]
fn read_npm_adapter_version_reads_package_json_without_spawning() {
    let dir = temp_dir("pkg-ver");
    let pkg_dir = dir.join("node_modules/@agentclientprotocol/codex-acp");
    let bin_dir = pkg_dir.join("bin");
    std::fs::create_dir_all(&bin_dir).expect("mkdirs");
    std::fs::write(
        pkg_dir.join("package.json"),
        r#"{"name":"@agentclientprotocol/codex-acp","version":"2.13.0"}"#,
    )
    .expect("write package.json");
    let bin = bin_dir.join("codex-acp.js");
    std::fs::write(&bin, "#!/usr/bin/env node\n").expect("write bin");

    assert_eq!(read_npm_adapter_version(&bin).as_deref(), Some("2.13.0"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn strip_ansi_line_removes_escape_sequences() {
    let raw = "\x1b[32madded 1 package\x1b[0m\tOK";
    assert_eq!(strip_ansi_line(raw), "added 1 package OK");
}

#[tokio::test]
async fn job_manager_runs_command_blocks_conflict_and_cancels() {
    let manager = Arc::new(AgentJobManager::new());
    let (tx, mut rx) = mpsc::unbounded_channel::<SettingsEvent>();

    // 1. 通过真实短进程测试成功完成与 `InstalledAgentsChanged` 事件投递。
    #[cfg(not(windows))]
    let ok_spec = crate::platform::AgentCommandSpec {
        display: "echo ok".to_string(),
        program: "sh".to_string(),
        args: vec!["-c".to_string(), "echo hello-agent".to_string()],
        required_bins: vec!["sh"],
    };
    #[cfg(windows)]
    let ok_spec = crate::platform::AgentCommandSpec {
        display: "cmd /c echo ok".to_string(),
        program: "cmd".to_string(),
        args: vec!["/C".to_string(), "echo hello-agent".to_string()],
        required_bins: vec!["cmd"],
    };

    let job = manager
        .start_job_with_spec(
            InstallTargetId::Agy,
            AgentActionKind::Install,
            ok_spec,
            tx.clone(),
        )
        .expect("start ok job");
    assert_eq!(job.status, "running");

    // 轮询直到成功终态。
    let mut final_job = None;
    for _ in 0..40 {
        if let Some((polled, cards)) = manager.get_job(&job.id).await
            && polled.status != "running"
        {
            assert!(cards.is_some());
            final_job = Some(polled);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let final_job = final_job.expect("job finished");
    assert_eq!(final_job.status, "succeeded");
    assert!(
        final_job
            .log_lines
            .iter()
            .any(|l| l.contains("hello-agent"))
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(SettingsEvent::InstalledAgentsChanged)
    ));

    // 2. 启动长任务测试同目标互斥冲突与取消流程。
    #[cfg(not(windows))]
    let long_spec = crate::platform::AgentCommandSpec {
        display: "sleep 30".to_string(),
        program: "sh".to_string(),
        args: vec!["-c".to_string(), "echo started; sleep 30".to_string()],
        required_bins: vec!["sh"],
    };
    #[cfg(windows)]
    let long_spec = crate::platform::AgentCommandSpec {
        display: "timeout".to_string(),
        program: "powershell.exe".to_string(),
        args: vec![
            "-NoProfile".to_string(),
            "-Command".to_string(),
            "Start-Sleep -Seconds 30".to_string(),
        ],
        required_bins: vec!["powershell.exe"],
    };

    let long_job = manager
        .start_job_with_spec(
            InstallTargetId::CodexAcp,
            AgentActionKind::Install,
            long_spec.clone(),
            tx.clone(),
        )
        .expect("start long job");
    let conflict = manager.start_job_with_spec(
        InstallTargetId::CodexAcp,
        AgentActionKind::Install,
        long_spec,
        tx,
    );
    assert!(matches!(conflict, Err(super::JobStartError::Conflict(_))));

    tokio::time::sleep(Duration::from_millis(80)).await;
    let cancelled_req = manager.cancel_job(&long_job.id).expect("cancel job");
    assert_eq!(cancelled_req.id, long_job.id);

    let mut cancelled_done = None;
    for _ in 0..40 {
        if let Some((polled, _)) = manager.get_job(&long_job.id).await
            && polled.status != "running"
        {
            cancelled_done = Some(polled);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let cancelled_done = cancelled_done.expect("cancelled job finished");
    assert_eq!(cancelled_done.status, "cancelled");
}

#[test]
fn semver_prerelease_numeric_and_build_metadata_and_windows_sources() {
    // SemVer 2.0 数值预发布比较：alpha.2 < alpha.10，且剥离 +build 与标点。
    assert!(is_newer_version("1.2.3-alpha.2", "1.2.3-alpha.10"));
    assert!(!is_newer_version("1.2.3-alpha.10", "1.2.3-alpha.2"));
    assert_eq!(
        extract_semver("version=\"v2.3.4+build.99\"."),
        Some("2.3.4".to_string())
    );
    assert_eq!(
        extract_semver("codex:1.0.0-beta.1+sha.abc;"),
        Some("1.0.0-beta.1".to_string())
    );

    // Windows 反斜杠路径、nodejs .cmd shim、pnpm 与 Homebrew Caskroom 识别。
    assert_eq!(
        infer_install_source(Path::new(r"C:\Program Files\nodejs\codex.cmd")),
        InstallSource::Npm
    );
    assert_eq!(
        infer_install_source(Path::new(r"C:\Users\me\AppData\Roaming\npm\codex.cmd")),
        InstallSource::Npm
    );
    assert_eq!(
        infer_install_source(Path::new("/Users/me/.local/share/pnpm/codex")),
        InstallSource::Npm
    );
    assert_eq!(
        infer_install_source(Path::new("/opt/homebrew/Caskroom/opencode/2.0/opencode")),
        InstallSource::Homebrew
    );

    // OSC 序列与 \r 覆写清洗。
    assert_eq!(
        strip_ansi_line("\x1b]8;;https://example.com\x07link\x1b]8;;\x07"),
        "link"
    );
    assert_eq!(
        strip_ansi_line("downloading 10%\rdownloading 50%\rdownloaded 100%\r\n"),
        "downloaded 100%"
    );
}

#[tokio::test]
async fn shutdown_all_terminates_running_agent_job() {
    let manager = Arc::new(AgentJobManager::new());
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();

    #[cfg(not(windows))]
    let spec = crate::platform::AgentCommandSpec {
        display: "sleep 30".to_string(),
        program: "sh".to_string(),
        args: vec!["-c".to_string(), "sleep 30".to_string()],
        required_bins: vec!["sh"],
    };
    #[cfg(windows)]
    let spec = crate::platform::AgentCommandSpec {
        display: "timeout".to_string(),
        program: "powershell.exe".to_string(),
        args: vec![
            "-NoProfile".to_string(),
            "-Command".to_string(),
            "Start-Sleep -Seconds 30".to_string(),
        ],
        required_bins: vec!["powershell.exe"],
    };

    let job = manager
        .start_job_with_spec(
            InstallTargetId::ClaudeAgentAcp,
            AgentActionKind::Install,
            spec,
            tx,
        )
        .expect("start job");
    tokio::time::sleep(Duration::from_millis(80)).await;
    manager.shutdown_all();

    let mut finished = None;
    for _ in 0..40 {
        if let Some((polled, _)) = manager.get_job(&job.id).await
            && polled.status != "running"
        {
            finished = Some(polled);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let finished = finished.expect("job must terminate promptly on shutdown_all");
    assert_ne!(finished.status, "running");
}

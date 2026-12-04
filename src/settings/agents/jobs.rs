//! 后台安装/更新任务管理器：同目标互斥、实时环形日志、300s 超时与隔离进程组取消。

use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use crate::platform::{
    AgentCommandSpec, configure_background_pipe_command, configure_isolated_process_group,
    find_executable, force_kill_process_group, force_kill_process_group_pid, install_command_spec,
    update_command_spec,
};
use crate::settings::service::SettingsEvent;

use super::detect::{detect_all_agents, probe_single_target};
use super::remote::{RemoteVersionCache, check_all_remote_versions, current_unix_ms};
use super::{AgentActionKind, AgentCardView, AgentJobView, InstallTargetId};

/// 单次安装/更新任务最大执行时长。
const JOB_TIMEOUT: Duration = Duration::from_secs(300);
/// 日志环形缓冲最多保留行数。
const MAX_LOG_LINES: usize = 400;
/// 日志环形缓冲最大字节数（约 64 KiB）。
const MAX_LOG_BYTES: usize = 64 * 1024;
/// 最多保留已完成历史 Job 数量。
const MAX_RETAINED_DONE_JOBS: usize = 20;

static NEXT_JOB_SEQ: AtomicU64 = AtomicU64::new(1);

/// 启动安装/更新任务的错误类型。
#[derive(Debug)]
pub enum JobStartError {
    Conflict(String),
    MissingPrerequisite(String),
}

struct AgentJobRecord {
    id: String,
    target: InstallTargetId,
    action: AgentActionKind,
    command_display: String,
    status: &'static str,
    exit_code: Option<i32>,
    error: Option<String>,
    logs: VecDeque<String>,
    log_bytes: usize,
    started_at: Instant,
    started_at_ms: i64,
    finished_at_ms: Option<i64>,
    elapsed_ms: i64,
    cancel_tx: Option<oneshot::Sender<()>>,
    child_pid: Option<u32>,
}

impl AgentJobRecord {
    fn push_line(&mut self, raw: &str) {
        let cleaned = strip_ansi_line(raw);
        if cleaned.is_empty() {
            return;
        }
        let line_len = cleaned.len() + 1;
        while self.logs.len() >= MAX_LOG_LINES
            || (!self.logs.is_empty() && self.log_bytes + line_len > MAX_LOG_BYTES)
        {
            if let Some(dropped) = self.logs.pop_front() {
                self.log_bytes = self.log_bytes.saturating_sub(dropped.len() + 1);
            }
        }
        self.log_bytes += line_len;
        self.logs.push_back(cleaned);
    }

    fn to_view(&self) -> AgentJobView {
        let elapsed_ms = if self.finished_at_ms.is_some() {
            self.elapsed_ms
        } else {
            i64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(i64::MAX)
        };
        AgentJobView {
            id: self.id.clone(),
            target_id: self.target.as_str(),
            action: self.action.as_str(),
            command_display: self.command_display.clone(),
            status: self.status,
            exit_code: self.exit_code,
            error: self.error.clone(),
            log_lines: self.logs.iter().cloned().collect(),
            started_at_ms: self.started_at_ms,
            finished_at_ms: self.finished_at_ms,
            elapsed_ms,
        }
    }
}

/// 管理 Web Settings `Agents` 页的本机探测、远端缓存与安装/更新 Job。
pub struct AgentJobManager {
    jobs: Mutex<HashMap<String, Arc<Mutex<AgentJobRecord>>>>,
    running_by_target: Mutex<HashMap<InstallTargetId, String>>,
    remote_cache: Mutex<RemoteVersionCache>,
}

impl Default for AgentJobManager {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentJobManager {
    pub fn new() -> Self {
        Self {
            jobs: Mutex::new(HashMap::new()),
            running_by_target: Mutex::new(HashMap::new()),
            remote_cache: Mutex::new(RemoteVersionCache::default()),
        }
    }

    /// 即时纯本地探测 4 张卡片并附带缓存的远端版本与活跃 Job。
    pub async fn snapshot(&self) -> (Vec<AgentCardView>, Vec<AgentJobView>) {
        let remote = self
            .remote_cache
            .lock()
            .map(|c| c.snapshot())
            .unwrap_or_default();
        let active_jobs = self.active_job_map();
        let cards = detect_all_agents(&remote, &active_jobs).await;
        let jobs = self.recent_job_views();
        (cards, jobs)
    }

    /// 异步并发检查全部远端最新版本并返回最新卡片快照。
    pub async fn check_updates(&self, force: bool) -> (Vec<AgentCardView>, i64) {
        let (remote, checked_at_ms) = check_all_remote_versions(force, &self.remote_cache).await;
        let active_jobs = self.active_job_map();
        let cards = detect_all_agents(&remote, &active_jobs).await;
        (cards, checked_at_ms)
    }

    /// 查询单个 Job；若任务已结束则同时附带刷新后的卡片视图。
    pub async fn get_job(
        &self,
        job_id: &str,
    ) -> Option<(AgentJobView, Option<Vec<AgentCardView>>)> {
        let record = {
            let guard = self.jobs.lock().ok()?;
            guard.get(job_id).cloned()?
        };
        let view = record.lock().ok()?.to_view();
        let cards = if view.status != "running" {
            let (cards, _) = self.snapshot().await;
            Some(cards)
        } else {
            None
        };
        Some((view, cards))
    }

    /// 取消运行中的任务（触发隔离进程组强杀）。
    pub fn cancel_job(&self, job_id: &str) -> Option<AgentJobView> {
        let record = {
            let guard = self.jobs.lock().ok()?;
            guard.get(job_id).cloned()?
        };
        let mut guard = record.lock().ok()?;
        if let Some(tx) = guard.cancel_tx.take() {
            let _ = tx.send(());
        }
        Some(guard.to_view())
    }

    /// 退出前终止所有运行中的安装/更新后台任务并强杀隔离进程组（幂等）。
    pub fn shutdown_all(&self) {
        if let Ok(mut running) = self.running_by_target.lock() {
            running.clear();
        }
        let records: Vec<Arc<Mutex<AgentJobRecord>>> = self
            .jobs
            .lock()
            .ok()
            .map(|guard| guard.values().cloned().collect())
            .unwrap_or_default();
        for record in records {
            if let Ok(mut guard) = record.lock() {
                if let Some(tx) = guard.cancel_tx.take() {
                    let _ = tx.send(());
                }
                if let Some(pid) = guard.child_pid.take() {
                    force_kill_process_group_pid(pid);
                }
            }
        }
    }

    /// 启动安装/更新后台任务（含快速互斥检查、前置依赖校验与隔离进程组运行）。
    pub async fn start_job(
        self: &Arc<Self>,
        target: InstallTargetId,
        action: AgentActionKind,
        sender: UnboundedSender<SettingsEvent>,
    ) -> Result<AgentJobView, JobStartError> {
        // 先行快速校验目标互斥，避免重复点击等待 3s 本地探测后才报 409。
        if let Ok(running) = self.running_by_target.lock()
            && let Some(existing) = running.get(&target)
        {
            return Err(JobStartError::Conflict(format!(
                "{} already has an active job ({existing})",
                target.as_str()
            )));
        }
        let spec = resolve_command_spec(target, action).await;
        let spec_check = spec.clone();
        tokio::task::spawn_blocking(move || check_required_bins(&spec_check))
            .await
            .map_err(|_| JobStartError::Conflict("bin check task failed".to_string()))??;
        self.start_job_with_spec_unchecked(target, action, spec, sender)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn start_job_with_spec(
        self: &Arc<Self>,
        target: InstallTargetId,
        action: AgentActionKind,
        spec: AgentCommandSpec,
        sender: UnboundedSender<SettingsEvent>,
    ) -> Result<AgentJobView, JobStartError> {
        check_required_bins(&spec)?;
        self.start_job_with_spec_unchecked(target, action, spec, sender)
    }

    fn start_job_with_spec_unchecked(
        self: &Arc<Self>,
        target: InstallTargetId,
        action: AgentActionKind,
        spec: AgentCommandSpec,
        sender: UnboundedSender<SettingsEvent>,
    ) -> Result<AgentJobView, JobStartError> {
        let job_id = format!("job_{}", NEXT_JOB_SEQ.fetch_add(1, Ordering::Relaxed));
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let now = Instant::now();
        let now_ms = current_unix_ms();

        let record = Arc::new(Mutex::new(AgentJobRecord {
            id: job_id.clone(),
            target,
            action,
            command_display: spec.display.clone(),
            status: "running",
            exit_code: None,
            error: None,
            logs: VecDeque::from([format!("$ {}", spec.display)]),
            log_bytes: spec.display.len() + 3,
            started_at: now,
            started_at_ms: now_ms,
            finished_at_ms: None,
            elapsed_ms: 0,
            cancel_tx: Some(cancel_tx),
            child_pid: None,
        }));

        {
            let mut running = self
                .running_by_target
                .lock()
                .map_err(|_| JobStartError::Conflict("job lock poisoned".to_string()))?;
            if let Some(existing) = running.get(&target) {
                return Err(JobStartError::Conflict(format!(
                    "{} already has an active job ({existing})",
                    target.as_str()
                )));
            }
            running.insert(target, job_id.clone());
        }

        if let Ok(mut jobs) = self.jobs.lock() {
            prune_finished_jobs(&mut jobs);
            jobs.insert(job_id.clone(), Arc::clone(&record));
        }

        let initial_view = record
            .lock()
            .map(|r| r.to_view())
            .map_err(|_| JobStartError::Conflict("job record poisoned".to_string()))?;

        let manager = Arc::clone(self);
        tokio::spawn(async move {
            run_job_task(manager, record, spec, cancel_rx, sender).await;
        });

        Ok(initial_view)
    }

    fn active_job_map(&self) -> HashMap<InstallTargetId, String> {
        self.running_by_target
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    fn recent_job_views(&self) -> Vec<AgentJobView> {
        let records: Vec<Arc<Mutex<AgentJobRecord>>> = self
            .jobs
            .lock()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default();
        let mut views: Vec<AgentJobView> = records
            .into_iter()
            .filter_map(|rec| rec.lock().ok().map(|r| r.to_view()))
            .collect();
        views.sort_by_key(|b| std::cmp::Reverse(b.started_at_ms));
        views
    }
}

async fn resolve_command_spec(
    target: InstallTargetId,
    action: AgentActionKind,
) -> AgentCommandSpec {
    match action {
        AgentActionKind::Install => install_command_spec(target),
        AgentActionKind::Update => {
            let probe = probe_single_target(target).await;
            if probe.installed {
                update_command_spec(
                    target,
                    probe.binary_path.as_deref(),
                    probe.command.as_deref(),
                    probe.install_source,
                )
            } else {
                install_command_spec(target)
            }
        }
    }
}

fn check_required_bins(spec: &AgentCommandSpec) -> Result<(), JobStartError> {
    for &bin in &spec.required_bins {
        if find_executable(&[bin]).is_none() {
            let hint = if bin.starts_with("npm") {
                format!("Missing required tool `{bin}` in PATH. Install Node.js (>= 22) first.")
            } else {
                format!("Missing required tool `{bin}` in PATH.")
            };
            return Err(JobStartError::MissingPrerequisite(hint));
        }
    }
    Ok(())
}

async fn run_job_task(
    manager: Arc<AgentJobManager>,
    record: Arc<Mutex<AgentJobRecord>>,
    spec: AgentCommandSpec,
    cancel_rx: oneshot::Receiver<()>,
    sender: UnboundedSender<SettingsEvent>,
) {
    let target = record.lock().map(|r| r.target).ok();
    let mut cmd = tokio::process::Command::new(&spec.program);
    cmd.args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_background_pipe_command(&mut cmd);
    configure_isolated_process_group(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(c) => {
            if let Ok(mut g) = record.lock() {
                g.child_pid = c.id();
            }
            c
        }
        Err(err) => {
            finish_job(
                &manager,
                &record,
                target,
                "failed",
                None,
                Some(format!("Failed to launch `{}`: {err}", spec.program)),
            );
            return;
        }
    };

    let stdout_task = child.stdout.take().map(|pipe| {
        let rec = Arc::clone(&record);
        tokio::spawn(read_pipe_lossy(pipe, rec))
    });
    let stderr_task = child.stderr.take().map(|pipe| {
        let rec = Arc::clone(&record);
        tokio::spawn(read_pipe_lossy(pipe, rec))
    });

    enum Outcome {
        Exited(std::io::Result<std::process::ExitStatus>),
        Cancelled,
        TimedOut,
    }

    let outcome = tokio::select! {
        res = child.wait() => Outcome::Exited(res),
        _ = cancel_rx => Outcome::Cancelled,
        _ = tokio::time::sleep(JOB_TIMEOUT) => Outcome::TimedOut,
    };

    match outcome {
        Outcome::Exited(Ok(status)) => {
            if let Some(t) = stdout_task {
                let _ = t.await;
            }
            if let Some(t) = stderr_task {
                let _ = t.await;
            }
            let code = status.code();
            if status.success() {
                if let Some(t) = target
                    && let Ok(mut cache) = manager.remote_cache.lock()
                {
                    cache.invalidate_target(t);
                }
                finish_job(&manager, &record, target, "succeeded", code, None);
                let _ = sender.send(SettingsEvent::InstalledAgentsChanged);
            } else {
                let msg = format!(
                    "Command exited with code {}",
                    code.map_or_else(|| "unknown".to_string(), |c| c.to_string())
                );
                finish_job(&manager, &record, target, "failed", code, Some(msg));
            }
        }
        Outcome::Exited(Err(err)) => {
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            finish_job(
                &manager,
                &record,
                target,
                "failed",
                None,
                Some(format!("Process wait failed: {err}")),
            );
        }
        Outcome::Cancelled => {
            force_kill_process_group(&mut child);
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            finish_job(
                &manager,
                &record,
                target,
                "cancelled",
                None,
                Some("Cancelled by user".to_string()),
            );
        }
        Outcome::TimedOut => {
            force_kill_process_group(&mut child);
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            finish_job(
                &manager,
                &record,
                target,
                "failed",
                None,
                Some("Command timed out after 300s".to_string()),
            );
        }
    }
}

fn finish_job(
    manager: &AgentJobManager,
    record: &Arc<Mutex<AgentJobRecord>>,
    target: Option<InstallTargetId>,
    status: &'static str,
    exit_code: Option<i32>,
    error: Option<String>,
) {
    if let Some(t) = target
        && let Ok(mut running) = manager.running_by_target.lock()
    {
        running.remove(&t);
    }
    if let Ok(mut g) = record.lock() {
        g.status = status;
        g.exit_code = exit_code;
        g.error = error;
        g.cancel_tx = None;
        g.child_pid = None;
        g.finished_at_ms = Some(current_unix_ms());
        g.elapsed_ms = i64::try_from(g.started_at.elapsed().as_millis()).unwrap_or(i64::MAX);
    }
}

/// 逐行按原始字节读取子进程输出并以 UTF-8 lossy 解码，避免非 UTF-8 字节提前关闭管道。
async fn read_pipe_lossy<R: tokio::io::AsyncRead + Unpin>(
    pipe: R,
    rec: Arc<Mutex<AgentJobRecord>>,
) {
    let mut reader = BufReader::new(pipe);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf).await {
            Ok(0) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                if let Ok(mut g) = rec.lock() {
                    g.push_line(&line);
                }
            }
            Err(_) => break,
        }
    }
}

fn prune_finished_jobs(jobs: &mut HashMap<String, Arc<Mutex<AgentJobRecord>>>) {
    let mut finished: Vec<(String, i64)> = jobs
        .iter()
        .filter_map(|(id, rec)| {
            let g = rec.lock().ok()?;
            g.finished_at_ms.map(|ts| (id.clone(), ts))
        })
        .collect();
    if finished.len() <= MAX_RETAINED_DONE_JOBS {
        return;
    }
    finished.sort_by_key(|(_, ts)| *ts);
    let drop_count = finished.len().saturating_sub(MAX_RETAINED_DONE_JOBS);
    for (id, _) in finished.into_iter().take(drop_count) {
        jobs.remove(&id);
    }
}

/// 剥离 ANSI 转义序列（CSI / OSC）、`\r` 进度覆写与控制字符，保留可读单行日志文本。
pub(crate) fn strip_ansi_line(raw: &str) -> String {
    let trimmed_nl = raw.trim_end_matches(['\r', '\n']);
    let effective = trimmed_nl
        .rsplit('\r')
        .find(|seg| !seg.trim().is_empty())
        .unwrap_or(trimmed_nl);
    let mut out = String::with_capacity(effective.len());
    let mut chars = effective.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    let _ = chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    let _ = chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            let _ = chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if ch == '\t' {
            out.push(' ');
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
    out.trim_end().to_string()
}

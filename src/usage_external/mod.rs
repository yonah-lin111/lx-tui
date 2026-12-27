//! 外部 Agent（Claude Code / Codex / OpenCode / Antigravity）本地用量增量扫描与入库协调器。
//!
//! 统计口径、去重规则与费用计算对齐 `farion1231/cc-switch`，入库时统一换算为 `lx-tui`
//! `usage_log` 的含缓存总输入口径（`input_tokens = fresh + cache_read + cache_write`），
//! 使 Web 看板（`/api/usage/*` 与 `/api/home`）的所有聚合、趋势图、筛选与分页零分叉复用。

pub(crate) mod antigravity;
pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod opencode;
pub(crate) mod pricing;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde_json::Value;

use crate::db::{Database, ExternalSyncCursor, ExternalUsageRow, UsageAgent};

/// 自动同步冷却窗口（避免短时间切换筛选条件时重复扫盘；手动 Refresh 传 `force = true` 绕过）。
const SYNC_COOLDOWN: Duration = Duration::from_secs(5);

static LAST_SYNC: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
/// 全局单飞锁：同一时刻最多运行一个后台扫盘任务，防止并发重入或重复扫盘。
static SYNC_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
/// 若后台同步进行中收到 `force = true` 强制刷新请求，置位以在当前轮结束后自动补跑一次。
static RESYNC_REQUESTED: AtomicBool = AtomicBool::new(false);

struct SyncGuard;

impl Drop for SyncGuard {
    fn drop(&mut self) {
        SYNC_IN_PROGRESS.store(false, Ordering::Release);
    }
}

/// 当前是否有外部 Agent 用量后台扫描任务正在运行。
pub fn is_syncing() -> bool {
    SYNC_IN_PROGRESS.load(Ordering::Acquire)
}

#[derive(Debug, Default)]
pub(crate) struct ScanOutput {
    pub(crate) rows: Vec<ExternalUsageRow>,
    pub(crate) cursors: Vec<ExternalSyncCursor>,
}

/// 同步摘要（非致命错误按 Agent 收集，绝不阻断看板返回）。
#[derive(Debug, Default, Clone)]
pub struct ExternalSyncReport {
    pub skipped_by_cooldown: bool,
    pub written_rows: usize,
    pub per_agent_errors: Vec<(UsageAgent, String)>,
}

/// 工作区路径最长前缀匹配器（用于将外部 Agent 的 `cwd` / `directory` 关联到已有 `workspace_id`）。
#[derive(Debug, Default)]
pub(crate) struct WorkspaceMatcher {
    /// 按规范化路径长度降序排列的 `(normalized_path, workspace_id)`。
    entries: Vec<(String, String)>,
}

impl WorkspaceMatcher {
    pub(crate) fn from_db(db: &Database) -> Self {
        let Ok(workspaces) = db.usage_workspace_paths() else {
            return Self::default();
        };
        let mut entries: Vec<(String, String)> = workspaces
            .into_iter()
            .filter_map(|(ws_id, path)| {
                let norm = normalize_dir_path(&path);
                (!norm.is_empty()).then_some((norm, ws_id))
            })
            .collect();
        entries.sort_by_key(|b| std::cmp::Reverse(b.0.len()));
        Self { entries }
    }

    pub(crate) fn match_workspace(&self, raw_cwd: &str) -> Option<String> {
        let norm = normalize_dir_path(raw_cwd);
        if norm.is_empty() {
            return None;
        }
        for (ws_path, ws_id) in &self.entries {
            if norm == *ws_path {
                return Some(ws_id.clone());
            }
            if let Some(rest) = norm.strip_prefix(ws_path.as_str())
                && rest.starts_with('/')
            {
                return Some(ws_id.clone());
            }
        }
        None
    }
}

fn normalize_dir_path(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let stripped = trimmed.trim_end_matches('/');
    if stripped.is_empty() && trimmed.starts_with('/') {
        "/".to_string()
    } else {
        stripped.to_string()
    }
}

/// 非阻塞触发后台单飞增量同步（供 `/api/home`、`/api/usage/*` 与服务启动预热调用，绝不阻塞 HTTP 响应）。
///
/// 返回 `true` 表示本次新启动了后台同步线程，`false` 表示命中冷却或已有同步任务正在运行。
pub fn trigger_background_sync(db_path: PathBuf, force: bool) -> bool {
    if cfg!(test) && std::env::var_os("LX_ENABLE_EXTERNAL_USAGE_SYNC_IN_TESTS").is_none() {
        return false;
    }
    let lock = LAST_SYNC.get_or_init(|| Mutex::new(None));
    {
        let guard = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if !force && guard.is_some_and(|last| last.elapsed() < SYNC_COOLDOWN) {
            return false;
        }
    }
    if SYNC_IN_PROGRESS
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        if force {
            RESYNC_REQUESTED.store(true, Ordering::Release);
        }
        return false;
    }

    let spawned = std::thread::Builder::new()
        .name("lx-ext-usage-sync".to_string())
        .spawn(move || {
            let _guard = SyncGuard;
            loop {
                RESYNC_REQUESTED.store(false, Ordering::Release);
                match Database::open(&db_path) {
                    Ok(db) => {
                        let report = sync_external_usage_parallel(&db);
                        if !report.per_agent_errors.is_empty() {
                            tracing::warn!(
                                errors = ?report.per_agent_errors,
                                written = report.written_rows,
                                "background external usage sync completed with warnings"
                            );
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "background external usage sync failed to open db");
                    }
                }
                if let Ok(mut slot) = LAST_SYNC.get_or_init(|| Mutex::new(None)).lock() {
                    *slot = Some(Instant::now());
                }
                if !RESYNC_REQUESTED.swap(false, Ordering::AcqRel) {
                    break;
                }
            }
        });
    if spawned.is_err() {
        SYNC_IN_PROGRESS.store(false, Ordering::Release);
        return false;
    }
    true
}

/// 同步执行四个外部 Agent 的并行增量扫描并入库（供测试或同步调用方使用）。
pub fn sync_external_usage(db: &Database, force: bool) -> ExternalSyncReport {
    // 单元测试默认隔离宿主机真实 `~/.claude` / `~/.codex` / `~/.local/share/opencode` / `~/.gemini`，
    // 避免污染临时测试库；各扫描器通过 `scan_from_root*` 在独立 `TempDir` 中充分测试。
    if cfg!(test) && std::env::var_os("LX_ENABLE_EXTERNAL_USAGE_SYNC_IN_TESTS").is_none() {
        return ExternalSyncReport::default();
    }
    let lock = LAST_SYNC.get_or_init(|| Mutex::new(None));
    {
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if !force && guard.is_some_and(|last| last.elapsed() < SYNC_COOLDOWN) {
            return ExternalSyncReport {
                skipped_by_cooldown: true,
                ..Default::default()
            };
        }
        *guard = Some(Instant::now());
    }
    sync_external_usage_parallel(db)
}

/// 4 个外部 Agent 并行扫盘（`std::thread::scope`），主线程汇总写入 SQLite（单连接零写锁竞争）。
fn sync_external_usage_parallel(db: &Database) -> ExternalSyncReport {
    let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        return ExternalSyncReport::default();
    };
    let workspaces = WorkspaceMatcher::from_db(db);
    let mut report = ExternalSyncReport::default();

    let load_cursors = |agent: UsageAgent, report: &mut ExternalSyncReport| match db
        .load_external_sync_cursors(agent)
    {
        Ok(c) => Some(c),
        Err(err) => {
            tracing::warn!(agent = agent.as_str(), error = %err, "load external usage cursors failed");
            report.per_agent_errors.push((agent, err.to_string()));
            None
        }
    };
    let c_claude = load_cursors(UsageAgent::ClaudeCode, &mut report);
    let c_codex = load_cursors(UsageAgent::Codex, &mut report);
    let c_opencode = load_cursors(UsageAgent::Opencode, &mut report);
    let c_agy = load_cursors(UsageAgent::Antigravity, &mut report);

    let (r_claude, r_codex, r_opencode, r_agy) = std::thread::scope(|s| {
        let h_claude = s.spawn(|| {
            c_claude
                .as_ref()
                .map(|c| claude::scan(&home, c, &workspaces))
        });
        let h_codex = s.spawn(|| c_codex.as_ref().map(|c| codex::scan(&home, c, &workspaces)));
        let h_opencode = s.spawn(|| {
            c_opencode
                .as_ref()
                .map(|c| opencode::scan(&home, c, &workspaces))
        });
        let h_agy = s.spawn(|| c_agy.as_ref().map(|c| antigravity::scan(&home, c)));
        (
            h_claude.join().ok().flatten(),
            h_codex.join().ok().flatten(),
            h_opencode.join().ok().flatten(),
            h_agy.join().ok().flatten(),
        )
    });

    for (agent, output) in [
        (UsageAgent::ClaudeCode, r_claude),
        (UsageAgent::Codex, r_codex),
        (UsageAgent::Opencode, r_opencode),
        (UsageAgent::Antigravity, r_agy),
    ] {
        let Some(output) = output else {
            continue;
        };
        if output.rows.is_empty() && output.cursors.is_empty() {
            continue;
        }
        match db.upsert_external_usage_batch(&output.rows, &output.cursors) {
            Ok(n) => report.written_rows = report.written_rows.saturating_add(n),
            Err(err) => {
                tracing::warn!(agent = agent.as_str(), error = %err, "upsert external usage batch failed");
                report.per_agent_errors.push((agent, err.to_string()));
            }
        }
    }

    report
}

/// 读取文件 `(mtime_ms, file_size)`；文件不存在或不可访问时返回 `None`。
pub(crate) fn file_mtime_and_size(path: &Path) -> Option<(i64, i64)> {
    let meta = fs::metadata(path).ok()?;
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0);
    let size = i64::try_from(meta.len()).unwrap_or(i64::MAX);
    Some((mtime_ms, size))
}

/// 解析 JSON 中的时间戳字段（支持 RFC3339 字符串、毫秒整数或秒整数/浮点数）。
pub(crate) fn parse_rfc3339_or_epoch_ms(val: &Value) -> Option<i64> {
    if let Some(n) = val.as_i64() {
        return Some(normalize_epoch_to_ms(n));
    }
    if let Some(f) = val.as_f64()
        && f.is_finite()
        && f > 0.0
    {
        return Some(normalize_epoch_to_ms(f as i64));
    }
    let s = val.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<i64>() {
        return Some(normalize_epoch_to_ms(n));
    }
    parse_rfc3339_ms(s)
}

/// 零依赖 RFC3339 时间戳解析器（支持 `YYYY-MM-DDTHH:MM:SS(.fff)?(Z|±HH:MM)`），返回 Unix 毫秒。
fn parse_rfc3339_ms(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || (bytes[10] != b'T' && bytes[10] != b' ')
    {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: i64 = s.get(5..7)?.parse().ok()?;
    let day: i64 = s.get(8..10)?.parse().ok()?;
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    let min: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }

    let mut pos = 19usize;
    let mut millis: i64 = 0;
    if bytes.get(pos) == Some(&b'.') {
        pos += 1;
        let frac_start = pos;
        while bytes.get(pos).is_some_and(u8::is_ascii_digit) {
            pos += 1;
        }
        let frac = &s[frac_start..pos];
        if !frac.is_empty() {
            let mut scale = 100i64;
            for ch in frac.bytes().take(3) {
                millis += i64::from(ch - b'0') * scale;
                scale /= 10;
            }
        }
    }

    let tz_offset_secs: i64 = match bytes.get(pos) {
        Some(b'Z' | b'z') | None => 0,
        Some(&sign @ (b'+' | b'-')) => {
            let tz_h: i64 = s.get(pos + 1..pos + 3)?.parse().ok()?;
            let tz_m: i64 = if bytes.get(pos + 3) == Some(&b':') {
                s.get(pos + 4..pos + 6)?.parse().ok()?
            } else {
                s.get(pos + 3..pos + 5)?.parse().ok()?
            };
            let abs = tz_h * 3600 + tz_m * 60;
            if sign == b'+' { abs } else { -abs }
        }
        _ => return None,
    };

    // Howard Hinnant civil-from-days 逆变换（1970-01-01 为 0）。
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = month;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let total_secs = days * 86_400 + hour * 3600 + min * 60 + sec - tz_offset_secs;
    Some(total_secs.saturating_mul(1000).saturating_add(millis))
}

fn normalize_epoch_to_ms(raw: i64) -> i64 {
    if raw <= 0 {
        0
    } else if raw < 100_000_000_000 {
        // 秒级时间戳 -> 毫秒
        raw.saturating_mul(1000)
    } else {
        raw
    }
}

#[cfg(test)]
mod tests;

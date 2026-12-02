//! Remote 工作区 `@` 远端目录与文件扫描状态机、跨盘/跨根作用域缓存与按需钻入补扫。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::app::markdown::{self, MentionEntry};
use crate::config::remote::RemoteOs;

/// 远端 `@` 面板缓存 TTL（避免高频空敲重复占用 SSH exec 通道）。
pub(super) const REMOTE_MENTION_CACHE_TTL: Duration = Duration::from_secs(15);

/// 远端 `@` 面板当前连接可用性（由事件/状态层依据 `prompt_owner` 同步）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteMentionStatus {
    Connected,
    Connecting,
    Disconnected,
    HostUnavailable,
}

/// 同步到 `Prompt.mention` 的远端工作区上下文快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMentionContext {
    pub host_id: String,
    pub os: Option<RemoteOs>,
    pub status: RemoteMentionStatus,
    /// 当前活跃远程窗格的实时工作目录（统一 `/` 分隔）；未知时 `None`。
    pub cwd: Option<String>,
}

/// 统一的 `@` 后台扫描请求（本地走 `files::scan`，远程走 SSH `exec` 通道）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionScanRequest {
    Local {
        generation: u64,
        root: PathBuf,
    },
    Remote {
        generation: u64,
        host_id: String,
        os: Option<RemoteOs>,
        base_dir: Option<String>,
        mount_prefix: String,
        max_depth: u8,
    },
}

impl MentionScanRequest {
    /// 扫描代号（丢弃过期结果用）。
    pub fn generation(&self) -> u64 {
        match self {
            Self::Local { generation, .. } | Self::Remote { generation, .. } => *generation,
        }
    }

    /// 本地扫描请求的根目录；远端请求返回 `None`。
    pub fn local_root(&self) -> Option<&PathBuf> {
        match self {
            Self::Local { root, .. } => Some(root),
            Self::Remote { .. } => None,
        }
    }
}

/// `MentionState` 内部持有的远端扫描与多作用域缓存状态。
#[derive(Debug, Default)]
pub(super) struct RemoteMentionState {
    pub context: Option<RemoteMentionContext>,
    /// 远端扫描返回的真实基准目录（当 `context.cwd == None` 时由首次扫描回填远端家目录）。
    pub resolved_base_cwd: Option<String>,
    /// 相对模式下已完成子项拉取的 `mount_prefix -> depth` 映射（如 `"" -> 3`、`"a/b/c/" -> 2`）。
    pub scanned_scopes: HashMap<String, u8>,
    /// 本轮在途扫描的目标 `mount_prefix` 与请求深度。
    pub inflight_scope: Option<String>,
    pub inflight_depth: u8,
    /// 最近一次扫描失败的友好错误摘要与对应作用域（避免同一失败作用域死循环重试）。
    pub last_error: Option<String>,
    pub last_error_scope: Option<String>,
    /// 显式跨盘/跨根绝对路径浏览缓存（与相对缓存隔离，避免 `@D:/` 污染默认 `remote_cwd` 列表）。
    pub abs_cache: Option<Vec<MentionEntry>>,
    pub abs_scanned_scopes: HashMap<String, u8>,
    pub abs_cached_at: Option<Instant>,
    pub abs_cache_dirty: bool,
}

impl RemoteMentionState {
    pub(super) fn clear_relative_cache(&mut self) {
        self.resolved_base_cwd = None;
        self.scanned_scopes.clear();
        self.inflight_scope = None;
        self.inflight_depth = 0;
        if self
            .last_error_scope
            .as_deref()
            .is_some_and(|s| !is_absolute_mount_prefix(s))
        {
            self.last_error = None;
            self.last_error_scope = None;
        }
    }

    pub(super) fn clear_all_caches(&mut self) {
        self.clear_relative_cache();
        self.last_error = None;
        self.last_error_scope = None;
        self.abs_cache = None;
        self.abs_scanned_scopes.clear();
        self.abs_cached_at = None;
        self.abs_cache_dirty = true;
    }

    pub(super) fn reset(&mut self) {
        self.context = None;
        self.clear_all_caches();
    }

    pub(super) fn is_scope_covered(&self, scope: &str) -> bool {
        if is_absolute_mount_prefix(scope) {
            is_scope_covered_in(&self.abs_scanned_scopes, scope)
        } else {
            is_scope_covered_in(&self.scanned_scopes, scope)
        }
    }

    pub(super) fn needs_abs_rescan(&self, mount_prefix: &str) -> bool {
        if self.abs_cache.is_none() || !is_scope_covered_in(&self.abs_scanned_scopes, mount_prefix)
        {
            return true;
        }
        if self.abs_cache_dirty {
            return true;
        }
        self.abs_cached_at
            .is_none_or(|at| at.elapsed() >= REMOTE_MENTION_CACHE_TTL)
    }

    pub(super) fn clear_error_for_new_session(&mut self) {
        self.last_error = None;
        self.last_error_scope = None;
    }
}

/// 挂载前缀是否为远端绝对路径（`D:/...` 或 `/...`）。
pub(super) fn is_absolute_mount_prefix(prefix: &str) -> bool {
    prefix.starts_with('/') || {
        let b = prefix.as_bytes();
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/'
    }
}

/// 判断目标 `scope`（相对目录以 `/` 结尾或 `""`，绝对目录以 `/` 结尾）是否已被父扫描深度覆盖。
pub(super) fn is_scope_covered_in(scanned: &HashMap<String, u8>, scope: &str) -> bool {
    if scanned.contains_key(scope) {
        return true;
    }
    for (anc, &depth) in scanned {
        if depth == 0 {
            continue;
        }
        let Some(dist) = ancestor_segment_distance(anc, scope) else {
            continue;
        };
        if dist < usize::from(depth) {
            return true;
        }
    }
    false
}

fn ancestor_segment_distance(anc: &str, scope: &str) -> Option<usize> {
    if anc.is_empty() {
        if is_absolute_mount_prefix(scope) {
            return None;
        }
        let clean = scope.trim_matches('/');
        return Some(if clean.is_empty() {
            0
        } else {
            clean.split('/').count()
        });
    }
    if anc == "/" {
        if !scope.starts_with('/') {
            return None;
        }
        let clean = scope.trim_matches('/');
        return Some(if clean.is_empty() {
            0
        } else {
            clean.split('/').count()
        });
    }
    if let Some(after) = scope.strip_prefix(anc) {
        let rest = after.trim_matches('/');
        return Some(if rest.is_empty() {
            0
        } else {
            rest.split('/').count()
        });
    }
    None
}

/// 将默认远端目录与相对子路径拼成完整远端目录。
pub(super) fn join_remote_dir(base_cwd: Option<&str>, rel_scope: &str) -> Option<String> {
    let rel = rel_scope.trim_matches('/');
    if rel.is_empty() {
        return base_cwd.map(str::to_string);
    }
    let base = base_cwd?;
    if base == "/" {
        Some(format!("/{rel}"))
    } else if base.ends_with('/') {
        Some(format!("{base}{rel}"))
    } else {
        Some(format!("{base}/{rel}"))
    }
}

/// 按 `mount_prefix` 将新扫描到的远端条目合并写入缓存（同范围先替换再按路径排序去重）。
pub(super) fn merge_remote_entries(
    cache: &mut Option<Vec<MentionEntry>>,
    scanned_scopes: &mut HashMap<String, u8>,
    mount_prefix: &str,
    depth: u8,
    incoming: Vec<MentionEntry>,
) {
    if mount_prefix.is_empty() {
        *cache = Some(incoming);
        scanned_scopes.clear();
        scanned_scopes.insert(String::new(), depth);
        return;
    }

    let prefix_dir = mount_prefix.trim_end_matches('/');
    let mut merged = cache.take().unwrap_or_default();
    if scanned_scopes.contains_key(mount_prefix) {
        // 刷新已有作用域时移除旧直系/子作用域，保留其余不相关根缓存。
        merged.retain(|entry| !entry.path.starts_with(mount_prefix));
        scanned_scopes.retain(|scope, _| scope == mount_prefix || !scope.starts_with(mount_prefix));
    }
    let mut seen: HashSet<String> = merged.iter().map(|e| e.path.clone()).collect();
    for entry in incoming {
        if entry.path != prefix_dir && seen.insert(entry.path.clone()) {
            merged.push(entry);
        }
    }
    merged.sort_by(|a, b| a.path.cmp(&b.path));
    *cache = Some(merged);
    scanned_scopes.insert(mount_prefix.to_string(), depth);
}

/// 从相对/绝对 query 提取需要补扫的目录范围（例如 `src/ui/sub/fi` -> `"src/ui/sub/"`）。
pub(super) fn query_relative_scope(query: &str) -> String {
    markdown::mention_scope(query).unwrap_or("").to_string()
}

impl super::MentionState {
    pub(super) fn take_remote_scan_request(&mut self) -> Option<MentionScanRequest> {
        let ctx = self.remote.context.as_ref()?.clone();
        if ctx.status != RemoteMentionStatus::Connected {
            return None;
        }
        let query = self.trigger.as_ref()?.query.as_str();

        if let Some((base_dir, mount_prefix)) = markdown::parse_remote_absolute_scope(query) {
            if !self.remote.needs_abs_rescan(&mount_prefix) {
                return None;
            }
            if self.remote.last_error_scope.as_deref() == Some(mount_prefix.as_str()) {
                return None;
            }
            let max_depth = crate::remote::choose_remote_scan_depth(Some(&base_dir), false);
            self.pending = true;
            self.remote.abs_cache_dirty = false;
            self.remote.inflight_scope = Some(mount_prefix.clone());
            self.remote.inflight_depth = max_depth;
            return Some(MentionScanRequest::Remote {
                generation: self.generation,
                host_id: ctx.host_id,
                os: ctx.os,
                base_dir: Some(base_dir),
                mount_prefix,
                max_depth,
            });
        }

        let scope = query_relative_scope(query);
        if !scope.is_empty() && !is_scope_covered_in(&self.remote.scanned_scopes, &scope) {
            if self.remote.last_error_scope.as_deref() == Some(scope.as_str()) {
                return None;
            }
            let base_cwd = ctx
                .cwd
                .as_deref()
                .or(self.remote.resolved_base_cwd.as_deref());
            let base_dir = join_remote_dir(base_cwd, &scope);
            let max_depth = crate::remote::choose_remote_scan_depth(base_dir.as_deref(), true);
            self.pending = true;
            self.remote.inflight_scope = Some(scope.clone());
            self.remote.inflight_depth = max_depth;
            return Some(MentionScanRequest::Remote {
                generation: self.generation,
                host_id: ctx.host_id,
                os: ctx.os,
                base_dir,
                mount_prefix: scope,
                max_depth,
            });
        }

        if !self.needs_remote_relative_rescan() {
            return None;
        }
        if self.remote.last_error_scope.as_deref() == Some("") {
            return None;
        }
        let max_depth = crate::remote::choose_remote_scan_depth(ctx.cwd.as_deref(), false);
        self.pending = true;
        self.cache_dirty = false;
        self.remote.inflight_scope = Some(String::new());
        self.remote.inflight_depth = max_depth;
        Some(MentionScanRequest::Remote {
            generation: self.generation,
            host_id: ctx.host_id,
            os: ctx.os,
            base_dir: ctx.cwd,
            mount_prefix: String::new(),
            max_depth,
        })
    }

    pub(super) fn needs_remote_relative_rescan(&self) -> bool {
        self.cache.is_none()
            || self.cache_dirty
            || self
                .cached_at
                .is_none_or(|at| at.elapsed() >= REMOTE_MENTION_CACHE_TTL)
    }

    pub(super) fn remote_next_rescan_deadline(&self) -> Option<Instant> {
        let ctx = self.remote.context.as_ref()?;
        if ctx.status != RemoteMentionStatus::Connected || self.remote.last_error.is_some() {
            return None;
        }
        let query = self
            .trigger
            .as_ref()
            .map(|t| t.query.as_str())
            .unwrap_or("");
        if markdown::parse_remote_absolute_scope(query).is_some() {
            if self.remote.abs_cache_dirty || self.remote.abs_cache.is_none() {
                return None;
            }
            return self
                .remote
                .abs_cached_at
                .map(|at| at + REMOTE_MENTION_CACHE_TTL);
        }
        if self.cache_dirty || self.cache.is_none() {
            return None;
        }
        self.cached_at.map(|at| at + REMOTE_MENTION_CACHE_TTL)
    }

    /// 同步 Remote 工作区远端上下文（支持 Pin 与 `remote_cwd` 实时变化）。
    pub fn set_remote_context(
        &mut self,
        next: Option<RemoteMentionContext>,
        text: &str,
        cursor: usize,
    ) {
        if self.remote.context == next {
            return;
        }
        let had_session = self.trigger.is_some() || self.suppressed;
        let masked = crate::app::paste::mask_pasted_text(text);
        let text = masked.as_ref();
        let prev = self.remote.context.take();
        self.remote.context = next.clone();

        match next {
            None => {
                self.remote.reset();
                self.cache = None;
                self.cached_at = None;
                self.cache_dirty = true;
                self.pending = false;
                self.generation = self.generation.wrapping_add(1);
            }
            Some(next_ctx) => {
                let host_changed =
                    prev.as_ref().map(|p| p.host_id.as_str()) != Some(next_ctx.host_id.as_str());
                if host_changed {
                    self.remote.clear_all_caches();
                    self.cache = None;
                    self.cached_at = None;
                    self.cache_dirty = true;
                    self.pending = false;
                    self.generation = self.generation.wrapping_add(1);
                } else {
                    let prev_cwd = prev.as_ref().and_then(|p| p.cwd.as_deref());
                    let next_cwd = next_ctx.cwd.as_deref();
                    let matches_resolved =
                        next_cwd.is_some() && self.remote.resolved_base_cwd.as_deref() == next_cwd;
                    if prev_cwd != next_cwd && !matches_resolved {
                        self.remote.clear_relative_cache();
                        self.cache = None;
                        self.cached_at = None;
                        self.cache_dirty = true;
                        self.pending = false;
                        self.generation = self.generation.wrapping_add(1);
                    }
                    let prev_status = prev.as_ref().map(|p| p.status);
                    if prev_status != Some(next_ctx.status) {
                        self.pending = false;
                        self.remote.inflight_scope = None;
                        if next_ctx.status == RemoteMentionStatus::Connected {
                            self.cache_dirty = true;
                            self.remote.abs_cache_dirty = true;
                            self.remote.clear_error_for_new_session();
                        } else {
                            self.generation = self.generation.wrapping_add(1);
                        }
                    }
                }
            }
        }

        if had_session {
            self.refresh(text, cursor);
        }
    }

    /// 写入远端扫描结果（含相对根、钻入子目录与绝对跨盘扫描，以及失败态收口）。
    pub fn apply_remote_entries(
        &mut self,
        generation: u64,
        mount_prefix: &str,
        resolved_root: Option<String>,
        result: Result<Vec<MentionEntry>, String>,
        text: &str,
        cursor: usize,
    ) -> bool {
        if generation != self.generation || self.remote.context.is_none() {
            return false;
        }
        let depth = self.remote.inflight_depth.max(1);
        self.pending = false;
        self.remote.inflight_scope = None;
        self.remote.inflight_depth = 0;

        match result {
            Err(err) => {
                self.remote.last_error = Some(err);
                self.remote.last_error_scope = Some(mount_prefix.to_string());
                self.refresh_if_active(text, cursor);
                true
            }
            Ok(entries) => {
                self.remote.last_error = None;
                self.remote.last_error_scope = None;
                let prev_state = if mount_prefix.is_empty() {
                    self.panel.as_ref().map(|panel| {
                        let active = panel.active();
                        let active_path = panel.items().get(active).map(|e| e.path.clone());
                        (active_path, active, panel.anchor(), panel.viewport())
                    })
                } else {
                    None
                };

                if is_absolute_mount_prefix(mount_prefix) {
                    merge_remote_entries(
                        &mut self.remote.abs_cache,
                        &mut self.remote.abs_scanned_scopes,
                        mount_prefix,
                        depth,
                        entries,
                    );
                    self.remote.abs_cached_at = Some(Instant::now());
                    self.remote.abs_cache_dirty = false;
                } else {
                    if mount_prefix.is_empty()
                        && let Some(root) = resolved_root
                    {
                        self.remote.resolved_base_cwd = Some(root);
                    }
                    merge_remote_entries(
                        &mut self.cache,
                        &mut self.remote.scanned_scopes,
                        mount_prefix,
                        depth,
                        entries,
                    );
                    self.cached_at = Some(Instant::now());
                    self.cache_dirty = false;
                }

                self.refresh_if_active(text, cursor);
                self.restore_swr_panel_state(prev_state);
                true
            }
        }
    }
}

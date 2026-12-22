//! 读后版本保护：`read` 返回的版本 token 与写工具提交前的 CAS 核对。
//!
//! 三层，每层都用**同一份** token 计算口径（[`crate::platform::version_token`]）：
//!
//! 1. **读取登记**（本模块）：`read` 把“规范化目标路径 → 当前版本 token”记进会话级
//!    登记表，并把 token 回给模型（`file_version`）；
//! 2. **写入前核对**（本模块 + 写工具）：在**路径锁内**读取当前镜像，与登记版本比较；
//!    不一致即拒绝，磁盘零写入。新建文件则要求目标仍不存在；
//! 3. **持久化核对**（`MutationRecorder::prepare`）：票据里携带的期望 token 与
//!    before 镜像重算的 token 必须在同一事务内一致，否则整批零写入。
//!
//! 没有 token 不等于“放行”：模型没读过、或登记表里没有该路径，一律拒绝并要求重读。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use crate::platform::{RawImage, version_token_of};

use super::path;
use super::types::{ToolErrorCode, ToolFailure};

/// 一次读取登记：规范化目标路径 → 读到的镜像版本。
///
/// 同时保存**两种视图**的 token，因为不同工具写入的对象不同：
/// - `followed`：跟随符号链接后的文件内容（`write` / `edit` 的真实写入对象）；
/// - `entry`：目录项自身（`delete` / `move` 操作的对象；符号链接时是链接本身）。
///
/// 非链接文件两者相同。任一视图与当前磁盘一致即认为“没有外部修改”。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadVersion {
    /// 模型给出的原始路径（错误消息里回显这个，模型才认得）。
    pub path: String,
    /// 跟随链接后的内容版本。
    pub followed: String,
    /// 目录项自身的版本。
    pub entry: String,
}

/// 一个会话内的读版本登记表（进程内、按 session 隔离）。
///
/// 只登记**最后一次读取**：模型重新读一次就会刷新期望版本，这正是“重新读取后重试”
/// 的语义。表项很小（路径 + token），不缓存文件内容。
#[derive(Debug, Default)]
pub struct ReadRegistry {
    entries: Mutex<HashMap<String, ReadVersion>>,
    /// 本会话或历史中已通过 `@filepath`、`search` 命中、或历史读写感知的文件规范键。
    known_paths: Mutex<HashSet<String>>,
}

impl ReadRegistry {
    /// 登记一条读取版本；返回给模型看的 token（跟随链接后的内容版本）。
    ///
    /// `followed` 与 `entry` 是同一路径的两种视图（非链接文件相同）。
    pub fn record(
        &self,
        canonical_key: &str,
        path: &str,
        followed: &RawImage,
        entry: &RawImage,
    ) -> String {
        let followed_token = version_token_of(followed);
        if let Ok(mut entries) = self.entries.lock() {
            entries.insert(
                canonical_key.to_string(),
                ReadVersion {
                    path: path.to_string(),
                    followed: followed_token.clone(),
                    entry: version_token_of(entry),
                },
            );
        }
        self.mark_known(canonical_key);
        followed_token
    }

    /// 标记该规范路径已在本会话/历史中被感知（如 `@` 附件、`search` 命中或历史读写）。
    pub fn mark_known(&self, canonical_key: &str) {
        if let Ok(mut known) = self.known_paths.lock() {
            known.insert(canonical_key.to_string());
        }
    }

    /// 该规范路径是否已在本会话/历史中被读取或感知。
    pub fn is_known(&self, canonical_key: &str) -> bool {
        if self
            .entries
            .lock()
            .ok()
            .is_some_and(|entries| entries.contains_key(canonical_key))
        {
            return true;
        }
        self.known_paths
            .lock()
            .ok()
            .is_some_and(|known| known.contains(canonical_key))
    }

    /// 将相对或绝对路径解析为规范键并登记为已知路径（不做文件内容读取）。
    pub fn seed_known_path(&self, cwd: &std::path::Path, raw_or_abs: &str) {
        let trimmed = raw_or_abs.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return;
        }
        let candidate = std::path::Path::new(trimmed);
        let target = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            cwd.join(candidate)
        };
        let resolved = path::write_target(&target);
        self.mark_known(&canonical_key(&target));
        if resolved != target {
            self.mark_known(&canonical_key(&resolved));
        }
    }

    /// 该路径读取时的两种视图 token：`(followed, entry)`。
    pub fn views_for(&self, canonical_key: &str) -> Option<(String, String)> {
        self.entries.lock().ok().and_then(|entries| {
            entries
                .get(canonical_key)
                .map(|entry| (entry.followed.clone(), entry.entry.clone()))
        })
    }

    /// 移除路径登记（文件被删除或移走时调用）。
    pub fn remove(&self, canonical_key: &str) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(canonical_key);
        }
        if let Ok(mut known) = self.known_paths.lock() {
            known.remove(canonical_key);
        }
    }

    /// 登记条数（诊断与测试）。
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .map(|entries| entries.len())
            .unwrap_or(0)
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// 全局会话登记表：按 session id 惰性建立。
///
/// 生命周期跟随进程：会话删除后旧条目不会造成误放行（CAS 仍要求内容一致），
/// 过期 token 只会导致“要求重新读取”，不会导致越权写入。
fn registries() -> &'static Mutex<HashMap<String, Arc<ReadRegistry>>> {
    static TABLE: OnceLock<Mutex<HashMap<String, Arc<ReadRegistry>>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 取（必要时新建）某会话的登记表。
pub fn registry(session_id: &str) -> Arc<ReadRegistry> {
    let mut table = match registries().lock() {
        Ok(table) => table,
        Err(poisoned) => poisoned.into_inner(),
    };
    Arc::clone(
        table
            .entry(session_id.to_string())
            .or_insert_with(|| Arc::new(ReadRegistry::default())),
    )
}

/// 会话销毁时丢弃登记表（`/new`、删除会话、会话进程回收）。
pub fn drop_registry(session_id: &str) {
    let mut table = match registries().lock() {
        Ok(table) => table,
        Err(poisoned) => poisoned.into_inner(),
    };
    table.remove(session_id);
}

/// 修改已有文件的前置条件：本会话读过该路径，且当前磁盘版本与读到的版本一致。
///
/// 成功返回**应写入票据的期望 token**：`current` 与哪个视图一致就返回哪个视图的 token
/// （持久层会用同一份 `before` 重算并核对，两边必须使用同一个视图）。所有失败都
/// **零写入**：
/// - 没有登记版本：没读过，要求先读；
/// - 两个视图与当前镜像都不一致：读取后被外部改过，要求重读。
pub fn require_read_version(
    registry: &ReadRegistry,
    canonical_key: &str,
    display_path: &str,
    current: &RawImage,
) -> Result<String, ToolFailure> {
    let Some((followed, entry)) = registry.views_for(canonical_key) else {
        return Err(ToolFailure::new(
            ToolErrorCode::StaleRead,
            format!(
                "{display_path} has no recorded read version; read it first, then retry the write"
            ),
        ));
    };
    // 当前镜像只要与**任一视图**一致即视为未修改：写入对象是跟随后的内容，
    // 删除/移动对象是目录项，两种工具都从同一份读取登记出发。
    let actual = version_token_of(current);
    if actual == followed {
        return Ok(followed);
    }
    if actual == entry {
        return Ok(entry);
    }
    Err(ToolFailure::new(
        ToolErrorCode::StaleRead,
        format!("{display_path} changed on disk since it was read; read it again before writing"),
    ))
}

/// `edit` / `apply_patch` 持锁期间的版本核验结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditVersionCheck {
    /// 始终为持锁瞬间 `before` 镜像的真实 CAS token，供 `db.prepare_mutations` 事务内复核。
    pub expected_version: String,
    /// 若本会话曾读过该文件，但磁盘内容在读后发生了外部变更，则为 `true`。
    pub modified_externally: bool,
}

/// 持锁检查 `edit` / `apply_patch` 目标文件的读后版本状态。
///
/// 不因“未曾读过”或“已被外部修改”立即拒绝：
/// - 返回持锁瞬间的真实 `expected_version`，消除与 `rewind::prepare_mutations` 的契约脑裂；
/// - 若已登记但磁盘内容发生变化，返回 `modified_externally = true`，由调用方在上下文匹配后分级裁决
///   （仍能唯一匹配则放行并附带告警，失配则返回 `StaleRead`）。
pub fn check_edit_version(
    registry: &ReadRegistry,
    canonical_key: &str,
    current: &RawImage,
) -> EditVersionCheck {
    let actual = version_token_of(current);
    let modified_externally = match registry.views_for(canonical_key) {
        Some((followed, entry)) => actual != followed && actual != entry,
        None => false,
    };
    EditVersionCheck {
        expected_version: actual,
        modified_externally,
    }
}

/// `Delete` 等破坏性操作的版本校验：未读文件返回当前锁内镜像的真实 token 放行；
/// 但若本会话已读过该文件，仍严格校验磁盘未被外部篡改。
pub fn require_read_version_if_tracked(
    registry: &ReadRegistry,
    canonical_key: &str,
    display_path: &str,
    current: &RawImage,
) -> Result<Option<String>, ToolFailure> {
    let actual = version_token_of(current);
    let Some((followed, entry)) = registry.views_for(canonical_key) else {
        return Ok(Some(actual));
    };
    if actual == followed {
        return Ok(Some(followed));
    }
    if actual == entry {
        return Ok(Some(entry));
    }
    Err(ToolFailure::new(
        ToolErrorCode::StaleRead,
        format!("{display_path} changed on disk since it was read; read it again before editing"),
    ))
}

/// `write` 覆盖已存在文件时的智能放行校验：
/// - 缺失文件返回 `Ok(None)`（新建无 before 版本）；
/// - 0 字节空文件直接放行并返回当前锁内镜像的真实 token；
/// - 若 `ReadRegistry` 已有读/写版本，仍严格执行外部篡改 CAS 校验（防止全量覆盖吞掉外部改动）；
/// - 若已通过 `@filepath`、`search` 命中或 `/resume` 历史感知（`is_known`），直接放行并返回真实 token；
/// - 仅对完全未接触过的非空已存在文件拦截并提示先 `read` 或改用 `edit`。
pub fn require_write_eligibility(
    registry: &ReadRegistry,
    canonical_key: &str,
    display_path: &str,
    current: &RawImage,
) -> Result<Option<String>, ToolFailure> {
    if current.kind == crate::platform::RawKind::Missing {
        return Ok(None);
    }
    let actual = version_token_of(current);
    if let Some((followed, entry)) = registry.views_for(canonical_key) {
        if actual == followed {
            return Ok(Some(followed));
        }
        if actual == entry {
            return Ok(Some(entry));
        }
        return Err(ToolFailure::new(
            ToolErrorCode::StaleRead,
            format!(
                "{display_path} changed on disk since it was read; read it again before writing"
            ),
        ));
    }
    if current.bytes.is_empty() {
        return Ok(Some(actual));
    }
    if registry.is_known(canonical_key) {
        return Ok(Some(actual));
    }
    Err(ToolFailure::new(
        ToolErrorCode::StaleRead,
        format!(
            "{display_path} already exists and has not been read, referenced, or searched in this session; read it first before overwriting, or use edit for partial changes"
        ),
    ))
}

/// 模型声明的 token 必须来自本会话的登记（任一视图均可）。
///
/// 这条把“模型手里那段字符串”和“登记表里的真实版本”绑定起来：不比对就等于票据自证。
pub fn require_declared(
    registry: &ReadRegistry,
    canonical_key: &str,
    display_path: &str,
    declared: &str,
) -> Result<(), ToolFailure> {
    let Some((followed, entry)) = registry.views_for(canonical_key) else {
        return Err(ToolFailure::new(
            ToolErrorCode::StaleRead,
            format!(
                "{display_path} has no recorded read version; read it first, then retry the write"
            ),
        ));
    };
    if declared == followed || declared == entry {
        return Ok(());
    }
    Err(ToolFailure::new(
        ToolErrorCode::StaleRead,
        format!("{display_path} changed since it was read; read it again before writing"),
    ))
}

/// 新建文件的前置条件：目标必须仍不存在。
///
/// 目录项存在（含符号链接、悬空链接）即拒绝——**不判断指向**，否则“新文件”会静默
/// 覆盖别人刚创建的东西。目标刚被创建时提示先读，而不是直接覆盖。
pub fn require_missing(target: &std::path::Path) -> Result<(), ToolFailure> {
    if crate::platform::entry_exists(target) {
        return Err(ToolFailure::new(
            ToolErrorCode::StaleRead,
            format!(
                "{} already exists; read it first (or choose another path) instead of creating it",
                path::display(target)
            ),
        ));
    }
    Ok(())
}

/// 规范化登记键：与路径锁同一口径（canonicalize，新建时回退父目录 + 文件名）。
pub fn canonical_key(target: &std::path::Path) -> String {
    super::lock::lock_key(target)
}

/// 写/改落盘成功后从磁盘同步刷新该路径的版本登记（含新建文件与覆写/更新）。
///
/// 在写路径锁内调用；读取失败（极罕见竞态）时不伪造登记。
pub fn refresh_from_disk(registry: &ReadRegistry, target: &std::path::Path) {
    let Ok(followed) = crate::platform::read_raw(target, true) else {
        return;
    };
    let Ok(entry) = crate::platform::read_raw(target, false) else {
        return;
    };
    registry.record(
        &canonical_key(target),
        &path::display(target),
        &followed,
        &entry,
    );
}

#[cfg(test)]
mod tests;

//! `edit` 工具：执行 Codex 风格补丁（Add / Update / Delete / Move）。
//!
//! 两阶段执行：
//! 1. **解析与路径校验**（无写入）：解析补丁文本、解析全部目标路径，并做纯路径级检查
//!    （Add 目标不能已存在、Update/Delete 目标必须是已存在的普通文件、Move 目标既不能是
//!    目录也不能已存在）。补丁格式与路径问题都在此阶段返回，此时磁盘没有任何变化。
//! 2. **逐个提交**：按补丁顺序读取文件、匹配上下文、落盘。多文件补丁**非原子**，
//!    中途失败会返回失败原因与**已提交**的 [`FileChange`]，绝不谎报整体回滚。
//!
//! 上下文匹配要求唯一：每个块的定位行与增删行必须在文件（及前一块之后的位置）中
//! **恰好匹配一次**，否则 `PatchContextMismatch`；绝不猜测替换位置。匹配先按精确
//! 文本比较，失配后再按「两侧 `trim_end` 后相等」回退一档（模型产出的补丁常丢行尾空白）。
//!
//! 纯插入块（块内只有 `+` 行）的落点：带 `@@ <context>` 定位行时紧跟该定位行之后；
//! 只有裸 `@@` 或完全没有 `@@` 时追加到**文件末尾**（与 codex `file_update.rs` 一致）。

use std::path::{Path, PathBuf};

mod diagnostics;
mod locate;
mod replace;
#[cfg(test)]
use locate::format_candidate_lines;

use super::args::Args;
use super::diff::{FileDiff, diff_lines};
use super::lock;
use super::mutation::{self, MutationOperation, MutationRecorder, PathMutation};
use super::patch::{self, Hunk};
use super::path;
use super::read_version;
use super::text::{Newline, SourceText};
use super::types::{
    FileChange, FileChangeKind, ToolContext, ToolErrorCode, ToolExecutionResult, ToolFailure,
    ToolResult,
};

/// `edit` 允许的字段：完整补丁文本 + 逐路径的读后版本 token。
///
/// `read_versions` 是 `{路径: read 返回的 file_version}`；路径可以用补丁里写的那一段
/// 文本（相对/绝对均可），执行层按规范化路径换算。补丁里出现的每个**已存在**文件
/// （Update/Delete/移动源）都必须在表里有条目，否则整批拒绝。
const ALLOWED: [&str; 2] = ["patch", "read_versions"];

/// 已解析路径的 hunk（路径校验完成，尚未读写内容）。
enum Resolved<'a> {
    Add {
        hunk: &'a Hunk,
        target: PathBuf,
    },
    Delete {
        target: PathBuf,
    },
    Update {
        hunk: &'a Hunk,
        target: PathBuf,
        move_to: Option<PathBuf>,
    },
}

/// 执行 `edit`：含 `"patch"` 键时按补丁模式向后兼容，否则走精确/宽容替换引擎。
pub(crate) fn run_with(
    ctx: &ToolContext,
    arguments_json: &str,
    recorder: Option<&dyn MutationRecorder>,
) -> ToolExecutionResult {
    let trimmed = arguments_json.trim();
    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed)
        && map.contains_key("patch")
    {
        return run_patch(ctx, arguments_json, recorder);
    }
    replace::run_with(ctx, arguments_json, recorder)
}

/// 执行 `apply_patch`（及历史 `edit(patch)` 补丁模式），可注入 mutation recorder。
pub(crate) fn run_patch(
    ctx: &ToolContext,
    arguments_json: &str,
    recorder: Option<&dyn MutationRecorder>,
) -> ToolExecutionResult {
    let args = match Args::parse(arguments_json, &ALLOWED) {
        Ok(args) => args,
        Err(failure) => return failure.into_result(Vec::new()),
    };
    let patch_text = match args.required_text("patch") {
        Ok(text) => text,
        Err(failure) => return failure.into_result(Vec::new()),
    };
    let read_versions = match args.optional_string_map("read_versions") {
        Ok(versions) => versions.unwrap_or_default(),
        Err(failure) => return failure.into_result(Vec::new()),
    };
    let hunks = match patch::parse(patch_text) {
        Ok(hunks) => hunks,
        Err(failure) => return failure.into_result(Vec::new()),
    };
    let resolved = match resolve_paths(ctx, &hunks) {
        Ok(resolved) => resolved,
        Err(failure) => return failure.into_result(Vec::new()),
    };
    commit(ctx, &resolved, &read_versions, recorder)
}

/// 解析全部路径并做路径级检查（是否存在、是否普通文件、移动目标是否目录或已存在）。
fn resolve_paths<'a>(ctx: &ToolContext, hunks: &'a [Hunk]) -> ToolResult<Vec<Resolved<'a>>> {
    let mut resolved = Vec::with_capacity(hunks.len());
    for hunk in hunks {
        match hunk {
            Hunk::Add { path: raw, .. } => {
                let target = path::resolve(ctx, &raw.to_string_lossy())?;
                if target.exists() {
                    return Err(ToolFailure::new(
                        ToolErrorCode::PatchInvalid,
                        format!(
                            "'*** Add File: {}' failed: file already exists; use '*** Update File' instead",
                            path::display(&target)
                        ),
                    ));
                }
                resolved.push(Resolved::Add { hunk, target });
            }
            Hunk::Delete { path: raw } => {
                let target = path::resolve(ctx, &raw.to_string_lossy())?;
                require_regular_file(&target, "*** Delete File")?;
                resolved.push(Resolved::Delete { target });
            }
            Hunk::Update {
                path: raw, move_to, ..
            } => {
                let target = path::resolve(ctx, &raw.to_string_lossy())?;
                require_regular_file(&target, "*** Update File")?;
                let move_to = match move_to {
                    Some(raw) => {
                        let destination = path::resolve(ctx, &raw.to_string_lossy())?;
                        if destination.is_dir() {
                            return Err(ToolFailure::new(
                                ToolErrorCode::NotAFile,
                                format!(
                                    "cannot move {} to {}: destination is a directory",
                                    path::display(&target),
                                    path::display(&destination)
                                ),
                            ));
                        }
                        // 与 `*** Add File` 同口径：目标已存在就拒绝，避免静默覆盖。
                        // 消息只含路径，不含被覆盖内容。
                        if destination.exists() {
                            return Err(ToolFailure::new(
                                ToolErrorCode::PatchInvalid,
                                format!(
                                    "cannot move {} to {}: destination already exists; delete it first or choose another path",
                                    path::display(&target),
                                    path::display(&destination)
                                ),
                            ));
                        }
                        Some(destination)
                    }
                    None => None,
                };
                resolved.push(Resolved::Update {
                    hunk,
                    target,
                    move_to,
                });
            }
        }
    }
    Ok(resolved)
}

/// 目标必须是已存在的普通文件（符号链接按目标类型判断）。
fn require_regular_file(target: &Path, marker: &str) -> ToolResult<()> {
    let metadata = std::fs::metadata(target).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => ToolFailure::new(
            ToolErrorCode::NotFound,
            format!(
                "'{marker}: {}' failed: file does not exist",
                path::display(target)
            ),
        ),
        _ => path::map_io_error(&error, "stat", target),
    })?;
    if !metadata.is_file() {
        return Err(ToolFailure::new(
            ToolErrorCode::NotAFile,
            format!(
                "'{marker}: {}' failed: not a regular file",
                path::display(target)
            ),
        ));
    }
    Ok(())
}

/// 提交阶段：逐个 hunk 落盘，累计已提交变更。
fn commit(
    ctx: &ToolContext,
    resolved: &[Resolved<'_>],
    read_versions: &std::collections::HashMap<String, String>,
    recorder: Option<&dyn MutationRecorder>,
) -> ToolExecutionResult {
    // 先把模型声明的路径 token 换算成规范化键，供各 hunk 查表。
    let declared = match declared_versions(ctx, read_versions) {
        Ok(declared) => declared,
        Err(failure) => return failure.into_result(Vec::new()),
    };
    // 全量预检：补丁里每个会落盘的路径都必须位于当前沙箱可写范围。
    let targets = write_targets(resolved);
    if let Err(failure) = super::sandbox_gate::ensure_writable(ctx, &targets) {
        return failure.into_result(Vec::new());
    }
    // 全量预检：补丁里每个会修改**已存在文件**的路径都必须带回读版本。
    // 任一缺失即整批零写入（多文件补丁不能“改一半再报没读过”）。
    if let Some(failure) = precheck_versions(ctx, resolved, &declared) {
        return failure.into_result(Vec::new());
    }
    let mut changes: Vec<FileChange> = Vec::new();
    let mut partial = false;
    for plan in resolved {
        let expected = expected_for(plan, &declared);
        match commit_one(ctx, plan, expected.as_deref(), recorder) {
            Ok(Some(change)) => changes.push(change),
            // 无实际变更：不写盘，但如实标记 partial。
            Ok(None) => partial = true,
            Err(failure) => {
                // 源文件可能**已经写入**（随后目录/rename 失败）：先计入已提交变更，
                // 再报失败——否则 UI 会漏掉这次真实发生的写盘。
                if let Some(change) = failure.committed {
                    changes.push(*change);
                }
                return failure.cause.into_result(changes);
            }
        }
    }
    if changes.is_empty() {
        return ToolFailure::new(
            ToolErrorCode::NoChanges,
            "patch produced no changes; file content already matches the patch result",
        )
        .into_result(Vec::new());
    }
    ToolExecutionResult::Edit {
        changes,
        partial,
        skipped_noops: Vec::new(),
    }
}

/// 模型声明的 `read_versions`：路径文本 → 规范化键 → token。
fn declared_versions(
    ctx: &ToolContext,
    read_versions: &std::collections::HashMap<String, String>,
) -> ToolResult<std::collections::HashMap<String, String>> {
    let mut declared = std::collections::HashMap::with_capacity(read_versions.len());
    for (raw, token) in read_versions {
        let Ok(target) = path::resolve(ctx, raw) else {
            // 声明了无法解析的路径：不静默忽略，直接判为非法参数。
            return Err(ToolFailure::invalid(format!(
                "read_versions entry '{raw}' cannot be resolved against the workspace"
            )));
        };
        declared.insert(read_version::canonical_key(&target), token.clone());
    }
    Ok(declared)
}

/// 某个 hunk 的期望 token：Update/Delete 取源路径，Add 没有（新文件）。
fn expected_for(
    plan: &Resolved<'_>,
    declared: &std::collections::HashMap<String, String>,
) -> Option<String> {
    match plan {
        Resolved::Add { .. } => None,
        Resolved::Delete { target } | Resolved::Update { target, .. } => {
            Some(read_version::canonical_key(target)).and_then(|key| declared.get(&key).cloned())
        }
    }
}

/// 全量预检：会修改已存在文件的 hunk 必须带回读版本，且当前磁盘内容与之相符。
///
/// 只做**路径级 + 只读元数据**检查；真正的写前复核在 [`commit_one`] 的路径锁内。
/// 目录项/文件身份的任何变化都要求模型重新读取。
fn precheck_versions(
    ctx: &ToolContext,
    resolved: &[Resolved<'_>],
    declared: &std::collections::HashMap<String, String>,
) -> Option<ToolFailure> {
    for plan in resolved {
        let (target, is_delete) = match plan {
            Resolved::Add { target, .. } => {
                if let Err(failure) = read_version::require_missing(target) {
                    return Some(failure);
                }
                continue;
            }
            Resolved::Delete { target } => (target, true),
            Resolved::Update { target, .. } => (target, false),
        };
        // 没有登记表（只读调用/单元测试）时不做 token 核对；生产执行器一律注入。
        let Some(registry) = ctx.reads.as_ref() else {
            continue;
        };
        let key = read_version::canonical_key(target);
        // 破坏性 Delete 在预检阶段即严格拦截外部变更；Update 延后到锁内结合 hunk 是否仍唯一匹配分级裁决。
        if is_delete {
            let resolved_target = path::write_target(target);
            let current = match mutation::read_write_target(&resolved_target) {
                Ok(image) => image,
                Err(error) => return Some(path::map_io_error(&error, "read", target)),
            };
            if let Err(failure) = read_version::require_read_version_if_tracked(
                registry,
                &key,
                &path::display(target),
                &current,
            ) {
                return Some(failure);
            }
        }
        // 模型显式提供了 read_versions[path] 时同步核对（拒绝伪造/过期 token）；省略则直接放行。
        if let Some(declared_token) = declared.get(&key)
            && let Err(failure) = read_version::require_declared(
                registry,
                &key,
                &path::display(target),
                declared_token,
            )
        {
            return Some(failure);
        }
    }
    None
}

/// 提交阶段失败：普通错误，或「源文件已写入、后续移动失败」时附带的已提交变更。
struct CommitFailure {
    cause: ToolFailure,
    /// 已落盘但后续步骤失败的文件变更。装箱：`FileChange` 现在携带差异正文，
    /// 直接内联会让 `Result<_, CommitFailure>` 的错误变体过大（clippy）。
    committed: Option<Box<FileChange>>,
}

impl From<ToolFailure> for CommitFailure {
    fn from(cause: ToolFailure) -> Self {
        Self {
            cause,
            committed: None,
        }
    }
}

/// 落盘单个 hunk；无实际变更时返回 `Ok(None)`。
///
/// 捕获与写入同处一个临界区：before / planned-after 持久化 ACK 之后才发生任何 IO。
/// 补丁会落盘的全部路径（新增/修改/删除/移动目标）。
fn write_targets<'a>(resolved: &'a [Resolved<'a>]) -> Vec<&'a Path> {
    let mut targets = Vec::new();
    for plan in resolved {
        match plan {
            Resolved::Add { target, .. } | Resolved::Delete { target } => {
                targets.push(target.as_path());
            }
            Resolved::Update {
                target, move_to, ..
            } => {
                targets.push(target.as_path());
                if let Some(destination) = move_to {
                    targets.push(destination.as_path());
                }
            }
        }
    }
    targets
}

fn commit_one(
    ctx: &ToolContext,
    plan: &Resolved<'_>,
    expected: Option<&str>,
    recorder: Option<&dyn MutationRecorder>,
) -> Result<Option<FileChange>, CommitFailure> {
    match plan {
        Resolved::Add { hunk, target } => {
            let Hunk::Add { lines, .. } = hunk else {
                return Err(internal_error("add hunk mismatch").into());
            };
            if lines.is_empty() {
                return Ok(None);
            }
            let source = SourceText {
                bom: false,
                newline: Newline::Lf,
                lines: Vec::new(),
                trailing_newline: true,
            };
            let bytes = source.encode(lines);
            let (diff, counts) = diff_lines(&[], lines, true, true, 0, bytes.len());
            let paths = [target.as_path()];
            let _cross = mutation::lock_external(&paths)?;
            lock::with_path_locks(&paths, || {
                let before = mutation::read_entry(target)
                    .map_err(|error| path::map_io_error(&error, "stat", target))?;
                // 锁内复核：目录项必须仍不存在（防止“新建”覆盖别人刚建的文件）。
                read_version::require_missing(target)?;
                let planned = mutation::planned_regular(&before, bytes.clone());
                let change = PathMutation {
                    operation: MutationOperation::Create,
                    path: target.clone(),
                    target: target.clone(),
                    before,
                    planned_after: planned,
                    expected_version: None,
                };
                mutation::capture(recorder, vec![change], || write_bytes(target, &bytes))?;
                if let Some(registry) = ctx.reads.as_ref() {
                    read_version::refresh_from_disk(registry, target);
                }
                Ok(Some(FileChange {
                    path: target.clone(),
                    added: counts.added,
                    removed: counts.removed,
                    kind: FileChangeKind::Added,
                    diff: Some(diff),
                    external_change_warning: false,
                }))
            })
        }
        Resolved::Delete { target } => {
            // 旧内容不可读（二进制/非 UTF-8）不改变删除能力：仍删，差异标为不可用。
            let (diff, removed) = match read_source(target) {
                Ok((lines, bytes, _)) => {
                    let (diff, counts) = diff_lines(&lines, &[], true, true, bytes, 0);
                    (diff, counts.removed)
                }
                Err(failure) => (
                    FileDiff::Unavailable {
                        reason: unavailable_reason(&failure),
                    },
                    0,
                ),
            };
            let paths = [target.as_path()];
            let _cross = mutation::lock_external(&paths)?;
            lock::with_path_locks(&paths, || {
                mutation::ensure_single_link(target)?;
                let before = mutation::read_entry(target)
                    .map_err(|error| path::map_io_error(&error, "stat", target))?;
                // 锁内复核读版本：目录项内容/身份必须与读取时一致；未读文件以锁内真实镜像填充 CAS token。
                let token = match ctx.reads.as_ref() {
                    Some(registry) => {
                        let key = read_version::canonical_key(target);
                        if let Some(declared) = expected {
                            read_version::require_declared(
                                registry,
                                &key,
                                &path::display(target),
                                declared,
                            )?;
                        }
                        read_version::require_read_version_if_tracked(
                            registry,
                            &key,
                            &path::display(target),
                            &before,
                        )?
                    }
                    None => Some(crate::platform::version_token_of(&before)),
                };
                let is_symlink = before.kind == crate::platform::RawKind::Symlink;
                let delete_key = read_version::canonical_key(target);
                let change = PathMutation {
                    operation: MutationOperation::Delete,
                    path: target.clone(),
                    target: target.clone(),
                    before,
                    planned_after: crate::platform::RawImage::missing(),
                    expected_version: token.clone(),
                };
                mutation::capture(recorder, vec![change], || {
                    crate::platform::remove_entry(target)
                })?;
                if let Some(registry) = ctx.reads.as_ref()
                    && !is_symlink
                {
                    registry.remove(&delete_key);
                }
                Ok(Some(FileChange {
                    path: target.clone(),
                    added: 0,
                    removed,
                    kind: FileChangeKind::Deleted,
                    diff: Some(diff),
                    external_change_warning: false,
                }))
            })
        }
        Resolved::Update {
            hunk,
            target,
            move_to,
        } => {
            let Hunk::Update { blocks, .. } = hunk else {
                return Err(internal_error("update hunk mismatch").into());
            };
            // 写入/移动的真实目标：链接写入落到物理文件，移动操作目录项本身。
            let resolved = path::write_target(target);
            let mut paths: Vec<&Path> = vec![target.as_path()];
            if resolved != *target {
                paths.push(resolved.as_path());
            }
            if let Some(destination) = move_to {
                paths.push(destination.as_path());
            }
            let _cross = mutation::lock_external(&paths)?;
            lock::with_path_locks(&paths, || {
                let before_image = mutation::read_write_target(&resolved)
                    .map_err(|error| path::map_io_error(&error, "read", target))?;
                // 锁内复核读版本：外部变更后若 hunk 仍唯一匹配则放行并附告警，失配返回 StaleRead。
                let version_check = match ctx.reads.as_ref() {
                    Some(registry) => {
                        let key = read_version::canonical_key(&resolved);
                        if let Some(declared) = expected {
                            read_version::require_declared(
                                registry,
                                &key,
                                &path::display(target),
                                declared,
                            )?;
                        }
                        read_version::check_edit_version(registry, &key, &before_image)
                    }
                    None => read_version::EditVersionCheck {
                        expected_version: crate::platform::version_token_of(&before_image),
                        modified_externally: false,
                    },
                };
                let bytes = before_image.bytes.clone();
                let source = SourceText::parse(&bytes)?;
                let before = source.lines.clone();
                let after = match locate::apply_blocks(&before, blocks, target) {
                    Ok(after) => after,
                    Err(failure) if version_check.modified_externally => {
                        return Err(ToolFailure::new(
                            ToolErrorCode::StaleRead,
                            format!(
                                "{} changed on disk since it was read and patch context no longer matches ({}); read it again before editing",
                                path::display(target),
                                failure.message
                            ),
                        )
                        .into());
                    }
                    Err(failure) => return Err(failure.into()),
                };
                let encoded = source.encode(&after);
                // 差异与计数同源：都来自本次真实 before/after，不按输入 patch 统计。
                let (diff, counts) = diff_lines(
                    &before,
                    &after,
                    source.trailing_newline,
                    source.trailing_newline,
                    bytes.len(),
                    encoded.len(),
                );
                let same_content = before == after;
                match move_to {
                    None => {
                        // 内容没有实际变化：不写盘，如实标记 partial。
                        if same_content {
                            return Ok(None);
                        }
                        mutation::ensure_single_link(&resolved)?;
                        let planned = mutation::planned_regular(&before_image, encoded.clone());
                        let change = PathMutation {
                            operation: MutationOperation::Update,
                            path: target.clone(),
                            target: resolved.clone(),
                            before: before_image,
                            planned_after: planned,
                            expected_version: Some(version_check.expected_version.clone()),
                        };
                        mutation::capture(recorder, vec![change], || {
                            write_bytes(&resolved, &encoded)
                        })?;
                        if let Some(registry) = ctx.reads.as_ref() {
                            read_version::refresh_from_disk(registry, &resolved);
                            if resolved != *target {
                                read_version::refresh_from_disk(registry, target);
                            }
                        }
                        Ok(Some(FileChange {
                            path: target.clone(),
                            added: counts.added,
                            removed: counts.removed,
                            kind: FileChangeKind::Updated,
                            diff: Some(diff),
                            external_change_warning: version_check.modified_externally,
                        }))
                    }
                    Some(destination) => {
                        // 锁内复核：目标在解析之后被谁创建了也不能覆盖（与 Add 同口径）。
                        // 解析阶段只查过一次 `exists()`，那是锁外判断。
                        read_version::require_missing(destination)?;
                        // 纯移动不重写源文件；只有内容变化时才写。
                        let mut changes: Vec<PathMutation> = Vec::new();
                        if !same_content {
                            mutation::ensure_single_link(&resolved)?;
                            // 无链接间接时 resolved == target：内容更新与目录项移动发生在
                            // 同一路径上，而工具结束后的观察只能看到最终 Missing。这里合成
                            // 一条 MoveSource（before 取写前内容），否则同路径两条 mutation
                            // 会被线性检查误判为第三方交错写，整轮永久不可恢复。
                            if resolved != *target {
                                changes.push(PathMutation {
                                    operation: MutationOperation::Update,
                                    path: target.clone(),
                                    target: resolved.clone(),
                                    before: before_image.clone(),
                                    planned_after: mutation::planned_regular(
                                        &before_image,
                                        encoded.clone(),
                                    ),
                                    expected_version: Some(version_check.expected_version.clone()),
                                });
                            }
                        }
                        let entry_before = mutation::read_entry(target)
                            .map_err(|error| path::map_io_error(&error, "stat", target))?;
                        let destination_before = mutation::read_entry(destination)
                            .map_err(|error| path::map_io_error(&error, "stat", destination))?;
                        // `MoveSource` 移动的是**目录项**而非跟随后的内容：期望版本必须按
                        // 目录项自身重算（符号链接源与读取时跟随目标的 token 天然不同），
                        // 否则持久层的 before 重算会误判成「读取后被外部修改」。
                        let entry_version = crate::platform::version_token_of(&entry_before);
                        changes.push(PathMutation {
                            operation: MutationOperation::MoveSource,
                            path: target.clone(),
                            target: target.clone(),
                            before: entry_before,
                            planned_after: crate::platform::RawImage::missing(),
                            expected_version: Some(entry_version),
                        });
                        changes.push(PathMutation {
                            operation: MutationOperation::MoveDestination,
                            path: target.clone(),
                            target: destination.clone(),
                            before: destination_before,
                            planned_after: mutation::planned_regular(
                                &before_image,
                                encoded.clone(),
                            ),
                            expected_version: None,
                        });
                        let committed = FileChange {
                            path: target.clone(),
                            added: counts.added,
                            removed: counts.removed,
                            kind: FileChangeKind::Updated,
                            diff: Some(diff.clone()),
                            external_change_warning: version_check.modified_externally,
                        };
                        let src_key = read_version::canonical_key(target);
                        mutation::capture(recorder, changes, || {
                            if !same_content {
                                write_bytes(&resolved, &encoded)?;
                            }
                            if let Some(parent) = destination.parent()
                                && !parent.as_os_str().is_empty()
                            {
                                std::fs::create_dir_all(parent)?;
                            }
                            std::fs::rename(target, destination)
                        })
                        .map_err(|failure| CommitFailure {
                            committed: (!same_content).then(|| Box::new(committed.clone())),
                            cause: failure,
                        })?;
                        if let Some(registry) = ctx.reads.as_ref() {
                            if resolved == *target {
                                registry.remove(&src_key);
                            } else {
                                read_version::refresh_from_disk(registry, &resolved);
                            }
                            read_version::refresh_from_disk(registry, destination);
                        }
                        Ok(Some(FileChange {
                            path: target.clone(),
                            added: counts.added,
                            removed: counts.removed,
                            kind: FileChangeKind::Moved {
                                to: destination.clone(),
                            },
                            diff: Some(diff),
                            external_change_warning: version_check.modified_externally,
                        }))
                    }
                }
            })
        }
    }
}

/// 读取文本源：行、原始字节数、是否以换行结尾（删除前统计差异用）。
fn read_source(target: &Path) -> ToolResult<(Vec<String>, usize, bool)> {
    let bytes =
        std::fs::read(target).map_err(|error| path::map_io_error(&error, "read", target))?;
    let source = SourceText::parse(&bytes)?;
    Ok((source.lines, bytes.len(), source.trailing_newline))
}

/// 读取失败 → 差异不可用的稳定原因。
fn unavailable_reason(failure: &ToolFailure) -> crate::chat::tools::DiffUnavailableReason {
    match failure.code {
        ToolErrorCode::Binary => crate::chat::tools::DiffUnavailableReason::Binary,
        ToolErrorCode::NotUtf8 => crate::chat::tools::DiffUnavailableReason::NotUtf8,
        _ => crate::chat::tools::DiffUnavailableReason::ReadFailed,
    }
}

/// 原子写入单个文件（同目录临时文件 + rename）；调用方已持有路径锁。
pub(super) fn write_bytes(resolved: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = resolved.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    crate::platform::write_file_atomic(resolved, bytes)
}

/// 内部一致性错误（hunk 类型与解析结果不匹配，理论上不可达）。
fn internal_error(message: impl Into<String>) -> ToolFailure {
    ToolFailure::new(ToolErrorCode::Io, message)
}

#[cfg(test)]
mod tests;

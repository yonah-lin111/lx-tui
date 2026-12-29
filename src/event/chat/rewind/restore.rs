//! 撤销的后台执行：预检 → 逐路径恢复 → 补偿 → 最终 DB 事务。
//!
//! 运行在 `spawn_blocking` 的独立 SQLite 连接上；事件循环只接收结果并刷新视图。
//! 文件系统与 SQLite 不能共享一个事务，因此失败时明确区分「已补偿」与
//! `recovery_required`，绝不谎报原子成功。

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::app::effects::{Effect, RewindRequest};
use crate::app::state::{AppState, RewindAction};
use crate::app::toast::{Toast, ToastKind};
use crate::db::chat::rewind::{
    FileAvailability, OP_FAILED, OP_FILES_RESTORED, OP_RECOVERY_REQUIRED, OP_RESTORING,
    RestorePath, RestorePlan, RewindCommit,
};
use crate::db::{Database, DbError};
use crate::event::Persistence;
use crate::git::{self, WorktreeIdentity};
use crate::platform::{RawImage, RawKind, read_raw};
use crate::tiling::PaneId;

use super::RewindOutcome;

/// 在独立连接上执行一次撤销。
pub(super) fn execute(db_path: &Path, workspace: &Path, request: &RewindRequest) -> RewindOutcome {
    let database = match Database::open(db_path) {
        Ok(database) => database,
        Err(error) => return failed(format!("rewind database unavailable: {}", error.code())),
    };
    run(&database, workspace, request)
}

pub(super) fn run(database: &Database, workspace: &Path, request: &RewindRequest) -> RewindOutcome {
    // 异常退出遗留的未完成操作：不自动重跑，避免重复副作用。读取失败不能当成“没有”。
    match database.unfinished_operation(&request.session_id) {
        Ok(Some(unfinished)) => {
            return failed(format!(
                "an unfinished rewind ({}) blocks this session; recover the files manually before retrying",
                unfinished.phase
            ));
        }
        Ok(None) => {}
        Err(error) => {
            return failed(format!("rewind preflight failed: {}", error.code()));
        }
    }
    // 幂等重放：同 operation id 已成功时只返回原结果，不再动文件/对话。
    match database.operation(&request.operation_id) {
        Ok(Some(operation)) if operation.phase == crate::db::chat::rewind::OP_COMMITTED => {
            return RewindOutcome::Succeeded {
                action: request.action,
                restored_files: 0,
                already_restored: true,
                user_text: operation.user_text,
                deleted: request.action.deletes_conversation(),
                session_deleted: false,
            };
        }
        Ok(Some(operation)) => {
            return failed(format!(
                "a previous rewind is unfinished ({}); recover the files manually before retrying",
                operation.phase
            ));
        }
        Ok(None) => {}
        Err(error) => {
            return failed(format!("rewind preflight failed: {}", error.code()));
        }
    }
    // 跨进程 session guard 覆盖“预检 → 文件恢复 → 最终提交 → 补偿”全程；仅删对话同样持有。
    let _session_guard = match crate::platform::try_lock_session(&request.session_id) {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            return failed(
                "another lx instance is running this session; nothing was rewritten".to_string(),
            );
        }
        Err(error) => {
            return failed(format!("session lock failed: {error}"));
        }
    };
    let plan = match database.restore_plan(
        workspace,
        &request.session_id,
        &request.target_user_message_id,
    ) {
        Ok(plan) => plan,
        Err(DbError::RewindTargetChanged) | Err(DbError::SessionMissing) => {
            return failed("the latest turn changed; nothing was rewritten".to_string());
        }
        Err(DbError::RewindUnavailable) => return failed_unavailable(),
        Err(error) => return failed(format!("rewind preflight failed: {}", error.code())),
    };
    if plan.revision != i64::try_from(request.expected_revision).unwrap_or(-1) {
        return failed("the session changed; nothing was rewritten".to_string());
    }
    let already_restored = matches!(plan.availability, FileAvailability::AlreadyRestored);
    if request.action.reverts_files() {
        match plan.availability {
            // 仅恢复文件是幂等无操作：不建 operation、不动文件、不再插新 tip。
            FileAvailability::AlreadyRestored if request.action == RewindAction::RevertOnly => {
                return RewindOutcome::Succeeded {
                    action: request.action,
                    restored_files: 0,
                    already_restored: true,
                    user_text: plan.user_text,
                    deleted: false,
                    session_deleted: false,
                };
            }
            // 组合操作此时只删对话；不覆盖别人后来的修改。
            FileAvailability::AlreadyRestored | FileAvailability::KnownEmpty => {}
            FileAvailability::Incomplete => {
                return failed(
                    "file snapshot is incomplete (interleaved writes); nothing was rewritten"
                        .to_string(),
                );
            }
            FileAvailability::Unavailable => return failed_unavailable(),
            FileAvailability::Ready { .. } => {}
        }
    }
    // 操作记录先于任何文件写入：崩溃后据此判定，且最终事务必须能找到它。
    if let Err(error) = database.begin_operation(
        workspace,
        &request.operation_id,
        &request.session_id,
        &request.target_user_message_id,
        i64::try_from(request.expected_revision).unwrap_or(-1),
        request.action.as_str(),
        &request.user_text,
    ) {
        return failed(format!("rewind operation record failed: {}", error.code()));
    }
    let mut restored: Option<Restored> = None;
    if request.action.reverts_files() && matches!(plan.availability, FileAvailability::Ready { .. })
    {
        match restore_files(database, request, &plan) {
            Ok(finished) => restored = Some(finished),
            Err(failure) => {
                // 预检/加锁失败不改文件，但 operation 行已经存在；不结算会让该会话
                // 永久被 unfinished_operation 挡住。写失败已由 restore_files 标成
                // failed/recovery_required，这里只处理仍停在 preparing/restoring 的情况。
                if let Ok(Some(operation)) = database.operation(&request.operation_id)
                    && matches!(
                        operation.phase.as_str(),
                        crate::db::chat::rewind::OP_PREPARING | OP_RESTORING
                    )
                {
                    let _ = database.set_operation_phase(
                        &request.operation_id,
                        OP_FAILED,
                        Some("restore preflight failed"),
                    );
                }
                return failure;
            }
        }
    }
    let restored_files = restored.as_ref().map_or(0, |finished| finished.count);
    let message_attachments = if request.action.fills_draft() {
        database
            .load_message_attachments(&request.target_user_message_id)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let commit = RewindCommit {
        operation_id: request.operation_id.clone(),
        session_id: request.session_id.clone(),
        target_user_message_id: request.target_user_message_id.clone(),
        expected_revision: i64::try_from(request.expected_revision).unwrap_or(-1),
        kind: request.action.notice_kind().to_string(),
        delete_conversation: request.action.deletes_conversation(),
        revert_files: request.action.reverts_files() && !already_restored,
        restored_file_count: i64::try_from(restored_files).unwrap_or(0),
        files_already_restored: already_restored,
    };
    match database.commit_rewind(workspace, &commit) {
        Ok(committed) => {
            let _ = database.set_operation_phase(
                &request.operation_id,
                crate::db::chat::rewind::OP_COMMITTED,
                None,
            );
            let _ = database.prune_orphan_images(&request.session_id);
            let user_text = if request.action.fills_draft() {
                rewrite_missing_image_refs(workspace, &committed.user_text, &message_attachments)
            } else {
                String::new()
            };
            RewindOutcome::Succeeded {
                action: request.action,
                restored_files,
                already_restored,
                user_text,
                deleted: request.action.deletes_conversation(),
                session_deleted: committed.session_deleted,
            }
        }
        Err(error) => {
            // 文件已回退而最终事务失败：尝试补偿回执行前状态。
            let compensated = restored.as_ref().map(|finished| {
                compensate(&plan.paths, &finished.restored_to, &finished.preimages)
            });
            let _ = database.set_operation_phase(
                &request.operation_id,
                if compensated == Some(false) {
                    OP_RECOVERY_REQUIRED
                } else {
                    OP_FAILED
                },
                Some(error.code()),
            );
            failed(match compensated {
                Some(true) => "conversation commit failed; file changes were rolled back".to_string(),
                Some(false) => {
                    "conversation commit failed and automatic rollback failed; manual recovery required"
                        .to_string()
                }
                None => format!("conversation commit failed: {}", error.code()),
            })
        }
    }
}

/// 已恢复文件的执行前镜像与“本操作写入的镜像”（补偿判据）。
struct Restored {
    count: usize,
    /// 本次实际写到磁盘上的内容；补偿前必须与当前内容一致。
    restored_to: Vec<RawImage>,
    /// 写入前的磁盘内容；补偿写回它。
    preimages: Vec<RawImage>,
}

/// 恢复文件：路径锁 → 全量预检 → 写入 → 记录进度（session guard 由 `run` 持有）。
fn restore_files(
    database: &Database,
    request: &RewindRequest,
    plan: &RestorePlan,
) -> Result<Restored, RewindOutcome> {
    let targets: Vec<PathBuf> = plan
        .paths
        .iter()
        .map(|path| path.target_path.clone())
        .collect();
    let _paths = match crate::platform::lock_paths(&targets) {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            return Err(failed(
                "timed out waiting for file locks; nothing was rewritten".to_string(),
            ));
        }
        Err(error) => return Err(failed(format!("file lock failed: {error}"))),
    };
    // 全量预检：任一冲突零写入。
    let mut preimages = Vec::with_capacity(plan.paths.len());
    let mut befores = Vec::with_capacity(plan.paths.len());
    for path in &plan.paths {
        let identity = verify_identity(path)?;
        let current = read_raw(&path.target_path, false).map_err(|error| {
            failed(format!(
                "cannot read {}: {error}",
                path.target_path.display()
            ))
        })?;
        let expected = raw_from_record(path, &path.expected_after, identity.as_ref())?;
        if !current.same_content(&expected) {
            return Err(failed(format!(
                "{} changed after this turn; nothing was rewritten",
                path.target_path.display()
            )));
        }
        let before = raw_from_record(path, &path.before, identity.as_ref())?;
        preimages.push(current);
        befores.push(before);
    }
    let _ = database.set_operation_phase(&request.operation_id, OP_RESTORING, None);
    let mut written = 0usize;
    for (index, path) in plan.paths.iter().enumerate() {
        // 写前复检：预检与写入之间，不遵守 advisory lock 的外部程序仍可能改文件。
        let unchanged = read_raw(&path.target_path, false)
            .map(|current| current.same_content(&preimages[index]))
            .unwrap_or(false);
        let failure = if unchanged {
            apply_image(&path.target_path, &befores[index])
                .err()
                .map(|error| error.to_string())
        } else {
            Some("file changed while restoring".to_string())
        };
        if let Some(reason) = failure {
            let compensated = compensate(
                &plan.paths[..written],
                &befores[..written],
                &preimages[..written],
            );
            let _ = database.set_operation_phase(
                &request.operation_id,
                if compensated {
                    OP_FAILED
                } else {
                    OP_RECOVERY_REQUIRED
                },
                Some("restore failed"),
            );
            return Err(failed(if compensated {
                format!(
                    "failed to restore {}: {reason}; changes were rolled back",
                    path.target_path.display()
                )
            } else {
                format!(
                    "failed to restore {}: {reason}; automatic rollback also failed, manual recovery required",
                    path.target_path.display()
                )
            }));
        }
        written += 1;
    }
    let _ = database.set_operation_phase(&request.operation_id, OP_FILES_RESTORED, None);
    Ok(Restored {
        count: written,
        restored_to: befores,
        preimages,
    })
}

/// 逆序补偿已经写入的路径：先确认当前仍是本操作刚写的结果，再恢复执行前镜像。
///
/// `restored_to` 是本操作写入的内容，`preimages` 是写入前的磁盘内容。拿当前内容跟
/// `preimages` 比较是错的：恢复成功后磁盘上恰是 `restored_to`，那样永远判定为冲突，
/// 一个字节也不会回滚。
fn compensate(paths: &[RestorePath], restored_to: &[RawImage], preimages: &[RawImage]) -> bool {
    if paths.len() != restored_to.len() || paths.len() != preimages.len() {
        return false;
    }
    for ((path, written), preimage) in paths.iter().zip(restored_to).zip(preimages).rev() {
        let target = path.target_path.as_path();
        match read_raw(target, false) {
            Ok(current) if current.same_content(written) => {
                if apply_image(target, preimage).is_err() {
                    return false;
                }
            }
            // 补偿前发现被外部修改：停止，避免覆盖别人的写入。
            _ => return false,
        }
    }
    true
}

/// 写入单个镜像。
pub(super) fn apply_image(target: &Path, image: &RawImage) -> std::io::Result<()> {
    match image.kind {
        RawKind::Missing => crate::platform::remove_entry(target),
        RawKind::Regular => crate::platform::write_raw_regular(target, image),
        RawKind::Symlink => {
            let link = image.link_target.as_deref().ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "symlink target missing")
            })?;
            crate::platform::write_raw_symlink(target, link)
        }
    }
}

/// 校验实际目标仍属于同一 worktree / HEAD 身份；返回当前身份供 blob 读取。
pub(super) fn verify_identity(
    path: &RestorePath,
) -> Result<Option<WorktreeIdentity>, RewindOutcome> {
    verify_chain(path)?;
    let target = path.target_path.as_path();
    let current = git::identify(target);
    match (&path.worktree_root, &current) {
        (None, None) => Ok(None),
        (Some(root), Some(identity)) => {
            // 两侧都按同一套无损编码比较；直接 to_string_lossy 会漏掉非 UTF-8 路径。
            let same = crate::platform::encode_path(&identity.root) == *root
                && path.git_dir.as_deref().is_some_and(|git_dir| {
                    crate::platform::encode_path(&identity.git_dir) == git_dir
                })
                && path.head_ref == identity.head_ref
                && path.head_oid == identity.head_oid;
            if same {
                Ok(Some(identity.clone()))
            } else {
                Err(failed(format!(
                    "{} is no longer in the recorded worktree/HEAD; nothing was rewritten",
                    path.target_path.display()
                )))
            }
        }
        _ => Err(failed(format!(
            "{} changed its Git identity; nothing was rewritten",
            path.target_path.display()
        ))),
    }
}

/// 捕获时的路径链复核：祖先目录未被替换、中间目录不是符号链接。
///
/// 旧记录没有锚点（两列都为 NULL）时只做内容校验；只有一侧有值是损坏记录，拒绝。
fn verify_chain(path: &RestorePath) -> Result<(), RewindOutcome> {
    match (&path.anchor_path, &path.anchor_canonical) {
        (Some(anchor), Some(canonical)) => {
            crate::platform::verify_path_chain(anchor, canonical, &path.target_path).map_err(
                |error| {
                    failed(format!(
                        "{} path chain changed: {error}; nothing was rewritten",
                        path.target_path.display()
                    ))
                },
            )
        }
        (None, None) => Ok(()),
        _ => Err(failed(format!(
            "{} has an incomplete path anchor; nothing was rewritten",
            path.target_path.display()
        ))),
    }
}

/// DB 镜像 → 原始镜像；字节缺失时回退项目对象库。
pub(super) fn raw_from_record(
    _path: &RestorePath,
    record: &crate::db::chat::ImageRecord,
    identity: Option<&WorktreeIdentity>,
) -> Result<RawImage, RewindOutcome> {
    match record.kind.as_str() {
        "missing" => Ok(RawImage::missing()),
        "symlink" => Ok(RawImage::symlink(crate::platform::decode_path(
            record
                .link_target
                .as_deref()
                .ok_or_else(|| failed("snapshot symlink target missing".to_string()))?,
        ))),
        "regular" => {
            let bytes = if let Some(bytes) = &record.bytes {
                bytes.clone()
            } else if let (Some(oid), Some(identity)) = (record.git_oid.as_deref(), identity) {
                git::read_blob(identity, oid).ok_or_else(|| {
                    failed("Git blob is gone and no byte backup exists".to_string())
                })?
            } else {
                return Err(failed("file snapshot bytes unavailable".to_string()));
            };
            Ok(RawImage::regular(
                bytes,
                record.mode.and_then(|mode| u32::try_from(mode).ok()),
            ))
        }
        _ => Err(failed("unknown snapshot kind".to_string())),
    }
}

fn failed_unavailable() -> RewindOutcome {
    failed("file snapshot unavailable for this turn".to_string())
}

fn failed(message: String) -> RewindOutcome {
    RewindOutcome::Failed { message }
}

/// Rewind 回填草稿前刷新受管图片 mtime；若桌面等外部原图已被删除，自动将标记改写为 `~/.lx-t[-dev]/images/<session_id>/` 下的归档路径。
fn rewrite_missing_image_refs(
    workspace: &Path,
    raw_text: &str,
    attachments: &[crate::db::chat::MessageAttachmentMeta],
) -> String {
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    for att in attachments {
        if att.kind != crate::db::chat::MessageAttachmentKind::Image {
            continue;
        }
        let Some(ref managed_str) = att.source_path else {
            continue;
        };
        let managed_path = Path::new(managed_str);
        crate::platform::touch_session_image_if_managed(managed_path);
        if !managed_path.is_file() {
            continue;
        }
        let original_path = {
            let p = Path::new(&att.label);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                workspace.join(p)
            }
        };
        if original_path.is_file() {
            continue;
        }
        if let (Some(start), Some(end)) = (att.marker_start, att.marker_end)
            && start < end
            && end <= raw_text.len()
            && raw_text.is_char_boundary(start)
            && raw_text.is_char_boundary(end)
            && let Some(mut replacement) = crate::app::markdown::format_reference(
                crate::app::markdown::ReferKind::Image,
                managed_path,
            )
        {
            if raw_text[start..end].ends_with(' ') {
                replacement.push(' ');
            }
            replacements.push((start, end, replacement));
        }
    }
    if replacements.is_empty() {
        return raw_text.to_string();
    }
    replacements.sort_by_key(|(start, _, _)| std::cmp::Reverse(*start));
    let mut out = raw_text.to_string();
    for (start, end, replacement) in replacements {
        out.replace_range(start..end, &replacement);
    }
    out
}

/// 执行受保护的未答末轮快速撤回：
/// 1. 取得非阻塞 session 锁；
/// 2. 先校验附件可读性（读取失败或图片原图与托管副本均不可用时直接中止，零删除）；
/// 3. 调用 `take_back_unanswered_turn` 精确删末轮用户/助手对（不回滚文件、不写 Rewind notice）；
/// 4. 仅在发起窗格草稿为空时回填原稿与受保护 span；其他窗格只同步历史。
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_take_back_unanswered_turn(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    user_message_id: &str,
    assistant_message_id: &str,
    expected_revision: u64,
    frozen_draft: &str,
    frozen_spans: &crate::app::markdown::TrackedSpans,
) -> bool {
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        return false;
    };
    let Some(db) = persistence.database() else {
        return false;
    };
    let _guard = match crate::platform::try_lock_session(session_id) {
        Ok(Some(g)) => g,
        Ok(None) | Err(_) => {
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Warning,
                    "Session is busy; kept interrupted turn",
                    Some(pane),
                    Instant::now(),
                ),
            );
            return true;
        }
    };

    // 先验证附件元数据可读且所有图片附件至少有原图或托管副本可用；绝不静默丢附件后删除消息。
    let attachments = match db.load_message_attachments(user_message_id) {
        Ok(list) => list,
        Err(err) => {
            tracing::warn!(%err, message = %user_message_id, "take-back aborted: attachment load failed");
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Warning,
                    "Cannot restore attachments; kept interrupted turn",
                    Some(pane),
                    Instant::now(),
                ),
            );
            return true;
        }
    };
    for att in &attachments {
        if att.kind != crate::db::chat::MessageAttachmentKind::Image {
            continue;
        }
        let orig = {
            let p = Path::new(&att.label);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                workspace.join(p)
            }
        };
        let managed_ok = att
            .source_path
            .as_deref()
            .is_some_and(|s| Path::new(s).is_file());
        if !orig.is_file() && !managed_ok {
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Warning,
                    "Cannot restore image attachment; kept interrupted turn",
                    Some(pane),
                    Instant::now(),
                ),
            );
            return true;
        }
    }

    // 删库前先核对发起窗格仍绑定该会话且未输入新草稿，防止切换会话后误删旧会话消息。
    let pane_still_eligible = state.pane_anywhere(pane).is_some_and(|t| {
        t.lx.chat.session_id.as_deref() == Some(session_id)
            && (t.lx.input.trim().is_empty() || t.lx.input.trim() == frozen_draft.trim())
    });
    if !pane_still_eligible {
        if let Some(t) = state.pane_mut_anywhere(pane)
            && t.lx.chat.session_id.as_deref() == Some(session_id)
        {
            t.lx.chat.main_stopped = false;
        }
        return false;
    }

    let req = crate::db::chat::TakeBackUnansweredTurn {
        session_id: session_id.to_string(),
        user_message_id: user_message_id.to_string(),
        assistant_message_id: assistant_message_id.to_string(),
        expected_revision: i64::try_from(expected_revision).unwrap_or(0),
    };
    let committed = match persistence.take_back_unanswered_turn(&workspace, &req) {
        Ok(ok) => ok,
        Err(err) => {
            tracing::debug!(%err, session = %session_id, "take-back rejected by db guard");
            if let Some(t) = state.pane_mut_anywhere(pane)
                && t.lx.chat.session_id.as_deref() == Some(session_id)
            {
                t.lx.chat.main_stopped = false;
            }
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Warning,
                    "Could not take back turn; kept interrupted turn",
                    Some(pane),
                    Instant::now(),
                ),
            );
            return true;
        }
    };

    let base_text = if frozen_draft.trim().is_empty() {
        committed.user_text.as_str()
    } else {
        frozen_draft
    };
    let restored_text = rewrite_missing_image_refs(&workspace, base_text, &attachments);

    // 仅发起窗格恢复可编辑草稿（若期间已输入新草稿则绝不覆盖）。
    if let Some(target) = state.pane_mut_anywhere(pane)
        && target.lx.chat.session_id.as_deref() == Some(session_id)
    {
        if committed.session_deleted {
            target.lx.chat.session_id = None;
            target.lx.chat.messages.clear();
            target.lx.chat.notices.clear();
            target.lx.chat.revision = 0;
        } else {
            target.lx.chat.revision = u64::try_from(committed.new_revision).unwrap_or(0);
            target
                .lx
                .chat
                .messages
                .retain(|m| m.id != user_message_id && m.id != assistant_message_id);
        }
        if target.lx.input.trim().is_empty() || target.lx.input.trim() == frozen_draft.trim() {
            if restored_text == frozen_draft {
                target
                    .lx
                    .replace_input_with_spans(&restored_text, frozen_spans);
            } else {
                target.lx.replace_input(&restored_text);
            }
        }
        target.lx.chat.main_stopped = false;
    }
    crate::app::update::mark_pane_layout_dirty(state, pane);

    // 同进程其他挂载该会话的窗格仅同步历史，绝不回填草稿。
    for other in state.all_lx_pane_ids() {
        if other == pane {
            continue;
        }
        let matches = state
            .pane_anywhere(other)
            .is_some_and(|p| p.lx.chat.session_id.as_deref() == Some(session_id));
        if !matches {
            continue;
        }
        if committed.session_deleted {
            if let Some(p) = state.pane_mut_anywhere(other) {
                p.lx.chat.session_id = None;
                p.lx.chat.messages.clear();
                p.lx.chat.notices.clear();
                p.lx.chat.revision = 0;
            }
        } else {
            let expected_generation = state
                .pane_anywhere(other)
                .map_or(0, |p| p.lx.chat.generation_counter);
            state.effects.push(Effect::LoadChatSession {
                pane: other,
                session_id: session_id.to_string(),
                intent: crate::app::effects::LoadChatIntent::Reconcile {
                    expected_generation,
                    min_revision: Some(u64::try_from(committed.new_revision).unwrap_or(0)),
                },
            });
        }
        crate::app::update::mark_pane_layout_dirty(state, other);
    }
    true
}

#[cfg(test)]
mod tests;

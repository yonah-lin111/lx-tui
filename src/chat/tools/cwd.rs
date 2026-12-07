//! `change_directory` 工具的参数解析、目录解析与 D3 分层授权判定。
//!
//! 边界：纯逻辑模块，零 UI/app/event 依赖；`abbreviate_home` 只读环境变量，不执行磁盘 IO。

use std::path::{Path, PathBuf};

use crate::config::sandbox::SandboxMode;
use crate::platform::sandbox::roots::{
    canonical_parent_or_ancestor, normalize_path, path_starts_with, paths_equal,
    resolve_write_target,
};

use super::args::Args;
use super::patch;
use super::types::{ToolErrorCode, ToolFailure};

/// `change_directory` 工具的已校验参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeDirectoryArgs {
    /// 目标目录路径（已去首尾空白且保证非空）。
    pub directory: String,
    /// 可选的切换理由（需要审批时展示给用户）。
    pub reason: Option<String>,
}

/// 严格解析 `change_directory` 参数 JSON（要求非空 `directory`，拒绝未知字段）。
pub fn parse_change_directory_args(
    arguments_json: &str,
) -> Result<ChangeDirectoryArgs, ToolFailure> {
    let args = Args::parse(arguments_json, &["directory", "reason"])?;
    let directory = args.required_str("directory")?.trim().to_string();
    let reason = args
        .optional_str("reason")?
        .map(|text| text.trim().to_string());
    Ok(ChangeDirectoryArgs { directory, reason })
}

/// 把原始目录字符串（支持 `~`、相对路径、绝对路径）解析并规范化为真实存在的目录路径。
pub fn resolve_target_directory(current_cwd: &Path, raw: &str) -> Result<PathBuf, ToolFailure> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ToolFailure::invalid("directory path cannot be empty"));
    }

    let expanded = match crate::platform::expand_tilde_path(trimmed) {
        Some(Ok(path)) => path,
        Some(Err(())) => {
            return Err(ToolFailure::new(
                ToolErrorCode::PathUnresolvable,
                "home directory unavailable; cannot expand '~'",
            ));
        }
        None => PathBuf::from(trimmed),
    };

    let candidate = if expanded.is_absolute() {
        expanded
    } else {
        if current_cwd.as_os_str().is_empty() || !current_cwd.is_absolute() {
            return Err(ToolFailure::new(
                ToolErrorCode::PathUnresolvable,
                "current working directory is not an absolute path",
            ));
        }
        current_cwd.join(expanded)
    };

    let metadata = std::fs::metadata(&candidate).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => ToolFailure::new(
            ToolErrorCode::NotFound,
            format!("directory does not exist: {}", candidate.display()),
        ),
        std::io::ErrorKind::PermissionDenied => ToolFailure::new(
            ToolErrorCode::PermissionDenied,
            format!("directory is not accessible: {}", candidate.display()),
        ),
        _ => ToolFailure::new(
            ToolErrorCode::Io,
            format!("failed to inspect directory {}: {err}", candidate.display()),
        ),
    })?;

    if !metadata.is_dir() {
        return Err(ToolFailure::invalid(format!(
            "path is not a directory: {}",
            candidate.display()
        )));
    }

    std::fs::canonicalize(&candidate)
        .map(|canonical| normalize_path(&canonical))
        .map_err(|err| {
            ToolFailure::new(
                ToolErrorCode::Io,
                format!("failed to resolve directory {}: {err}", candidate.display()),
            )
        })
}

/// 尽量规范化路径；路径不存在或无法解析时退回规范化后的自身。
pub fn canonical_or_self(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(canonical) => normalize_path(&canonical),
        Err(_) => normalize_path(path),
    }
}

/// 按规范化后的平台路径语义判断两个路径是否指向同一位置。
pub fn paths_same(a: &Path, b: &Path) -> bool {
    paths_equal(&canonical_or_self(a), &canonical_or_self(b))
}

/// D3 分层目录切换授权结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CwdAuthorization {
    /// 与当前目录相同，无需切换。
    Unchanged,
    /// 命中内部/白名单/已批准条件，免审批直接放行。
    AutoAllowed,
    /// 外部目录，需要用户审批。
    RequiresApproval,
}

/// D3 目录切换授权判定上下文。
#[derive(Debug, Clone, Copy)]
pub struct CwdAuthContext<'a> {
    pub current_cwd: &'a Path,
    pub startup_cwd: Option<&'a Path>,
    pub sibling_worktrees: &'a [PathBuf],
    pub session_approved_dirs: &'a [PathBuf],
    pub extra_writable_roots: &'a [PathBuf],
    pub sandbox_mode: SandboxMode,
    pub sandbox_allow_all: bool,
}

/// 按 D3 规则判定目标目录是否需要用户审批（统一规范化以防止软链/别名绕过）。
pub fn classify_cwd_target(target: &Path, ctx: &CwdAuthContext<'_>) -> CwdAuthorization {
    let target = canonical_or_self(target);
    let current = canonical_or_self(ctx.current_cwd);
    if paths_equal(&target, &current) {
        return CwdAuthorization::Unchanged;
    }
    if ctx.sandbox_mode == SandboxMode::DangerFullAccess || ctx.sandbox_allow_all {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .startup_cwd
        .is_some_and(|root| path_starts_with(&target, &canonical_or_self(root)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .sibling_worktrees
        .iter()
        .any(|wt| path_starts_with(&target, &canonical_or_self(wt)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .session_approved_dirs
        .iter()
        .any(|dir| path_starts_with(&target, &canonical_or_self(dir)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .extra_writable_roots
        .iter()
        .any(|root| path_starts_with(&target, &canonical_or_self(root)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    CwdAuthorization::RequiresApproval
}

/// 展示用路径缩写：把 `$HOME` 前缀替换为 `~`（纯函数，无磁盘 IO）。
pub fn abbreviate_home(path: &Path) -> String {
    abbreviate_home_with(path, crate::platform::home_dir().as_deref())
}

fn abbreviate_home_with(path: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && let Ok(relative) = path.strip_prefix(home)
    {
        if relative.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", relative.display());
    }
    path.display().to_string()
}

/// 向上查找路径自身或其最近已存在祖先目录（用于未创建路径的 git 边界归属判定）。
fn nearest_existing_dir(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let mut cursor = normalize_path(path);
    loop {
        if std::fs::metadata(&cursor).is_ok_and(|meta| meta.is_dir()) {
            return Some(canonical_or_self(&cursor));
        }
        if !cursor.pop() {
            return None;
        }
    }
}

/// 向上查找路径所属的最近独立 git checkout 根（主仓库 `.git/` 目录或 linked worktree / submodule `.git` 文件）。
///
/// 对尚不存在的新建文件路径，从其最近已存在的祖先目录开始向上查找（纯文件系统，零子进程）。
pub fn find_git_checkout_root(path: &Path) -> Option<PathBuf> {
    let mut cursor = nearest_existing_dir(path)?;
    loop {
        if std::fs::symlink_metadata(cursor.join(".git")).is_ok() {
            return Some(canonical_or_self(&cursor));
        }
        if !cursor.pop() {
            return None;
        }
    }
}

/// 收集系统临时目录根（规范化后去重；跨平台复用，避免核心层出现 OS 分支）。
fn system_temp_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut push = |candidate: PathBuf| {
        if candidate.is_absolute()
            && !roots
                .iter()
                .any(|existing| paths_equal(existing, &candidate))
        {
            roots.push(candidate);
        }
    };
    push(canonical_or_self(&std::env::temp_dir()));
    for key in ["TMPDIR", "TEMP", "TMP"] {
        if let Some(val) = std::env::var_os(key).filter(|value| !value.is_empty()) {
            let candidate = PathBuf::from(val);
            if candidate.is_absolute() {
                push(canonical_or_self(&candidate));
            }
        }
    }
    // Unix 上当设置了 `$TMPDIR` 时，`std::env::temp_dir()` 不会再覆盖 `/tmp`；
    // Windows 上 `Path::new("/tmp").is_absolute()` 为 false，自然跳过。
    let unix_tmp = Path::new("/tmp");
    if unix_tmp.is_absolute() {
        push(canonical_or_self(unix_tmp));
    }
    roots
}

/// 路径是否位于系统临时目录（`/tmp`、`$TMPDIR`、Windows `%TEMP%`/`%TMP%`）之内。
pub fn is_system_temp_path(path: &Path) -> bool {
    if path
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return std::fs::canonicalize(path)
            .ok()
            .map(|resolved| normalize_path(&resolved))
            .is_some_and(|resolved| {
                system_temp_roots()
                    .iter()
                    .any(|tmp| path_starts_with(&resolved, tmp))
            });
    }
    let normalized = resolve_write_target(path).unwrap_or_else(|| canonical_or_self(path));
    system_temp_roots()
        .iter()
        .any(|tmp| path_starts_with(&normalized, tmp))
}

/// 单路径相对当前 `cwd` 的工作区写归属判定结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceWriteCheck {
    /// 属于当前生效工作区/checkout，可直接写入。
    InsideActiveWorkspace,
    /// 位于系统临时目录（`/tmp` 等），免切换工作目录。
    ExemptTempDir,
    /// 不属于当前工作区（位于 `cwd` 之外，或属于 `cwd` 内嵌套的另一个独立 git checkout/worktree）。
    NeedsSwitch {
        /// 建议切换到的目标工作区根（优先目标所属 git checkout 根；非 git 取最近已存在目录祖先）。
        suggested_root: PathBuf,
        /// 是否属于嵌套在当前 `cwd` 内的独立 git checkout/worktree。
        nested_git_checkout: bool,
    },
}

/// 判断写入目标 `target`（已解析为绝对路径）相对当前 `cwd` 是否需要先切换工作目录。
pub fn check_write_workspace_boundary(cwd: &Path, target: &Path) -> WorkspaceWriteCheck {
    let target_anchor =
        canonical_parent_or_ancestor(target).unwrap_or_else(|| canonical_or_self(target));
    let cwd_norm = canonical_or_self(cwd);
    let cwd_git = find_git_checkout_root(&cwd_norm);
    let target_git = find_git_checkout_root(&target_anchor);

    // 情况 1：目标在当前 cwd 之下，但属于另一个独立的 git 仓库 / worktree（如 `.worktrees/<feat>`）。
    // 即使当前 cwd 位于系统临时目录下（例如临时测试仓库），嵌套独立 checkout 仍须先切换工作目录。
    if path_starts_with(&target_anchor, &cwd_norm) {
        if let Some(ref t_git) = target_git {
            let same_checkout = cwd_git
                .as_ref()
                .is_some_and(|c_git| paths_equal(c_git, t_git));
            if !same_checkout {
                return WorkspaceWriteCheck::NeedsSwitch {
                    suggested_root: t_git.clone(),
                    nested_git_checkout: true,
                };
            }
        }
        return WorkspaceWriteCheck::InsideActiveWorkspace;
    }

    if is_system_temp_path(&target_anchor) {
        return WorkspaceWriteCheck::ExemptTempDir;
    }

    // 情况 2：目标在当前 cwd 之外（即使在全局 writable_roots 中，写文件前也必须先切换 cwd）。
    let suggested_root = target_git
        .or_else(|| nearest_existing_dir(&target_anchor))
        .unwrap_or(target_anchor);
    WorkspaceWriteCheck::NeedsSwitch {
        suggested_root,
        nested_git_checkout: false,
    }
}

/// 将 `write` / `edit` 中的原始路径按当前 `cwd` 解析为无 `.`、`..` 的绝对逻辑路径。
///
/// 含 `..` 或空路径时返回 None，交由后续沙箱/参数校验处理而不触发自动切换。
fn resolve_lexical_target(cwd: &Path, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw_path = Path::new(trimmed);
    if raw_path
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return None;
    }
    let joined = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        if cwd.as_os_str().is_empty() || !cwd.is_absolute() {
            return None;
        }
        cwd.join(raw_path)
    };
    Some(clean_curdir_components(&joined))
}

fn clean_curdir_components(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for component in path.components() {
        if !matches!(component, std::path::Component::CurDir) {
            clean.push(component.as_os_str());
        }
    }
    clean
}

/// 抽取 `write` / `edit` / `apply_patch` 调用涉及的全部目标路径（相对路径按 `cwd` 解析）。
///
/// 若工具非写/编辑工具、参数畸形、或包含 `..` 路径回退，返回 `None`，
/// 让后续工具自身或 `sandbox_gate` 按既定错误口径处理。
pub(crate) fn extract_write_or_edit_targets(
    tool_name: &str,
    arguments_json: &str,
    cwd: &Path,
) -> Option<Vec<PathBuf>> {
    match tool_name {
        "write" => {
            let args = Args::parse(arguments_json, &["path", "content", "read_version"]).ok()?;
            let raw_path = args.required_str("path").ok()?;
            let _content = args.required_text("content").ok()?;
            let _expected = args.optional_str("read_version").ok()?;
            Some(vec![resolve_lexical_target(cwd, raw_path)?])
        }
        "apply_patch" => extract_patch_targets(arguments_json, cwd),
        "edit" => {
            if json_object_has_key(arguments_json, "patch") {
                extract_patch_targets(arguments_json, cwd)
            } else {
                let args = Args::parse(
                    arguments_json,
                    &[
                        "path",
                        "old_string",
                        "new_string",
                        "replace_all",
                        "read_version",
                    ],
                )
                .ok()?;
                let raw_path = args.required_str("path").ok()?;
                let old_string = args.required_text("old_string").ok()?;
                if old_string.is_empty() {
                    return None;
                }
                let _new_string = args.required_text("new_string").ok()?;
                let _replace_all = args.optional_bool("replace_all").ok()?;
                let _expected = args.optional_str("read_version").ok()?;
                Some(vec![resolve_lexical_target(cwd, raw_path)?])
            }
        }
        _ => None,
    }
}

fn json_object_has_key(arguments_json: &str, key: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(arguments_json.trim())
        .ok()
        .is_some_and(|val| val.as_object().is_some_and(|obj| obj.contains_key(key)))
}

fn extract_patch_targets(arguments_json: &str, cwd: &Path) -> Option<Vec<PathBuf>> {
    let args = Args::parse(arguments_json, &["patch", "read_versions"]).ok()?;
    let patch_text = args.required_text("patch").ok()?;
    let _versions = args.optional_string_map("read_versions").ok()?;
    let hunks = patch::parse(patch_text).ok()?;
    let mut targets = Vec::with_capacity(hunks.len());
    for hunk in &hunks {
        targets.push(resolve_lexical_target(cwd, &hunk.path().to_string_lossy())?);
        if let Some(move_to) = hunk.move_to() {
            targets.push(resolve_lexical_target(cwd, &move_to.to_string_lossy())?);
        }
    }
    Some(targets)
}

/// 在工作目录从 `old_cwd` 自动切换到 `new_cwd` 后，重定位 `write` / `edit` / `apply_patch`
/// 参数中的相对路径，避免切换后路径按 `new_cwd` 二次拼接，并同步改写 `read_versions` 的键以保证 CAS 命中。
pub(crate) fn relocate_write_or_edit_arguments(
    tool_name: &str,
    arguments_json: &str,
    old_cwd: &Path,
    new_cwd: &Path,
) -> Option<String> {
    let serde_json::Value::Object(obj) =
        serde_json::from_str::<serde_json::Value>(arguments_json).ok()?
    else {
        return None;
    };
    match tool_name {
        "write" => relocate_single_path_arg(obj, old_cwd, new_cwd),
        "apply_patch" => relocate_patch_arg(obj, old_cwd, new_cwd),
        "edit" => {
            if obj.contains_key("patch") {
                relocate_patch_arg(obj, old_cwd, new_cwd)
            } else {
                relocate_single_path_arg(obj, old_cwd, new_cwd)
            }
        }
        _ => None,
    }
}

fn relocate_single_path_arg(
    mut obj: serde_json::Map<String, serde_json::Value>,
    old_cwd: &Path,
    new_cwd: &Path,
) -> Option<String> {
    let raw_path = obj.get("path")?.as_str()?;
    let relocated = relocate_raw_path(raw_path, old_cwd, new_cwd)?;
    obj.insert("path".to_string(), serde_json::Value::String(relocated));
    serde_json::to_string(&serde_json::Value::Object(obj)).ok()
}

fn relocate_patch_arg(
    mut obj: serde_json::Map<String, serde_json::Value>,
    old_cwd: &Path,
    new_cwd: &Path,
) -> Option<String> {
    let patch_text = obj.get("patch")?.as_str()?.to_string();
    let _ = patch::parse(&patch_text).ok()?;
    let relocated_patch = relocate_patch_paths(&patch_text, old_cwd, new_cwd)?;
    obj.insert(
        "patch".to_string(),
        serde_json::Value::String(relocated_patch),
    );
    if let Some(versions_val) = obj.get("read_versions").cloned() {
        match versions_val {
            serde_json::Value::Null => {}
            serde_json::Value::Object(map) => {
                let mut relocated_map = serde_json::Map::with_capacity(map.len());
                for (raw_key, val) in map {
                    let token = val.as_str()?.to_string();
                    let next_key = relocate_raw_path(&raw_key, old_cwd, new_cwd)?;
                    relocated_map.insert(next_key, serde_json::Value::String(token));
                }
                obj.insert(
                    "read_versions".to_string(),
                    serde_json::Value::Object(relocated_map),
                );
            }
            _ => return None,
        }
    }
    serde_json::to_string(&serde_json::Value::Object(obj)).ok()
}

fn relocate_patch_paths(patch_text: &str, old_cwd: &Path, new_cwd: &Path) -> Option<String> {
    let mut out = String::with_capacity(patch_text.len());
    for segment in patch_text.split_inclusive('\n') {
        let (line_body, eol) = if let Some(stripped) = segment.strip_suffix("\r\n") {
            (stripped, "\r\n")
        } else if let Some(stripped) = segment.strip_suffix('\n') {
            (stripped, "\n")
        } else {
            (segment, "")
        };
        if let Some(relocated_line) = relocate_patch_line(line_body, old_cwd, new_cwd)? {
            out.push_str(&relocated_line);
        } else {
            out.push_str(line_body);
        }
        out.push_str(eol);
    }
    Some(out)
}

fn relocate_patch_line(line_body: &str, old_cwd: &Path, new_cwd: &Path) -> Option<Option<String>> {
    let trimmed_start = line_body.trim_start();
    let indent = &line_body[..line_body.len() - trimmed_start.len()];
    let trimmed = trimmed_start.trim_end();
    for prefix in [
        "*** Add File: ",
        "*** Delete File: ",
        "*** Update File: ",
        "*** Move to: ",
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let relocated = relocate_raw_path(rest, old_cwd, new_cwd)?;
            return Some(Some(format!("{indent}{prefix}{relocated}")));
        }
    }
    Some(None)
}

fn relocate_raw_path(raw: &str, old_cwd: &Path, new_cwd: &Path) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw_path = Path::new(trimmed);
    if raw_path.is_absolute() {
        return Some(trimmed.to_string());
    }
    let abs_logical = resolve_lexical_target(old_cwd, trimmed)?;
    let abs_norm = canonical_parent_or_ancestor(&abs_logical)
        .unwrap_or_else(|| canonical_or_self(&abs_logical));
    let new_norm = canonical_or_self(new_cwd);
    if let Ok(rel) = abs_norm.strip_prefix(&new_norm)
        && !rel.as_os_str().is_empty()
    {
        return Some(rel.to_string_lossy().into_owned());
    }
    if path_starts_with(&abs_norm, &new_norm) {
        let skip = new_norm.components().count();
        let rel: PathBuf = abs_norm.components().skip(skip).collect();
        if !rel.as_os_str().is_empty() {
            return Some(rel.to_string_lossy().into_owned());
        }
    }
    Some(abs_norm.to_string_lossy().into_owned())
}

/// 写工具前自动触发的内联 `change_directory` 卡片所使用的 `call_id` 前缀（绑定父调用 `call_id`）。
pub const AUTO_CD_CALL_ID_PREFIX: &str = "auto-cd:";

/// 为写工具前自动切换生成稳定的关联 `call_id`。
pub fn auto_switch_call_id(parent_call_id: &str) -> String {
    format!("{AUTO_CD_CALL_ID_PREFIX}{parent_call_id}")
}

/// 若为写前自动切换生成的 `call_id`，返回其关联的父调用 `call_id`。
pub fn auto_switch_parent_call_id(call_id: &str) -> Option<&str> {
    call_id.strip_prefix(AUTO_CD_CALL_ID_PREFIX)
}

#[cfg(test)]
mod tests;

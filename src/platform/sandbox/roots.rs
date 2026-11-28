//! 沙箱可写根与保护路径解析（跨平台纯逻辑）。
//!
//! 可写根顺序固定：工作区 cwd → `$TMPDIR` → `/tmp` → 配置的额外根；
//! 规范化后按首次出现去重。保护路径是每个可写根下的 `.git` / `.agents` / `.aws`。

use std::path::{Component, Path, PathBuf};

/// 解析 `workspace-write` 的可写根。
///
/// 不存在的额外根会被跳过并记录警告（配置允许先保存后创建）。
pub fn writable_roots(cwd: &Path, extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    push_unique(&mut roots, canonical_or_absolute(cwd));
    #[cfg(unix)]
    if let Some(tmp) = std::env::var_os("TMPDIR").filter(|value| !value.is_empty()) {
        push_unique(&mut roots, canonical_or_absolute(Path::new(&tmp)));
    }
    #[cfg(unix)]
    push_unique(&mut roots, canonical_or_absolute(Path::new("/tmp")));
    #[cfg(windows)]
    {
        push_unique(&mut roots, canonical_or_absolute(&std::env::temp_dir()));
        for key in ["TEMP", "TMP"] {
            if let Some(val) = std::env::var_os(key).filter(|value| !value.is_empty()) {
                let p = PathBuf::from(val);
                if p.is_absolute() {
                    push_unique(&mut roots, canonical_or_absolute(&p));
                }
            }
        }
    }
    for root in extra {
        let absolute = canonical_or_absolute(root);
        if !absolute.exists() {
            tracing::warn!(
                path = %absolute.display(),
                "sandbox writable root does not exist; skipping"
            );
            continue;
        }
        push_unique(&mut roots, absolute);
    }
    roots
}

/// 每个可写根的保护子路径（只读）：`.git` 恒保护，`.agents` / `.aws` 存在时保护。
///
/// `.git` 为 worktree 指针文件时，同时保护文件本身与 `gitdir:` 指向的真实目录。
pub fn protected_paths(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut protected = Vec::new();
    for root in roots {
        let git = root.join(".git");
        push_unique(&mut protected, git.clone());
        if git.is_file()
            && let Some(target) = gitdir_target(&git)
        {
            push_unique(&mut protected, canonical_or_absolute(&target));
        }
        for name in [".agents", ".aws"] {
            let candidate = root.join(name);
            if candidate.exists() {
                push_unique(&mut protected, canonical_or_absolute(&candidate));
            }
        }
    }
    protected
}

/// 解析写目标：存在的路径直接 canonicalize；不存在时取最近存在祖先拼接剩余组件。
///
/// 剩余组件含 `..` 时返回 None（禁止逃逸），调用方按拒绝处理。
pub fn resolve_write_target(path: &Path) -> Option<PathBuf> {
    // 必须先去 `\\?\` 逐字前缀，否则 Windows std::path 会把 `..` 当普通分量放过。
    let normalized = normalize_path(path);
    if normalized
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return None;
    }
    if normalized.exists() {
        return std::fs::canonicalize(&normalized)
            .ok()
            .map(|p| normalize_path(&p));
    }
    let mut remaining = Vec::new();
    let mut cursor: &Path = &normalized;
    loop {
        let parent = cursor.parent()?;
        let name = cursor.file_name()?;
        remaining.push(name.to_os_string());
        if parent.exists() {
            let mut resolved = normalize_path(&std::fs::canonicalize(parent).ok()?);
            for component in remaining.iter().rev() {
                let as_path = Path::new(component);
                if as_path
                    .components()
                    .any(|part| matches!(part, Component::ParentDir | Component::RootDir))
                {
                    return None;
                }
                resolved.push(component);
            }
            return Some(resolved);
        }
        cursor = parent;
    }
}

/// 解析逻辑父目录并保留末段文件名（不跟随末段符号链接）。
///
/// 非绝对路径或含 `..` 时返回 None。
pub fn canonical_parent_or_ancestor(path: &Path) -> Option<PathBuf> {
    let normalized = normalize_path(path);
    if !normalized.is_absolute()
        || normalized
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return None;
    }
    let Some(parent) = normalized.parent() else {
        return Some(normalized);
    };
    let Some(name) = normalized.file_name() else {
        return Some(normalized);
    };
    let resolved_parent = resolve_write_target(parent)?;
    Some(resolved_parent.join(name))
}

/// 规范化路径表示：去除 Windows `canonicalize` 产出的 `\\?\` / `\\?\UNC\` 逐字前缀。
pub fn normalize_path(path: &Path) -> PathBuf {
    super::windows::spec::strip_verbatim_prefix(path)
}

/// 按平台语义判断两条路径是否指向同一位置（Windows 忽略大小写与 `\\?\` 前缀）。
pub fn paths_equal(left: &Path, right: &Path) -> bool {
    let l = normalize_path(left);
    let r = normalize_path(right);
    crate::platform::path_key(&l) == crate::platform::path_key(&r)
}

/// 按组件边界判断 `path` 是否位于 `prefix` 之下（Windows 忽略大小写与 `\\?\` 前缀）。
pub fn path_starts_with(path: &Path, prefix: &Path) -> bool {
    let p = normalize_path(path);
    let pre = normalize_path(prefix);
    #[cfg(windows)]
    {
        let p_norm = PathBuf::from(crate::platform::path_key(&p));
        let pre_norm = PathBuf::from(crate::platform::path_key(&pre));
        p_norm.starts_with(&pre_norm)
    }
    #[cfg(not(windows))]
    {
        p.starts_with(&pre)
    }
}

/// 按平台语义判断路径是否包含危险保留组件（如 Windows ADS `:` 或尾部 `.`/空格）。
pub fn has_reserved_component(path: &Path) -> bool {
    #[cfg(windows)]
    {
        normalize_path(path).components().any(|part| {
            let Component::Normal(os) = part else {
                return false;
            };
            let text = os.to_string_lossy();
            text.contains(':') || text.ends_with('.') || text.ends_with(' ')
        })
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// 读取 `.git` 指针文件的 `gitdir:` 目标（相对路径以工作区根为基准）。
pub fn gitdir_target(git_file: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(git_file).ok()?;
    let target = text.lines().find_map(|line| line.strip_prefix("gitdir:"))?;
    let target = PathBuf::from(target.trim());
    if target.is_absolute() {
        return Some(target);
    }
    git_file.parent().map(|parent| parent.join(target))
}

fn canonical_or_absolute(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(path) => normalize_path(&path),
        Err(_) => {
            if path.is_absolute() {
                normalize_path(path)
            } else {
                std::env::current_dir()
                    .map(|cwd| normalize_path(&cwd.join(path)))
                    .unwrap_or_else(|_| normalize_path(path))
            }
        }
    }
}

fn push_unique(list: &mut Vec<PathBuf>, value: PathBuf) {
    if !list.iter().any(|existing| paths_equal(existing, &value)) {
        list.push(value);
    }
}

#[cfg(test)]
mod tests;

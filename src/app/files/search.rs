//! 跨目录路径直达与有界递归搜索模型（防 OOM：深度 ≤ 4、条目 ≤ 2,000、超时 3s）。

use std::time::Duration;

use super::entry::FileEntryKind;
use super::path::{FilesPath, PathStyle};

/// 有界子目录递归搜索最大深度（根目录 `/` 或 Windows 盘符根自动降为 1）。
pub const FILES_SEARCH_MAX_DEPTH: u8 = 4;
/// 有界子目录递归搜索最大收集条目数。
pub const FILES_SEARCH_MAX_ENTRIES: usize = 2_000;
/// 路径直达防抖时长（ms）。
pub const FILES_PATH_DEBOUNCE: Duration = Duration::from_millis(140);
/// 纯词子目录递归搜索防抖时长（ms）。
pub const FILES_RECURSIVE_DEBOUNCE: Duration = Duration::from_millis(220);

/// 解析顶部搜索框输入得到的检索意图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesSearchQuery {
    /// 空查询：正常显示当前目录。
    Empty,
    /// 路径前缀直达模式（含 `/`、`\`、`~` 或 Windows 盘符如 `C:`）：
    /// 拉取 `raw_dir` 对应目录的直接子项并按 `leaf_query` 模糊过滤。
    PathBrowse {
        /// 原始目标目录文本（可能是 `~`、`~/foo`、`/etc`、`C:\Users` 或已拼接的绝对路径）。
        raw_dir: String,
        /// 若无需远端展开 `~`，已解析好的 `FilesPath`。
        resolved_dir: Option<FilesPath>,
        /// 目标目录内的文件名模糊词（可为空，表示列出目标目录全部子项）。
        leaf_query: String,
        /// 完整输入若恰好指向某个路径，用于回车直达。
        exact_target_raw: String,
        exact_target_path: Option<FilesPath>,
    },
    /// 纯关键词模式（不含路径分隔符）：先 0ms 过滤当前目录，防抖后在当前目录下做有界递归搜索。
    Recursive { query: String },
}

/// 跨目录搜索单条命中（含相对展示路径与真实完整路径）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// 相对当前基准目录（或搜索目标目录）的展示路径，如 `src/ui/list.rs`。
    pub rel_path: String,
    /// 完整绝对路径（用于直接跳转、预览或复制）。
    pub full_path: FilesPath,
    /// 末段名称。
    pub name: String,
    pub kind: FileEntryKind,
    pub size: Option<u64>,
    pub is_hidden: bool,
}

/// 待事件层执行的跨目录搜索请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesSearchRequestMode {
    /// 单层读取目标路径（支持 `~` 由目标 OS 展开）。
    PathBrowse {
        raw_dir: String,
        resolved_dir: Option<FilesPath>,
    },
    /// 当前目录向下有界递归搜索（深度 ≤ `max_depth`，上限 `FILES_SEARCH_MAX_ENTRIES`）。
    Recursive {
        root: FilesPath,
        max_depth: u8,
    },
}

/// 待事件层泵取的搜索请求载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesSearchRequest {
    pub ticket: u64,
    pub scope: super::FilesScope,
    pub mode: FilesSearchRequestMode,
    pub include_hidden: bool,
}

/// 为有界递归搜索选择安全深度：顶层根（`/`、`C:/`、`WindowsDrives`）降为 `1`，其余为 `FILES_SEARCH_MAX_DEPTH (4)`。
pub fn choose_recursive_depth(root: &FilesPath) -> u8 {
    match root {
        FilesPath::Posix(p) if p == "/" => 1,
        FilesPath::WindowsDrives => 1,
        FilesPath::Windows(p) if p.len() == 3 && p.ends_with(":/") => 1,
        _ => FILES_SEARCH_MAX_DEPTH,
    }
}

/// 将顶部搜索框文本解析为 `FilesSearchQuery`。
pub fn parse_search_query(
    raw: &str,
    current_dir: Option<&FilesPath>,
    style: PathStyle,
) -> FilesSearchQuery {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return FilesSearchQuery::Empty;
    }

    let is_windows_drive_prefix = style == PathStyle::Windows
        && trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':';
    let is_tilde = trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\");
    let has_sep = trimmed.contains('/') || (style == PathStyle::Windows && trimmed.contains('\\'));

    if !is_tilde && !is_windows_drive_prefix && !has_sep {
        return FilesSearchQuery::Recursive {
            query: trimmed.to_string(),
        };
    }

    // 统一分隔符为 `/` 便于拆分 `(dir_prefix, leaf_query)`
    let normalized = if style == PathStyle::Windows {
        trimmed.replace('\\', "/")
    } else {
        trimmed.to_string()
    };

    // 特殊：`~` 或 `C:` 不带斜杠时直接作为目标目录
    if normalized == "~" {
        return FilesSearchQuery::PathBrowse {
            raw_dir: "~".to_string(),
            resolved_dir: None,
            leaf_query: String::new(),
            exact_target_raw: "~".to_string(),
            exact_target_path: None,
        };
    }
    if style == PathStyle::Windows
        && normalized.len() == 2
        && normalized.as_bytes()[0].is_ascii_alphabetic()
        && normalized.as_bytes()[1] == b':'
    {
        let dir_str = format!("{}/", normalized.to_ascii_uppercase());
        let resolved = FilesPath::parse(&dir_str, PathStyle::Windows);
        return FilesSearchQuery::PathBrowse {
            raw_dir: dir_str.clone(),
            resolved_dir: resolved.clone(),
            leaf_query: String::new(),
            exact_target_raw: dir_str,
            exact_target_path: resolved,
        };
    }

    let (dir_part, leaf_part) = match normalized.rfind('/') {
        Some(0) => ("/", &normalized[1..]),
        Some(idx) => {
            let prefix = &normalized[..idx];
            if style == PathStyle::Windows && prefix.len() == 2 && prefix.ends_with(':') {
                (&normalized[..=idx], &normalized[idx + 1..])
            } else {
                (prefix, &normalized[idx + 1..])
            }
        }
        None => ("", normalized.as_str()),
    };

    // 解析绝对路径 / `~` 路径 / 相对当前目录路径
    let is_abs_posix = style == PathStyle::Posix && normalized.starts_with('/');
    let is_abs_win = style == PathStyle::Windows && is_windows_drive_prefix;

    if is_tilde {
        let raw_dir = if dir_part.is_empty() { "~" } else { dir_part }.to_string();
        return FilesSearchQuery::PathBrowse {
            raw_dir,
            resolved_dir: None,
            leaf_query: leaf_part.to_string(),
            exact_target_raw: normalized,
            exact_target_path: None,
        };
    }

    if is_abs_posix || is_abs_win {
        let resolved = FilesPath::parse(dir_part, style);
        let exact = FilesPath::parse(&normalized, style);
        return FilesSearchQuery::PathBrowse {
            raw_dir: dir_part.to_string(),
            resolved_dir: resolved,
            leaf_query: leaf_part.to_string(),
            exact_target_raw: normalized,
            exact_target_path: exact,
        };
    }

    // 相对路径（如 `src/ui/fi` 或 `../docs/`）：基于 `current_dir` 解析
    let resolve_rel = |rel: &str| -> Option<FilesPath> {
        let mut base = current_dir?.clone();
        for seg in rel.split('/').filter(|s| !s.is_empty()) {
            if seg == "." {
                continue;
            }
            if seg == ".." {
                base = base.parent()?;
            } else {
                base = base.join(seg);
            }
        }
        Some(base)
    };

    let resolved_dir = resolve_rel(dir_part);
    let exact_target_path = resolve_rel(&normalized);
    let raw_dir = resolved_dir
        .as_ref()
        .and_then(FilesPath::as_native_str)
        .unwrap_or_else(|| dir_part.to_string());
    let leaf_query = leaf_part.to_string();
    let exact_target_raw = exact_target_path
        .as_ref()
        .and_then(FilesPath::as_native_str)
        .unwrap_or(normalized);

    FilesSearchQuery::PathBrowse {
        raw_dir,
        resolved_dir,
        leaf_query,
        exact_target_raw,
        exact_target_path,
    }
}

//! Skills：发现、解析、目录渲染与设置页编辑。
//!
//! 纯文件 IO 模块，不依赖 `chat`/`app`/`ui`/`event`/`settings`。
//! 一个 skill 是包含 `SKILL.md` 的目录；正文只在用户点名时注入当轮上下文。

pub mod discover;
pub mod parse;
pub mod render;
pub mod store;
pub mod system;

use std::path::{Path, PathBuf};

pub use discover::{ProjectSkillRoots, catalog_signature, discover};
pub use parse::{ParsedSkill, load_skill_body, parse_skill};
pub use render::{
    render_catalog, render_catalog_with_omitted, render_injection, render_replay_line,
};
pub use store::{delete_skill, read_skill, read_skill_at, serialize_skill, write_skill};
pub use system::{builtin_skill_body, install_system_skills, system_skills_root};

/// skill 文件的标准文件名。
pub const SKILL_FILE_NAME: &str = "SKILL.md";

/// 是否为 skill 文件：允许 `SKILL.md` 大小写变体。
///
/// macOS/Windows 大小写不敏感，用户常写成 `skill.md`；`read_dir` 返回的实际
/// 文件名仍是写入时的 casing，因此比较必须忽略大小写，否则目录里明明有文件、
/// lx 却当成不存在。
pub fn is_skill_file_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| name.eq_ignore_ascii_case(SKILL_FILE_NAME))
}

/// 在一个 skill 目录里找实际存在的 `SKILL.md`（优先标准大写名）。
pub fn find_skill_file(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut fallback = None;
    for entry in entries.flatten() {
        if !is_skill_file_name(&entry.file_name()) {
            continue;
        }
        // 跟随符号链接，与发现阶段的 `entry.metadata()` 保持同一口径。
        if !entry.metadata().map(|meta| meta.is_file()).unwrap_or(false) {
            continue;
        }
        let path = entry.path();
        if entry.file_name() == std::ffi::OsStr::new(SKILL_FILE_NAME) {
            return Some(path);
        }
        fallback.get_or_insert(path);
    }
    fallback
}

/// `SKILL.md` 读取上限（256 KiB）。
pub const MAX_SKILL_FILE_BYTES: usize = 256 * 1024;
/// 系统提示里 skill 目录的字符预算。
pub const MAX_CATALOG_CHARS: usize = 8000;
/// 单条 description 在目录里的截断长度。
pub const MAX_CATALOG_DESCRIPTION_CHARS: usize = 200;
/// 单个 skill 注入当轮上下文的字节上限。
pub const MAX_SKILL_INJECTION_BYTES: usize = 8000;
/// 发现时每个根最多遍历的目录数。
pub const MAX_DIRS_PER_ROOT: usize = 2000;
/// 发现时的最大目录深度。
pub const MAX_DEPTH: usize = 6;

/// skill 作用域。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkillScope {
    Project,
    User,
}

impl SkillScope {
    /// 稳定字符串值（设置页路由）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::User => "user",
        }
    }
}

/// skill 来源：lx 自有目录（可编辑）、`.agents` 目录（只读）或内嵌系统 skill（只读）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkillSource {
    Lx,
    Agents,
    System,
}

impl SkillSource {
    /// 稳定字符串值（设置页展示）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lx => "lx",
            Self::Agents => "agents",
            Self::System => "system",
        }
    }

    /// lx 自有目录可编辑；`.agents` 与内嵌系统 skill 只读。
    pub const fn editable(self) -> bool {
        matches!(self, Self::Lx)
    }
}

/// 一个已发现的 skill。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillEntry {
    pub name: String,
    pub description: String,
    /// canonical 绝对路径（`SKILL.md`）。
    pub path: PathBuf,
    pub scope: SkillScope,
    pub source: SkillSource,
    pub enabled: bool,
    /// 同名条目被哪个更优先的 `SKILL.md` 覆盖。
    pub shadowed_by: Option<PathBuf>,
}

static CACHE: std::sync::RwLock<Vec<SkillEntry>> = std::sync::RwLock::new(Vec::new());

/// 最近一次扫描的 skill 条目（纯数据；app 层只读它做 `@` 面板候选）。
pub fn cached_entries() -> Vec<SkillEntry> {
    CACHE
        .read()
        .map(|entries| entries.clone())
        .unwrap_or_default()
}

/// 事件层每次扫描后更新缓存。
pub fn set_cached_entries(entries: Vec<SkillEntry>) {
    if let Ok(mut cache) = CACHE.write() {
        *cache = entries;
    }
}

/// 已注册 `SKILL.md` 读取结果的轻量展示元数据（写入 `read` 的可选 `result_json.skill` 字段）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkillReadMeta {
    pub name: String,
    /// `"project"` | `"user"`
    pub scope: String,
    /// `"lx"` | `"agents"` | `"system"`
    pub source: String,
}

impl SkillReadMeta {
    /// 从已发现的 [`SkillEntry`] 构造轻量元数据。
    pub fn from_entry(entry: &SkillEntry) -> Self {
        Self {
            name: entry.name.clone(),
            scope: entry.scope.as_str().to_string(),
            source: entry.source.as_str().to_string(),
        }
    }
}

/// 执行期匹配（允许 `fs::canonicalize`，解决 symlink 与别名路径，规避路径别名失配）。
///
/// 仅匹配文件名忽略大小写为 `SKILL.md` 且处于 [`cached_entries`] 中的已注册条目
/// （不限制 `enabled`，确保用户手动 `@` 或历史启用的已注册 skill 也能准确识别）。
pub fn match_registered_skill_path(target: &Path) -> Option<SkillReadMeta> {
    let entries = cached_entries();
    match_registered_skill_path_in_entries(target, &entries)
}

/// 在给定注册表切片中执行路径匹配（含 `canonicalize`），便于并发单测隔离全局缓存。
pub fn match_registered_skill_path_in_entries(
    target: &Path,
    entries: &[SkillEntry],
) -> Option<SkillReadMeta> {
    let file_name = target.file_name()?;
    if !is_skill_file_name(file_name) {
        return None;
    }
    let canonical = std::fs::canonicalize(target).ok();
    entries
        .iter()
        .find(|entry| {
            entry.path == target
                || canonical.as_deref().is_some_and(|cand| entry.path == cand)
                || same_skill_parent_and_name(&entry.path, target)
                || canonical
                    .as_deref()
                    .is_some_and(|cand| same_skill_parent_and_name(&entry.path, cand))
        })
        .map(SkillReadMeta::from_entry)
}

/// 纯内存匹配（零文件 IO；用于流式参数早期预览与旧历史重载回退）。
///
/// 兼容 `~/` 展开路径、大小写变体 `skill.md` 与已知 skill 根下的唯一父目录别名匹配。
pub fn match_registered_skill_path_cached(raw_path: &str) -> Option<SkillReadMeta> {
    let entries = cached_entries();
    match_registered_skill_path_cached_in_entries(raw_path, &entries)
}

/// 在给定注册表切片中执行纯内存匹配（零文件 IO），便于并发单测隔离全局缓存。
pub fn match_registered_skill_path_cached_in_entries(
    raw_path: &str,
    entries: &[SkillEntry],
) -> Option<SkillReadMeta> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = expand_tilde_memory(trimmed);
    let file_name = candidate.file_name()?;
    if !is_skill_file_name(file_name) {
        return None;
    }
    if let Some(entry) = entries.iter().find(|entry| {
        entry.path == candidate || same_skill_parent_and_name(&entry.path, &candidate)
    }) {
        return Some(SkillReadMeta::from_entry(entry));
    }
    // 兼容目录级 symlink 别名：要求位于已知 skill 根下且父目录名唯一命中。
    let parent_name = candidate.parent().and_then(Path::file_name)?;
    if !is_under_known_skill_root(&candidate) {
        return None;
    }
    let mut matched = entries
        .iter()
        .filter(|entry| entry.path.parent().and_then(Path::file_name) == Some(parent_name));
    let first = matched.next()?;
    if matched.next().is_some() {
        return None;
    }
    Some(SkillReadMeta::from_entry(first))
}

fn same_skill_parent_and_name(registered: &Path, candidate: &Path) -> bool {
    registered.parent().is_some()
        && registered.parent() == candidate.parent()
        && candidate.file_name().is_some_and(is_skill_file_name)
}

fn expand_tilde_memory(raw: &str) -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if let Some(home) = home {
        if raw == "~" {
            return PathBuf::from(home);
        }
        if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(raw)
}

fn is_under_known_skill_root(path: &Path) -> bool {
    path.ancestors().skip(1).any(|ancestor| {
        let Some(name) = ancestor.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        if name.eq_ignore_ascii_case(".system") {
            return ancestor
                .parent()
                .and_then(Path::file_name)
                .and_then(|parent| parent.to_str())
                .is_some_and(|parent| parent.eq_ignore_ascii_case("skills"));
        }
        if !name.eq_ignore_ascii_case("skills") {
            return false;
        }
        ancestor
            .parent()
            .and_then(Path::file_name)
            .and_then(|parent| parent.to_str())
            .is_some_and(|parent| {
                parent.eq_ignore_ascii_case(".lx")
                    || parent.eq_ignore_ascii_case(".lx-t")
                    || parent.eq_ignore_ascii_case(".lx-t-dev")
                    || parent.eq_ignore_ascii_case(".agents")
            })
    })
}

/// 发现结果：可用条目 + 解析错误。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillCatalog {
    pub entries: Vec<SkillEntry>,
    pub errors: Vec<(PathBuf, String)>,
}

impl SkillCatalog {
    /// 可编辑的来源标记（设置页用）。
    pub fn editable(&self, entry: &SkillEntry) -> bool {
        entry.source.editable()
    }
}

#[cfg(test)]
mod tests;

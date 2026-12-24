//! Todo 类型前缀配置（`config/todo.json`）。
//!
//! 内置 6 个只读类型（`add` / `bug` / `fix` / `refactor` / `docs` / `chore`）由代码固定；
//! 用户自定义类型只保存名称与预设安全色，缺失文件返回空配置，损坏文件报错。
//! 保存走临时文件 → 0600 → 原子 `rename`，与 `sandbox.json` / `subagents.json` 同一约定。

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::{ConfigError, user_data_root};

/// 自定义类型名最大长度（ASCII 字符）。
pub const MAX_TODO_TYPE_NAME_LEN: usize = 24;
/// 自定义类型数量上限。
pub const MAX_CUSTOM_TODO_TYPES: usize = 50;

/// 预设安全色：在深色与浅色背景下都可读，TUI 与 Web 共用同一套稳定键。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TodoTypeColor {
    #[default]
    Emerald,
    Red,
    Orange,
    Purple,
    Blue,
    Teal,
    Yellow,
    Pink,
    Indigo,
    Lime,
}

impl TodoTypeColor {
    /// 全部预设色，顺序即颜色选择器顺序。
    pub const ALL: &'static [TodoTypeColor] = &[
        Self::Emerald,
        Self::Red,
        Self::Orange,
        Self::Purple,
        Self::Blue,
        Self::Teal,
        Self::Yellow,
        Self::Pink,
        Self::Indigo,
        Self::Lime,
    ];

    /// 稳定的小写字符串键（JSON 与前端共用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Emerald => "emerald",
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Purple => "purple",
            Self::Blue => "blue",
            Self::Teal => "teal",
            Self::Yellow => "yellow",
            Self::Pink => "pink",
            Self::Indigo => "indigo",
            Self::Lime => "lime",
        }
    }

    /// 颜色选择器展示名（英文）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Emerald => "Emerald",
            Self::Red => "Red",
            Self::Orange => "Orange",
            Self::Purple => "Purple",
            Self::Blue => "Blue",
            Self::Teal => "Teal",
            Self::Yellow => "Yellow",
            Self::Pink => "Pink",
            Self::Indigo => "Indigo",
            Self::Lime => "Lime",
        }
    }

    /// TUI ANSI 256 色索引；与压暗的次要文本保持足够对比。
    pub fn ansi_256(self) -> u8 {
        match self {
            Self::Emerald => 78,
            Self::Red => 203,
            Self::Orange => 208,
            Self::Purple => 141,
            Self::Blue => 75,
            Self::Teal => 44,
            Self::Yellow => 221,
            Self::Pink => 212,
            Self::Indigo => 105,
            Self::Lime => 149,
        }
    }

    /// Web 十六进制色值。
    pub fn hex(self) -> &'static str {
        match self {
            Self::Emerald => "#4ade80",
            Self::Red => "#f87171",
            Self::Orange => "#fb923c",
            Self::Purple => "#c084fc",
            Self::Blue => "#60a5fa",
            Self::Teal => "#2dd4bf",
            Self::Yellow => "#facc15",
            Self::Pink => "#f472b6",
            Self::Indigo => "#818cf8",
            Self::Lime => "#a3e635",
        }
    }
}

impl std::str::FromStr for TodoTypeColor {
    type Err = ConfigError;

    /// 由稳定字符串键解析；未知键返回错误。
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|color| color.as_str() == value)
            .ok_or_else(|| ConfigError::Invalid(format!("unknown todo type color \"{value}\"")))
    }
}

/// 代码内置的只读类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinTodoType {
    pub name: &'static str,
    pub color: TodoTypeColor,
}

/// 6 个内置类型；颜色互不重复，顺序即展示顺序。
pub const BUILTIN_TODO_TYPES: &[BuiltinTodoType] = &[
    BuiltinTodoType {
        name: "add",
        color: TodoTypeColor::Emerald,
    },
    BuiltinTodoType {
        name: "bug",
        color: TodoTypeColor::Red,
    },
    BuiltinTodoType {
        name: "fix",
        color: TodoTypeColor::Orange,
    },
    BuiltinTodoType {
        name: "refactor",
        color: TodoTypeColor::Purple,
    },
    BuiltinTodoType {
        name: "docs",
        color: TodoTypeColor::Blue,
    },
    BuiltinTodoType {
        name: "chore",
        color: TodoTypeColor::Teal,
    },
];

/// 用户自定义类型（JSON 存储形状）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTodoType {
    pub name: String,
    pub color: TodoTypeColor,
}

/// 统一查询结果：内置与自定义类型共用同一形状。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoTypeEntry {
    pub name: String,
    pub color: TodoTypeColor,
    pub builtin: bool,
}

/// `config/todo.json` 的完整内容。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoTypesConfig {
    #[serde(default)]
    pub custom_types: Vec<CustomTodoType>,
}

impl TodoTypesConfig {
    /// 校验当前配置：名称合法、不撞内置类型、不重复、数量受限。
    ///
    /// 名称允许大小写混排与首尾空白——保存前由 [`Self::normalized`] 统一为小写去空白。
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.custom_types.len() > MAX_CUSTOM_TODO_TYPES {
            return Err(ConfigError::Invalid(format!(
                "at most {MAX_CUSTOM_TODO_TYPES} custom todo types are allowed"
            )));
        }
        let builtins = builtin_names();
        let mut seen = HashSet::with_capacity(self.custom_types.len());
        for custom in &self.custom_types {
            let name = normalize_type_name(&custom.name)?;
            if builtins.contains(name.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "todo type \"{name}\" is reserved by a built-in type"
                )));
            }
            if !seen.insert(name.clone()) {
                return Err(ConfigError::Invalid(format!(
                    "duplicate todo type \"{name}\""
                )));
            }
        }
        Ok(())
    }

    /// 返回归一化副本：名称去首尾空白并转为小写，随后校验。
    pub fn normalized(&self) -> Result<Self, ConfigError> {
        let custom_types = self
            .custom_types
            .iter()
            .map(|custom| {
                Ok(CustomTodoType {
                    name: normalize_type_name(&custom.name)?,
                    color: custom.color,
                })
            })
            .collect::<Result<Vec<_>, ConfigError>>()?;
        let normalized = Self { custom_types };
        normalized.validate()?;
        Ok(normalized)
    }

    /// 内置类型在前、自定义类型在后，保持各自声明顺序。
    pub fn all_types(&self) -> Vec<TodoTypeEntry> {
        BUILTIN_TODO_TYPES
            .iter()
            .map(|builtin| TodoTypeEntry {
                name: builtin.name.to_string(),
                color: builtin.color,
                builtin: true,
            })
            .chain(self.custom_types.iter().map(|custom| TodoTypeEntry {
                name: custom.name.clone(),
                color: custom.color,
                builtin: false,
            }))
            .collect()
    }

    /// 匹配行首的 `<type>:` 前缀，返回类型与覆盖 `<type>:` 的字节长度。
    ///
    /// 只匹配字节 0 且要求名称后紧跟 `':'`；名称按 ASCII 大小写不敏感比较，
    /// 因此 `BUG: crash` 命中 `bug`，`not add: x` 与 `foo: bar` 不命中。
    pub fn match_prefix(&self, text: &str) -> Option<(TodoTypeEntry, usize)> {
        let (candidate, _) = text.split_once(':')?;
        self.all_types()
            .into_iter()
            .find(|entry| candidate.eq_ignore_ascii_case(&entry.name))
            .map(|entry| {
                let len = entry.name.len() + 1;
                (entry, len)
            })
    }

    /// 按名称模糊过滤类型：精确 > 前缀 > 连续子串 > 子序列，空查询返回全部。
    pub fn filter_types(&self, query: &str) -> Vec<TodoTypeEntry> {
        let query = query.trim().to_ascii_lowercase();
        let all = self.all_types();
        if query.is_empty() {
            return all;
        }
        let mut scored: Vec<(u32, usize, TodoTypeEntry)> = all
            .into_iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                todo_type_fuzzy_score(&entry.name, &query).map(|score| (score, index, entry))
            })
            .collect();
        scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        scored.into_iter().map(|(_, _, entry)| entry).collect()
    }
}

/// Todo 类型名分层模糊打分：精确 > 前缀 > 连续子串 > 最紧凑子序列。
fn todo_type_fuzzy_score(target: &str, query: &str) -> Option<u32> {
    if target == query {
        return Some(5_000);
    }
    if target.starts_with(query) {
        let tail_penalty = u32::try_from(target.len().saturating_sub(query.len()))
            .unwrap_or(u32::MAX)
            .min(500);
        return Some(4_000 - tail_penalty);
    }
    if let Some(pos) = target.find(query) {
        let pos_penalty = u32::try_from(pos).unwrap_or(u32::MAX).min(500);
        return Some(3_000 - pos_penalty);
    }
    let (span, boundary_hits, starts_at_zero) = best_subsequence_match(target, query)?;
    let span_penalty = span.saturating_mul(20).min(1_500);
    let boundary_bonus = boundary_hits.saturating_mul(30).min(300);
    let start_bonus = if starts_at_zero { 100 } else { 0 };
    Some(
        2_000_u32
            .saturating_sub(span_penalty)
            .saturating_add(boundary_bonus)
            .saturating_add(start_bonus)
            .clamp(100, 2_490),
    )
}

/// 在短 ASCII 类型名中寻找跨度最紧凑的子序列匹配，返回 `(跨度, 词边界命中数, 是否首字符命中)`。
fn best_subsequence_match(haystack: &str, needle: &str) -> Option<(u32, u32, bool)> {
    let hay = haystack.as_bytes();
    let pat = needle.as_bytes();
    let first_byte = *pat.first()?;
    let mut best: Option<(u32, u32, bool)> = None;

    for (start, &byte) in hay.iter().enumerate() {
        if byte != first_byte {
            continue;
        }
        let mut pat_idx = 1;
        let mut end = start;
        let mut boundary_hits = u32::from(is_type_word_boundary(hay, start));
        for (pos, &cand) in hay.iter().enumerate().skip(start + 1) {
            if pat_idx == pat.len() {
                break;
            }
            if cand == pat[pat_idx] {
                if is_type_word_boundary(hay, pos) {
                    boundary_hits = boundary_hits.saturating_add(1);
                }
                end = pos;
                pat_idx += 1;
            }
        }
        if pat_idx != pat.len() {
            continue;
        }
        let span = u32::try_from(end - start + 1).ok()?;
        let candidate = (span, boundary_hits, start == 0);
        let better = match best {
            None => true,
            Some((best_span, best_boundary, best_start)) => {
                span < best_span
                    || (span == best_span && boundary_hits > best_boundary)
                    || (span == best_span
                        && boundary_hits == best_boundary
                        && start == 0
                        && !best_start)
            }
        };
        if better {
            best = Some(candidate);
        }
    }
    best
}

fn is_type_word_boundary(bytes: &[u8], index: usize) -> bool {
    index == 0 || matches!(bytes.get(index.wrapping_sub(1)), Some(b'-' | b'_'))
}

impl fmt::Display for TodoTypeColor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 归一化类型名：去首尾空白并转小写，再校验字符集与长度。
pub fn normalize_type_name(raw: &str) -> Result<String, ConfigError> {
    let name = raw.trim().to_ascii_lowercase();
    if name.is_empty() {
        return Err(ConfigError::Invalid(
            "todo type name must not be empty".into(),
        ));
    }
    if name.chars().count() > MAX_TODO_TYPE_NAME_LEN {
        return Err(ConfigError::Invalid(format!(
            "todo type name must be at most {MAX_TODO_TYPE_NAME_LEN} characters"
        )));
    }
    if !name.is_ascii() {
        return Err(ConfigError::Invalid(format!(
            "todo type name \"{name}\" may only contain ASCII letters, digits, '-' or '_'"
        )));
    }
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_lowercase());
    if !first_ok {
        return Err(ConfigError::Invalid(format!(
            "todo type name \"{name}\" must start with a lowercase letter"
        )));
    }
    if !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') {
        return Err(ConfigError::Invalid(format!(
            "todo type name \"{name}\" may only contain lowercase letters, digits, '-' or '_'"
        )));
    }
    Ok(name)
}

/// `<data>/config/todo.json` 路径。
pub fn todo_config_path() -> Result<PathBuf, ConfigError> {
    Ok(user_data_root()?.join("config").join("todo.json"))
}

/// 读取配置；文件不存在返回空配置，损坏或校验失败返回 `Err`。
pub fn load_todo_config(path: &Path) -> Result<TodoTypesConfig, ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(TodoTypesConfig::default());
        }
        Err(error) => return Err(ConfigError::Io(error)),
    };
    parse_todo_config(&text)
}

/// 读取配置；任何错误都回退空配置（用于不阻断启动的只读场景）。
pub fn load_todo_config_or_default(path: &Path) -> Result<TodoTypesConfig, ConfigError> {
    match load_todo_config(path) {
        Ok(config) => Ok(config),
        Err(error) => {
            tracing::warn!(
                error = %error,
                path = %path.display(),
                "failed to load todo types config, falling back to defaults"
            );
            Ok(TodoTypesConfig::default())
        }
    }
}

/// 解析并校验配置文本。
pub fn parse_todo_config(text: &str) -> Result<TodoTypesConfig, ConfigError> {
    let parsed: TodoTypesConfig = serde_json::from_str(text)
        .map_err(|error| ConfigError::Invalid(format!("invalid todo types config: {error}")))?;
    parsed.normalized()
}

/// 原子保存：先归一化并校验，再写临时文件 → 0600 → `rename`。
pub fn save_todo_config(path: &Path, config: &TodoTypesConfig) -> Result<(), ConfigError> {
    let normalized = config.normalized()?;
    let body = serde_json::to_string_pretty(&normalized)
        .map_err(|error| ConfigError::Invalid(format!("serialize failed: {error}")))?;
    let body = format!("{body}\n");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        crate::platform::restrict_dir_permissions(parent)?;
    }
    static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("json.tmp.{}.{}", std::process::id(), sequence));
    std::fs::write(&temp, body.as_bytes())?;
    crate::platform::restrict_file_permissions(&temp)?;
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(ConfigError::Io(error));
    }
    Ok(())
}

/// 内置类型名集合（校验保留字用）。
fn builtin_names() -> HashSet<&'static str> {
    BUILTIN_TODO_TYPES
        .iter()
        .map(|builtin| builtin.name)
        .collect()
}

#[cfg(test)]
mod tests;

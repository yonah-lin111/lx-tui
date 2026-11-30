//! Hook 触发器匹配与 Claude/Codex 工具名别名兼容。

use regex::Regex;

/// Hook 组 `matcher` 的已编译表示。
#[derive(Debug, Clone)]
pub enum HookMatcher {
    All,
    Exact(Vec<String>),
    Regex(Regex),
}

impl HookMatcher {
    /// 解析 `matcher` 表达式。
    ///
    /// - `None`、`""` 或 `"*"` → [`Self::All`]
    /// - 仅由 `[A-Za-z0-9_-|]` 组成 → 按 `|` 拆分的精确匹配表
    /// - 其余表达式 → 编译正则表达式
    pub fn parse(pattern: Option<&str>) -> Result<Self, regex::Error> {
        let Some(trimmed) = pattern.map(str::trim).filter(|text| !text.is_empty()) else {
            return Ok(Self::All);
        };
        if trimmed == "*" {
            return Ok(Self::All);
        }
        // 包含 `-` 以支持 `mcp__codebase-memory-mcp__search_graph` 等带连字符的规范工具名精确匹配，
        // 避免误落入未锚定正则而产生前缀误命中。
        if trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '|'))
        {
            let parts = trimmed
                .split('|')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>();
            return if parts.is_empty() {
                Ok(Self::All)
            } else {
                Ok(Self::Exact(parts))
            };
        }
        Ok(Self::Regex(Regex::new(trimmed)?))
    }

    /// 判断目标值是否命中该匹配器。
    pub fn matches(&self, value: &str) -> bool {
        match self {
            Self::All => true,
            Self::Exact(items) => items.iter().any(|item| item == value),
            Self::Regex(regex) => regex.is_match(value),
        }
    }

    /// 判断候选名集合中是否有任意一项命中该匹配器。
    pub fn matches_any(&self, candidates: &[&str]) -> bool {
        match self {
            Self::All => true,
            Self::Exact(items) => candidates
                .iter()
                .any(|candidate| items.iter().any(|item| item == candidate)),
            Self::Regex(regex) => candidates.iter().any(|candidate| regex.is_match(candidate)),
        }
    }
}

/// 将 `lx-tui` 规范工具名展开为包含 Claude/Codex 兼容别名的候选列表。
///
/// 实际发送到 Hook stdin `tool_name` 字段的始终是规范工具名本身；
/// 别名仅用于配置 `matcher` 匹配，避免已有规则无法命中。
pub fn tool_matcher_candidates(canonical_name: &str) -> Vec<&str> {
    let mut names = vec![canonical_name];
    match canonical_name {
        "exec_command" => names.extend(["Bash", "shell"]),
        "edit" => names.extend(["Edit", "apply_patch"]),
        "write" => names.extend(["Write", "apply_patch"]),
        "read" => names.push("Read"),
        "search" => names.extend(["Grep", "Glob"]),
        "web_search" => names.push("WebSearch"),
        "spawn_agent" => names.push("Agent"),
        "update_plan" => names.push("TodoWrite"),
        _ => {}
    }
    names
}

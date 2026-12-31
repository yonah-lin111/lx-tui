//! Hook 触发器匹配与 Claude/Codex 工具名别名兼容。

use regex::Regex;

/// Hook 组 `matcher` 的已编译表示。
#[derive(Debug, Clone)]
pub enum HookMatcher {
    All,
    Exact(Vec<String>),
    Mixed {
        exact: Vec<String>,
        regex: Vec<Regex>,
    },
    Regex(Regex),
}

/// 判断 matcher 文本是否为仅含规范工具名与 `|` 的精确匹配列表。
///
/// 包含 `-` 以支持 `mcp__codebase-memory-mcp__search_graph` 等带连字符的工具名精确匹配，
/// 避免误落入未锚定正则而产生前缀误命中。
pub fn is_exact_tool_pattern(pattern: &str) -> bool {
    !pattern.is_empty()
        && pattern
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '|'))
}

fn is_exact_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
}

fn is_mcp_server_wildcard(part: &str) -> bool {
    part.strip_prefix("mcp__")
        .and_then(|rest| rest.strip_suffix("__.*"))
        .is_some_and(is_exact_tool_name)
}

/// 按顶层 `|` 拆分支，不破坏括号分组 `(...)`、字符类 `[...]` 与反斜杠转义 `\`。
fn split_top_level_alternations(pattern: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut paren_depth = 0usize;
    let mut in_char_class = false;
    let mut class_start = false;
    let mut escaped = false;
    let mut start = 0usize;

    for (idx, ch) in pattern.char_indices() {
        if escaped {
            escaped = false;
            class_start = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            class_start = false;
            continue;
        }
        if in_char_class {
            if ch == '^' && class_start {
                continue;
            }
            if ch == ']' && !class_start {
                in_char_class = false;
            }
            class_start = false;
            continue;
        }
        match ch {
            '[' => {
                in_char_class = true;
                class_start = true;
            }
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '|' if paren_depth == 0 => {
                parts.push(&pattern[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&pattern[start..]);
    parts
}

impl HookMatcher {
    /// 解析 `matcher` 表达式。
    ///
    /// - `None`、`""` 或 `"*"` → [`Self::All`]
    /// - 仅由 `[A-Za-z0-9_-|]` 组成 → 按 `|` 拆分的精确匹配表
    /// - 顶层 `|` 同时包含精确工具名与正则分支 → [`Self::Mixed`]（精确分支严格等值比对，`mcp__<server>__.*` 自动整串锚定）
    /// - 其余表达式 → 编译正则表达式（纯 `mcp__<server>__.*` 分支同样整串锚定）
    pub fn parse(pattern: Option<&str>) -> Result<Self, regex::Error> {
        let Some(trimmed) = pattern.map(str::trim).filter(|text| !text.is_empty()) else {
            return Ok(Self::All);
        };
        if trimmed == "*" {
            return Ok(Self::All);
        }
        if is_exact_tool_pattern(trimmed) {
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

        let non_empty: Vec<&str> = split_top_level_alternations(trimmed)
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect();
        let has_exact = non_empty.iter().any(|part| is_exact_tool_name(part));
        let has_regex = non_empty.iter().any(|part| !is_exact_tool_name(part));

        if non_empty.len() > 1 && has_exact && has_regex {
            let mut exact = Vec::new();
            let mut regex = Vec::new();
            for part in non_empty {
                if is_exact_tool_name(part) {
                    exact.push(part.to_string());
                } else if is_mcp_server_wildcard(part) {
                    regex.push(Regex::new(&format!("^(?:{part})$"))?);
                } else {
                    regex.push(Regex::new(part)?);
                }
            }
            return Ok(Self::Mixed { exact, regex });
        }

        if !non_empty.is_empty() && non_empty.iter().all(|part| is_mcp_server_wildcard(part)) {
            let anchored = format!("^(?:{})$", non_empty.join("|"));
            return Ok(Self::Regex(Regex::new(&anchored)?));
        }

        Ok(Self::Regex(Regex::new(trimmed)?))
    }

    /// 判断目标值是否命中该匹配器。
    pub fn matches(&self, value: &str) -> bool {
        match self {
            Self::All => true,
            Self::Exact(items) => items.iter().any(|item| item == value),
            Self::Mixed { exact, regex } => {
                exact.iter().any(|item| item == value) || regex.iter().any(|re| re.is_match(value))
            }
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
            Self::Mixed { exact, regex } => candidates.iter().any(|candidate| {
                exact.iter().any(|item| item == candidate)
                    || regex.iter().any(|re| re.is_match(candidate))
            }),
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
        "apply_patch" => names.extend(["Edit", "edit"]),
        "write" => names.extend(["Write", "apply_patch"]),
        "read" => names.push("Read"),
        "search" => names.extend(["Grep", "Glob"]),
        "glob" => names.extend(["Glob"]),
        "web_search" => names.push("WebSearch"),
        "spawn_agent" => names.push("Agent"),
        name if crate::chat::plan::is_todo_tool_name(name) => {
            for alias in [
                crate::chat::plan::UPDATE_TODO_TOOL,
                crate::chat::plan::LEGACY_UPDATE_PLAN_TOOL,
                "TodoWrite",
            ] {
                if !names.contains(&alias) {
                    names.push(alias);
                }
            }
        }
        _ => {}
    }
    names
}

//! 已注册 Skill 加载卡片的展示视图（纯数据，由 `read` 工具读取已注册 `SKILL.md` 派生）。

use serde_json::Value;

use crate::skills::{
    SkillEntry, SkillReadMeta, match_registered_skill_path_cached,
    match_registered_skill_path_cached_in_entries,
};

/// 展开态正文预览保留上限（渲染层再按 `DETAIL_MAX_ROWS = 24` 截断，避免长文撑大状态内存）。
pub const PREVIEW_LINE_CAP: usize = 64;

/// 已注册 Skill 加载卡片的类型化展示数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDetailView {
    /// Skill 注册名（优先 frontmatter `name`）。
    pub name: String,
    /// 一行简介（来自 frontmatter `description`，可为空）。
    pub description: String,
    /// 作用域：`"project"` / `"user"`。
    pub scope: String,
    /// 来源：`"lx"` / `"agents"` / `"system"`。
    pub source: String,
    /// 展示路径（原始路径；渲染层负责按 home 缩短）。
    pub path: String,
    /// 读取行范围（如 `"1-31"`；流式早期无范围时为 `None`）。
    pub range: Option<String>,
    /// 本次读取行数（结算后有值）。
    pub read_lines: Option<usize>,
    /// 文件总行数（结算后有值）。
    pub total_lines: Option<usize>,
    /// 是否发生截断（需续读）。
    pub truncated: bool,
    /// 剥离 YAML frontmatter 与 `{line}: ` 行号前缀后的正文预览行。
    pub preview_lines: Vec<String>,
    /// 超出 [`PREVIEW_LINE_CAP`] 的剩余正文行数。
    pub preview_more: usize,
}

impl SkillDetailView {
    /// 流式参数早期派生（纯内存零 IO）：参数到达 `path` 且命中已注册 `SKILL.md` 时立即构造。
    pub fn from_arguments(arguments_json: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(arguments_json).ok()?;
        let path = value.get("path").and_then(Value::as_str)?.trim();
        let meta = match_registered_skill_path_cached(path)?;
        Some(Self::from_meta_and_arguments(meta, path, &value))
    }

    /// 测试辅助：使用显式注册表切片做纯内存参数派生，避免并行单测竞争全局缓存。
    #[cfg(test)]
    pub(crate) fn from_arguments_with_entries(
        arguments_json: &str,
        entries: &[SkillEntry],
    ) -> Option<Self> {
        let value: Value = serde_json::from_str(arguments_json).ok()?;
        let path = value.get("path").and_then(Value::as_str)?.trim();
        let meta = match_registered_skill_path_cached_in_entries(path, entries)?;
        Some(Self::from_meta_and_arguments(meta, path, &value))
    }

    /// 结算 / 历史重载统一派生：优先读取 `result_json["skill"]`，旧历史缺失时回退查内存注册表。
    pub fn from_result_json(result_json: &str, arguments_json: &str) -> Option<Self> {
        Self::from_result_json_inner(result_json, arguments_json, None)
    }

    /// 测试辅助：使用显式注册表切片做历史回退派生，避免并行单测竞争全局缓存。
    #[cfg(test)]
    pub(crate) fn from_result_json_with_entries(
        result_json: &str,
        arguments_json: &str,
        entries: &[SkillEntry],
    ) -> Option<Self> {
        Self::from_result_json_inner(result_json, arguments_json, Some(entries))
    }

    fn from_result_json_inner(
        result_json: &str,
        arguments_json: &str,
        entries: Option<&[SkillEntry]>,
    ) -> Option<Self> {
        let value: Value = serde_json::from_str(result_json).ok()?;
        if value.get("tool").and_then(Value::as_str)? != "read" {
            return None;
        }
        if value.get("kind").and_then(Value::as_str) != Some("file") {
            return None;
        }
        let arg_path = serde_json::from_str::<Value>(arguments_json)
            .ok()
            .and_then(|v| {
                v.get("path")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_string())
            })
            .filter(|s| !s.is_empty());
        let path = value
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or(arg_path)
            .unwrap_or_default();

        let meta = value
            .get("skill")
            .and_then(|v| serde_json::from_value::<SkillReadMeta>(v.clone()).ok())
            .or_else(|| match entries {
                Some(slice) => match_registered_skill_path_cached_in_entries(&path, slice),
                None => match_registered_skill_path_cached(&path),
            })?;

        let start_line = value
            .get("start_line")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        let end_line = value
            .get("end_line")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        let total_lines = value
            .get("total_lines")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok());
        let truncated = value
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let range = (start_line > 0 && end_line >= start_line)
            .then(|| format!("{start_line}-{end_line}"));
        let read_lines = if start_line > 0 && end_line >= start_line {
            Some(end_line.saturating_sub(start_line).saturating_add(1))
        } else {
            Some(0)
        };
        let content = value.get("content").and_then(Value::as_str).unwrap_or("");
        let (preview_lines, preview_more) = extract_preview(content, start_line);

        Some(Self {
            name: meta.name,
            description: meta.description,
            scope: meta.scope,
            source: meta.source,
            path,
            range,
            read_lines,
            total_lines,
            truncated,
            preview_lines,
            preview_more,
        })
    }

    fn from_meta_and_arguments(meta: SkillReadMeta, path: &str, args: &Value) -> Self {
        let offset = args
            .get("offset")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n > 0);
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n > 0);
        let range = match (offset, limit) {
            (Some(start), Some(count)) => Some(format!(
                "{start}-{}",
                start.saturating_add(count).saturating_sub(1)
            )),
            (Some(start), None) if start > 1 => Some(format!("{start}-")),
            _ => None,
        };
        Self {
            name: meta.name,
            description: meta.description,
            scope: meta.scope,
            source: meta.source,
            path: path.to_string(),
            range,
            read_lines: None,
            total_lines: None,
            truncated: false,
            preview_lines: Vec::new(),
            preview_more: 0,
        }
    }
}

/// 剥离 `read` 工具的 `{line}: ` 前缀以及文件开头的 YAML frontmatter，按 [`PREVIEW_LINE_CAP`] 截断。
fn extract_preview(content: &str, start_line: usize) -> (Vec<String>, usize) {
    if content.is_empty() {
        return (Vec::new(), 0);
    }
    let stripped: Vec<&str> = content.lines().map(strip_read_line_prefix).collect();
    let body_slice = if start_line <= 1 {
        strip_yaml_frontmatter(&stripped)
    } else {
        stripped.as_slice()
    };
    // 去掉 frontmatter 后的前导空行，让展开正文首行即标题/内容。
    let start = body_slice
        .iter()
        .position(|line| !line.trim().is_empty())
        .unwrap_or(body_slice.len());
    let trimmed = &body_slice[start..];
    if trimmed.len() <= PREVIEW_LINE_CAP {
        (
            trimmed.iter().map(|line| (*line).to_string()).collect(),
            0,
        )
    } else {
        let preview = trimmed[..PREVIEW_LINE_CAP]
            .iter()
            .map(|line| (*line).to_string())
            .collect();
        (preview, trimmed.len().saturating_sub(PREVIEW_LINE_CAP))
    }
}

/// 剥离 `read` 输出的 `12: text` 行号前缀；非行号格式保持原样。
fn strip_read_line_prefix(line: &str) -> &str {
    let Some((digits, rest)) = line.split_once(": ") else {
        return line;
    };
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        rest
    } else {
        line
    }
}

/// 剥离首行 `---` 到闭合 `---`（或 `...`）的 YAML frontmatter；未闭合时原样返回。
fn strip_yaml_frontmatter<'a>(lines: &'a [&'a str]) -> &'a [&'a str] {
    let Some(first) = lines.first() else {
        return lines;
    };
    if first.trim() != "---" {
        return lines;
    }
    for (idx, line) in lines.iter().enumerate().skip(1) {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            return &lines[idx + 1..];
        }
    }
    lines
}

#[cfg(test)]
mod tests;

//! MCP 工具身份数据：server / tool / 耗时 / 图片计数，以及错误原因。
//!
//! 参数与结果行仍保留在结构中，供旧记录兼容与数据指纹使用；身份卡渲染层不再展示它们。

use serde_json::Value;

/// MCP 结果正文单页行数（首批展示与每次点击 `more lines` 追加的步长）。
pub const RESULT_PAGE_SIZE: usize = 20;

/// MCP 工具结果里的已归档图片（只展示元数据，不读字节）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpImageView {
    pub path: String,
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

/// MCP 工具身份数据：server / tool / 耗时 / 图片计数，以及错误原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpDetailView {
    pub server: String,
    pub tool: String,
    /// 历史参数摘要（保留供旧数据/兼容；卡片不再在标题下重复展示）。
    pub summary: Option<String>,
    /// 格式化后的参数行（最多 20 行）。
    pub arguments: Vec<String>,
    pub arguments_more: usize,
    /// 结果文本行（按 [`RESULT_PAGE_SIZE`] 分页展开）。
    pub result: Vec<String>,
    pub result_more: usize,
    /// 上游结果是否已被截断（含截断标记行或已无更多落库文本）。
    pub result_truncated: bool,
    pub images: Vec<McpImageView>,
    pub images_omitted: usize,
    /// 调用耗时（毫秒）；旧记录可能缺失。
    pub duration_ms: Option<u64>,
}

impl McpDetailView {
    /// 只由工具名与参数构造：工具处于 Pending/Running 或失败/取消无 `"kind":"mcp"` 结果体时使用。
    pub fn from_arguments(name: &str, arguments_json: &str) -> Option<Self> {
        let (server, tool) = if let Some(rest) = name.strip_prefix(crate::mcp::MCP_PREFIX) {
            let (server, tool) = rest.split_once(crate::mcp::MCP_DELIMITER)?;
            if server.is_empty() || tool.is_empty() {
                return None;
            }
            (server.to_string(), tool.to_string())
        } else if name == crate::chat::tools::MCP_CALL_TOOL {
            crate::mcp::search::parse_mcp_call_target_parts(arguments_json)
                .unwrap_or_else(|| ("mcp".to_string(), name.to_string()))
        } else if matches!(
            name,
            "list_resources" | "list_resource_templates" | "read_resource"
        ) {
            let server = serde_json::from_str::<Value>(arguments_json)
                .ok()
                .and_then(|value| {
                    value
                        .get("server")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "all servers".to_string());
            (server, name.to_string())
        } else {
            return None;
        };
        Some(Self {
            server,
            tool,
            summary: argument_summary_of(arguments_json),
            arguments: argument_lines(arguments_json),
            arguments_more: argument_more(arguments_json),
            result: Vec::new(),
            result_more: 0,
            result_truncated: false,
            images: Vec::new(),
            images_omitted: 0,
            duration_ms: None,
        })
    }

    /// 由工具名 +（可选）落库结果 JSON + 参数 JSON 构造（历史重载与结算兜底共用）。
    pub fn from_tool(name: &str, result_json: Option<&str>, arguments_json: &str) -> Option<Self> {
        Self::from_parts(result_json, arguments_json)
            .or_else(|| Self::from_arguments(name, arguments_json))
    }

    /// 历史重载：结果体（落库 JSON）+ 调用参数。
    pub fn from_parts(result_json: Option<&str>, arguments_json: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(result_json?).ok()?;
        if value.get("kind").and_then(Value::as_str)? != "mcp" {
            return None;
        }
        let server = value.get("server")?.as_str()?.to_string();
        let tool = value.get("tool")?.as_str()?.to_string();
        let text = value.get("text").and_then(Value::as_str).unwrap_or("");
        let images = value
            .get("images")
            .and_then(Value::as_array)
            .map(|images| {
                images
                    .iter()
                    .filter_map(|image| {
                        Some(McpImageView {
                            path: image.get("path")?.as_str()?.to_string(),
                            mime: image
                                .get("mime")
                                .and_then(Value::as_str)
                                .unwrap_or("image/png")
                                .to_string(),
                            width: image.get("width")?.as_u64().unwrap_or(0) as u32,
                            height: image.get("height")?.as_u64().unwrap_or(0) as u32,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            server,
            tool,
            summary: argument_summary_of(arguments_json),
            arguments: argument_lines(arguments_json),
            arguments_more: argument_more(arguments_json),
            result: text_lines_limit(text, RESULT_PAGE_SIZE),
            result_more: text_more_after(text, RESULT_PAGE_SIZE),
            result_truncated: has_truncation_marker(text)
                || value
                    .get("truncated")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            images,
            images_omitted: value
                .get("images_omitted")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            duration_ms: value.get("duration_ms").and_then(Value::as_u64),
        })
    }

    /// 实时结算：直接由执行结果构造（与落库 JSON 同一口径）。
    pub fn from_result(result: &crate::chat::tools::McpToolResult, arguments_json: &str) -> Self {
        Self {
            server: result.server.clone(),
            tool: result.tool.clone(),
            summary: argument_summary_of(arguments_json),
            arguments: argument_lines(arguments_json),
            arguments_more: argument_more(arguments_json),
            result: text_lines_limit(&result.text, RESULT_PAGE_SIZE),
            result_more: text_more_after(&result.text, RESULT_PAGE_SIZE),
            result_truncated: has_truncation_marker(&result.text),
            images: result
                .images
                .iter()
                .map(|image| McpImageView {
                    path: image.path.display().to_string(),
                    mime: image.mime.clone(),
                    width: image.width,
                    height: image.height,
                })
                .collect(),
            images_omitted: result.images_omitted,
            duration_ms: result.duration_ms,
        }
    }

    /// 折叠标题里的参数摘要。
    pub fn argument_summary(&self) -> Option<String> {
        self.summary.clone()
    }

    /// 从已落库 `result_json` 追加下一页结果行；无法再追加时转为静态截断态，绝不产生无限 `more`。
    pub fn expand_result_page(&mut self, result_json: Option<&str>) -> bool {
        let Some(raw) = result_json else {
            if self.result_more > 0 {
                self.result_more = 0;
                self.result_truncated = true;
                return true;
            }
            return false;
        };
        let Ok(value) = serde_json::from_str::<Value>(raw) else {
            if self.result_more > 0 {
                self.result_more = 0;
                self.result_truncated = true;
                return true;
            }
            return false;
        };
        let text = value.get("text").and_then(Value::as_str).unwrap_or("");
        let filtered: Vec<&str> = text
            .lines()
            .filter(|line| !is_truncation_marker_line(line))
            .collect();
        let shown = self.result.len();
        if filtered.len() <= shown {
            let changed = self.result_more > 0 || !self.result_truncated;
            self.result_more = 0;
            self.result_truncated = true;
            return changed;
        }
        let next = filtered.len().min(shown.saturating_add(RESULT_PAGE_SIZE));
        self.result = filtered[..next].iter().map(|s| (*s).to_string()).collect();
        self.result_more = filtered.len().saturating_sub(next);
        if has_truncation_marker(text)
            || value
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            self.result_truncated = true;
        }
        true
    }

    /// 收起卡片时将分页窗口归零回首批 [`RESULT_PAGE_SIZE`] 行。
    pub fn reset_result_window(&mut self) {
        if self.result.len() > RESULT_PAGE_SIZE {
            let dropped = self.result.len() - RESULT_PAGE_SIZE;
            self.result.truncate(RESULT_PAGE_SIZE);
            self.result_more = self.result_more.saturating_add(dropped);
        }
    }
}

/// 第一个字符串参数（单行、最多 60 字符）。
fn argument_summary_of(arguments_json: &str) -> Option<String> {
    let value: Value = serde_json::from_str(arguments_json).ok()?;
    let object = value.as_object()?;
    for value in object.values() {
        let Some(text) = value.as_str() else {
            continue;
        };
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            return Some(text.chars().take(60).collect());
        }
    }
    None
}

/// 参数 JSON 格式化行（最多 20 行）。
fn argument_lines(arguments_json: &str) -> Vec<String> {
    let value: Value = serde_json::from_str(arguments_json).unwrap_or(Value::Null);
    let text = if value.is_null() {
        arguments_json.to_string()
    } else {
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| arguments_json.to_string())
    };
    text.lines().take(20).map(str::to_string).collect()
}

fn argument_more(arguments_json: &str) -> usize {
    let value: Value = serde_json::from_str(arguments_json).unwrap_or(Value::Null);
    let text = if value.is_null() {
        arguments_json.to_string()
    } else {
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| arguments_json.to_string())
    };
    text.lines().count().saturating_sub(20)
}

fn is_truncation_marker_line(line: &str) -> bool {
    let trimmed = line.trim();
    matches!(trimmed, "…[truncated]" | "[...truncated]" | "[truncated]")
        || (trimmed.starts_with("[truncated at ") && trimmed.ends_with(" bytes]"))
}

fn has_truncation_marker(text: &str) -> bool {
    text.lines().any(is_truncation_marker_line)
}

fn text_lines_limit(text: &str, limit: usize) -> Vec<String> {
    text.lines()
        .filter(|line| !is_truncation_marker_line(line))
        .take(limit)
        .map(str::to_string)
        .collect()
}

fn text_more_after(text: &str, limit: usize) -> usize {
    text.lines()
        .filter(|line| !is_truncation_marker_line(line))
        .count()
        .saturating_sub(limit)
}

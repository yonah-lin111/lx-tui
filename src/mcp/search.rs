//! 确定性本地 MCP 工具检索引擎（`mcp_search`）。
//!
//! 按加权词元 + BM25 风格逆文档频率对冻结 [`McpToolSnapshot`] 中的工具打分，
//! 同分按 `qualified` 字典序稳定排序，不引入重型外部检索依赖。

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::mcp::{McpToolEntry, McpToolSnapshot};

/// 默认单次返回上限。
pub const DEFAULT_SEARCH_LIMIT: usize = 5;
/// 单次返回硬上限。
pub const MAX_SEARCH_LIMIT: usize = 20;

/// 单条命中结果（序列化为紧凑 JSON 返回给模型）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct McpSearchHit {
    pub tool: String,
    pub server: String,
    pub read_only: bool,
    pub description: String,
    pub parameters: serde_json::Value,
}

/// 检索结果集。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct McpSearchResult {
    pub query: String,
    pub total_available: usize,
    pub hits: Vec<McpSearchHit>,
}

/// 在快照中按 `query`（可选限定 `server`、`read_only_only`）检索 MCP 工具。
pub fn search_mcp_tools(
    snapshot: &McpToolSnapshot,
    query: &str,
    server_filter: Option<&str>,
    read_only_only: bool,
    limit: usize,
) -> McpSearchResult {
    search_mcp_tools_with_filter(
        snapshot,
        query,
        server_filter,
        |entry| !read_only_only || entry.read_only_hint,
        limit,
    )
}

/// 在快照中按 `query`、可选 `server` 与自定义候选过滤器（如 Plan 模式白名单 / 只读策略）检索 MCP 工具。
pub fn search_mcp_tools_with_filter(
    snapshot: &McpToolSnapshot,
    query: &str,
    server_filter: Option<&str>,
    predicate: impl Fn(&McpToolEntry) -> bool,
    limit: usize,
) -> McpSearchResult {
    let cap = limit.clamp(1, MAX_SEARCH_LIMIT);
    let server_norm = server_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let candidates: Vec<&McpToolEntry> = snapshot
        .tools()
        .iter()
        .filter(|entry| {
            if !predicate(entry) {
                return false;
            }
            if let Some(ref srv) = server_norm
                && entry.server.to_ascii_lowercase() != *srv
            {
                return false;
            }
            true
        })
        .collect();

    let total_available = candidates.len();
    let query_tokens = tokenize(query);

    if query_tokens.is_empty() {
        let mut sorted = candidates;
        sorted.sort_by(|a, b| a.qualified.cmp(&b.qualified));
        let hits = sorted.into_iter().take(cap).map(entry_to_hit).collect();
        return McpSearchResult {
            query: query.to_string(),
            total_available,
            hits,
        };
    }

    let query_lower = query.trim().to_ascii_lowercase();
    // 精确工具名短路：当查询精确命中单个/少数工具的 `qualified`、`raw_name` 或 `server:raw_name` 时，
    // 直接返回精确命中项，不再用模糊匹配凑满 `limit` 浪费上下文。
    let mut exact_matches: Vec<&McpToolEntry> = candidates
        .iter()
        .copied()
        .filter(|entry| {
            let qualified_lower = entry.qualified.to_ascii_lowercase();
            let raw_lower = entry.raw_name.to_ascii_lowercase();
            let colon_lower = format!(
                "{}:{}",
                entry.server.to_ascii_lowercase(),
                entry.raw_name.to_ascii_lowercase()
            );
            qualified_lower == query_lower || raw_lower == query_lower || colon_lower == query_lower
        })
        .collect();
    if !exact_matches.is_empty() {
        exact_matches.sort_by(|a, b| a.qualified.cmp(&b.qualified));
        let hits = exact_matches
            .into_iter()
            .take(cap)
            .map(entry_to_hit)
            .collect();
        return McpSearchResult {
            query: query.to_string(),
            total_available,
            hits,
        };
    }

    // 计算文档频率（IDF 权重：稀有词得分更高）。
    let doc_count = candidates.len().max(1) as f64;
    let mut doc_freq: HashMap<String, usize> = HashMap::new();
    let doc_fields: Vec<DocFields> = candidates
        .iter()
        .map(|entry| {
            let fields = DocFields::from_entry(entry);
            for tok in &fields.all_tokens {
                *doc_freq.entry(tok.clone()).or_insert(0) += 1;
            }
            fields
        })
        .collect();

    let mut scored: Vec<(f64, &McpToolEntry)> = candidates
        .iter()
        .zip(doc_fields.iter())
        .filter_map(|(entry, fields)| {
            let mut score = 0.0_f64;
            // 精确名称匹配或子串匹配加分。
            let qualified_lower = entry.qualified.to_ascii_lowercase();
            let raw_lower = entry.raw_name.to_ascii_lowercase();
            if qualified_lower == query_lower || raw_lower == query_lower {
                score += 20.0;
            } else if raw_lower.contains(&query_lower) || qualified_lower.contains(&query_lower) {
                score += 8.0;
            }
            for q in &query_tokens {
                let df = doc_freq.get(q).copied().unwrap_or(0) as f64;
                let idf = ((doc_count - df + 0.5) / (df + 0.5) + 1.0).ln().max(0.5);
                if fields.name_tokens.contains(q) {
                    score += 3.0 * idf;
                } else if fields.name_tokens.iter().any(|t| t.contains(q.as_str())) {
                    score += 1.5 * idf;
                }
                if fields.server_tokens.contains(q) {
                    score += 2.0 * idf;
                }
                if fields.desc_tokens.contains(q) {
                    score += 1.0 * idf;
                } else if !q.is_ascii() && fields.desc_tokens.iter().any(|t| t.contains(q.as_str()))
                {
                    // 非 ASCII（如 CJK 中文词组无空格分词）允许在描述字段做确定性子串匹配。
                    score += 0.9 * idf;
                }
                if fields.param_tokens.contains(q) {
                    score += 0.8 * idf;
                } else if !q.is_ascii()
                    && fields.param_tokens.iter().any(|t| t.contains(q.as_str()))
                {
                    score += 0.6 * idf;
                }
            }
            (score > 0.0).then_some((score, *entry))
        })
        .collect();

    // 分数降序；同分按 qualified 字典序稳定排序。
    scored.sort_by(|(sa, a), (sb, b)| sb.total_cmp(sa).then_with(|| a.qualified.cmp(&b.qualified)));

    let hits = scored
        .into_iter()
        .take(cap)
        .map(|(_, entry)| entry_to_hit(entry))
        .collect();

    McpSearchResult {
        query: query.to_string(),
        total_available,
        hits,
    }
}

/// 将 `mcp_call` 的 `tool` 参数解析为快照中的规范 `qualified` 名称。
///
/// 支持 `mcp__<server>__<tool>` 与 `<server>:<tool>` 两种写法；
/// 精确匹配失败后支持无歧义的 ASCII 大小写不敏感回退（与 `mcp_search` 一致）。
pub fn resolve_mcp_call_target<'a>(
    snapshot: &'a McpToolSnapshot,
    raw_target: &str,
) -> Option<&'a McpToolEntry> {
    let trimmed = raw_target.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(entry) = snapshot.tool(trimmed) {
        return Some(entry);
    }
    if let Some((server, raw_name)) = trimmed.split_once(':') {
        let server = server.trim();
        let raw_name = raw_name.trim();
        if let Some(exact) = snapshot
            .tools()
            .iter()
            .find(|entry| entry.server == server && entry.raw_name == raw_name)
        {
            return Some(exact);
        }
        let mut ci = snapshot.tools().iter().filter(|entry| {
            entry.server.eq_ignore_ascii_case(server)
                && entry.raw_name.eq_ignore_ascii_case(raw_name)
        });
        let first = ci.next()?;
        return ci.next().is_none().then_some(first);
    }
    let mut ci = snapshot
        .tools()
        .iter()
        .filter(|entry| entry.qualified.eq_ignore_ascii_case(trimmed));
    let first = ci.next()?;
    ci.next().is_none().then_some(first)
}

/// 从 `mcp_call` 参数 JSON 中解析目标 `(server, tool)` 展示名（供 UI / `exec --json` 复用）。
pub fn parse_mcp_call_target_parts(arguments_json: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(arguments_json).ok()?;
    let raw = value
        .get("tool")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    if let Some(rest) = raw.strip_prefix(crate::mcp::MCP_PREFIX) {
        let (server, tool) = rest.split_once(crate::mcp::MCP_DELIMITER)?;
        if !server.is_empty() && !tool.is_empty() {
            return Some((server.to_string(), tool.to_string()));
        }
    }
    if let Some((server, tool)) = raw.split_once(':') {
        let server = server.trim();
        let tool = tool.trim();
        if !server.is_empty() && !tool.is_empty() {
            return Some((server.to_string(), tool.to_string()));
        }
    }
    None
}

/// 将检索结果格式化为简洁英文文本（供模型直接读取并调用 `mcp_call`）。
pub fn format_search_result_for_model(result: &McpSearchResult) -> String {
    if result.hits.is_empty() {
        return format!(
            "No MCP tools matched query {:?} ({} tools available). Try broader keywords or pass an empty string \"\" to list available tools.",
            result.query, result.total_available
        );
    }
    let mut out = format!(
        "Found {} MCP tool(s) for query {:?} (out of {} available). Call any tool via `mcp_call` with `tool` and `arguments`:\n",
        result.hits.len(),
        result.query,
        result.total_available
    );
    for hit in &result.hits {
        let ro = if hit.read_only { " [read-only]" } else { "" };
        out.push_str(&format!(
            "\n- `{}` (server: {}){ro}\n",
            hit.tool, hit.server
        ));
        if !hit.description.trim().is_empty() {
            out.push_str(&format!("  description: {}\n", hit.description.trim()));
        }
        let schema = serde_json::to_string(&hit.parameters).unwrap_or_else(|_| "{}".to_string());
        out.push_str(&format!("  parameters: {schema}\n"));
    }
    out
}

fn entry_to_hit(entry: &McpToolEntry) -> McpSearchHit {
    McpSearchHit {
        tool: entry.qualified.clone(),
        server: entry.server.clone(),
        read_only: entry.read_only_hint,
        description: entry.description.clone(),
        parameters: entry.parameters.clone(),
    }
}

struct DocFields {
    name_tokens: HashSet<String>,
    server_tokens: HashSet<String>,
    desc_tokens: HashSet<String>,
    param_tokens: HashSet<String>,
    all_tokens: HashSet<String>,
}

impl DocFields {
    fn from_entry(entry: &McpToolEntry) -> Self {
        let name_tokens: HashSet<String> = tokenize(&entry.raw_name).into_iter().collect();
        let server_tokens: HashSet<String> = tokenize(&entry.server).into_iter().collect();
        let desc_tokens: HashSet<String> = tokenize(&entry.description).into_iter().collect();
        let mut param_tokens = HashSet::new();
        if let Some(props) = entry
            .parameters
            .get("properties")
            .and_then(serde_json::Value::as_object)
        {
            for key in props.keys() {
                param_tokens.extend(tokenize(key));
            }
        }
        let mut all_tokens = HashSet::new();
        all_tokens.extend(name_tokens.iter().cloned());
        all_tokens.extend(server_tokens.iter().cloned());
        all_tokens.extend(desc_tokens.iter().cloned());
        all_tokens.extend(param_tokens.iter().cloned());
        Self {
            name_tokens,
            server_tokens,
            desc_tokens,
            param_tokens,
            all_tokens,
        }
    }
}

fn tokenize(text: &str) -> Vec<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

#[cfg(test)]
mod tests;

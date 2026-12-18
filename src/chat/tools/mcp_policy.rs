//! 只读 MCP 工具判定：供 Plan 模式、Explorer 子代理、BTW 与运行期准入共用。
//!
//! 判定原则（design §4.3）：
//! 1. 显式标注 `read_only_hint == true` 的工具放行（同时排除已知高危写工具名）；
//! 2. 对未标注 `read_only_hint` 的图检索服务，仅放行经过审核的精确 `(server, tool_name)`
//!    只读白名单（查询、追踪、覆盖检查等）；
//! 3. 索引变更、删除项目、ADR 写入、任意代码/命令执行或未知工具一律拒绝。

use crate::mcp::McpToolEntry;

/// 明确拒绝的写/索引/执行类 MCP 工具名（即使上游误标 `read_only_hint` 也不放行）。
const DENIED_READ_ONLY_TOOLS: &[&str] = &[
    "index_repository",
    "delete_project",
    "manage_adr",
    "ingest_traces",
    "ssh_connect",
    "ssh_exec",
    "execute",
    "write_file",
    "edit_file",
    "delete_file",
];

/// 经过审核的只读图检索精确 `(server, tool)` 例外白名单。
const AUDITED_READ_ONLY_PAIRS: &[(&str, &str)] = &[
    ("codegraph", "codegraph_explore"),
    ("codebase-memory-mcp", "search_graph"),
    ("codebase-memory-mcp", "trace_path"),
    ("codebase-memory-mcp", "get_code_snippet"),
    ("codebase-memory-mcp", "query_graph"),
    ("codebase-memory-mcp", "get_architecture"),
    ("codebase-memory-mcp", "get_graph_schema"),
    ("codebase-memory-mcp", "list_projects"),
    ("codebase-memory-mcp", "index_status"),
    ("codebase-memory-mcp", "check_index_coverage"),
    ("codebase-memory-mcp", "search_code"),
    ("context7", "resolve-library-id"),
    ("context7", "query-docs"),
    ("context7", "get-library-docs"),
];

/// 判定一条 MCP 工具条目是否可在只读环境（Plan / Explorer / BTW）声明并执行。
pub fn is_mcp_tool_read_only(tool: &McpToolEntry) -> bool {
    let server = tool.server.trim();
    let name = tool.raw_name.trim();
    if server.is_empty() || name.is_empty() {
        return false;
    }
    if DENIED_READ_ONLY_TOOLS
        .iter()
        .any(|denied| denied.eq_ignore_ascii_case(name))
    {
        return false;
    }
    if tool.read_only_hint {
        return true;
    }
    AUDITED_READ_ONLY_PAIRS
        .iter()
        .any(|(s, t)| s.eq_ignore_ascii_case(server) && t.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests;

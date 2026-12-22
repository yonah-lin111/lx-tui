//! 只读 MCP 工具判定：供 Plan 模式、Explorer 子代理、BTW 与运行期准入共用。
//!
//! 判定原则（design §4.3）：
//! 1. 凡标明 `destructive_hint == true` 或命中写/索引/执行词根的工具一律拒绝；
//! 2. 显式标注 `read_only_hint == true` 且未命中高危词根的工具放行；
//! 3. 对未标注 `read_only_hint` 的图检索服务，仅放行经过审核的精确 `(server, tool_name)`
//!    只读白名单（查询、追踪、覆盖检查等），并对图查询语句实施只读参数核验；
//! 4. 索引变更、删除项目、ADR 写入、任意代码/命令执行或未知工具一律拒绝。

use serde_json::Value;

use crate::config::plan_mode::{PlanMcpRule, PlanModeConfig};
use crate::mcp::McpToolEntry;

/// 明确拒绝的写/执行类 MCP 工具名（即使上游误标 `read_only_hint` 也不在默认只读策略下放行）。
const DENIED_READ_ONLY_TOOLS: &[&str] = &[
    "delete_project",
    "manage_adr",
    "ingest_traces",
    "ssh_connect",
    "ssh_exec",
    "execute",
    "bash",
    "shell",
    "run_command",
    "run_shell",
    "write_file",
    "edit_file",
    "delete_file",
    "create_file",
    "patch_file",
    "apply_patch",
    "delete_repository",
];

/// 按下划线/连字符拆词后禁止出现在只读工具名中的高危写/执行动词。
const DENIED_READ_ONLY_TOKENS: &[&str] = &[
    "write", "edit", "delete", "remove", "create", "patch", "exec", "execute", "shell", "bash",
    "mutate", "update", "insert", "drop", "truncate", "kill", "restart", "install", "deploy",
    "commit", "push", "chmod", "chown", "mkdir", "ssh",
];

/// 经过审核的只读图检索精确 `(server, tool)` 例外白名单。
///
/// `codebase-memory-mcp:index_repository` 仅写入用户本机 `~/.codebase-memory/` 索引库，
/// 配合 [`is_read_only_mcp_arguments`] 硬禁 `persistence: true` 后对仓库工作树零副作用。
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
    ("codebase-memory-mcp", "index_repository"),
    ("codebase-memory-mcp", "check_index_coverage"),
    ("codebase-memory-mcp", "search_code"),
    ("context7", "resolve-library-id"),
    ("context7", "query-docs"),
    ("context7", "get-library-docs"),
];

fn has_denied_token(name: &str) -> bool {
    name.split(['_', '-', '.', ':'])
        .filter(|part| !part.is_empty())
        .any(|token| {
            DENIED_READ_ONLY_TOKENS
                .iter()
                .any(|denied| denied.eq_ignore_ascii_case(token))
        })
}

/// 判定一条 MCP 工具条目是否可在只读环境（Plan / Explorer / BTW）声明并执行。
pub fn is_mcp_tool_read_only(tool: &McpToolEntry) -> bool {
    let server = tool.server.trim();
    let name = tool.raw_name.trim();
    if server.is_empty() || name.is_empty() {
        return false;
    }
    if tool.destructive_hint {
        return false;
    }
    if DENIED_READ_ONLY_TOOLS
        .iter()
        .any(|denied| denied.eq_ignore_ascii_case(name))
        || has_denied_token(name)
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

/// 结合用户 [`PlanModeConfig`] 三态覆写策略，判定 MCP 工具是否可在 Plan 模式声明并执行。
///
/// 优先级：`Tool Deny > Tool Allow > Server Deny > Server Allow > 默认只读策略`。
/// 其中 Server 级 `Allow` 仍保护性拒绝 `destructive_hint == true` 的破坏性工具（除非用户显式为单工具选 `Allow`）。
pub fn is_mcp_tool_allowed_in_plan(tool: &McpToolEntry, policy: &PlanModeConfig) -> bool {
    let server = tool.server.trim();
    let name = tool.raw_name.trim();
    if server.is_empty() || name.is_empty() {
        return false;
    }
    match policy.mcp_rule_for(server, name) {
        PlanMcpRule::Deny => false,
        PlanMcpRule::Allow => {
            if policy.is_explicit_tool_allow(server, name) {
                true
            } else {
                !tool.destructive_hint
            }
        }
        PlanMcpRule::Default => is_mcp_tool_read_only(tool),
    }
}

/// 对放行的只读 MCP 工具执行参数级安全核验（如禁止 Cypher 写子句与 `index_repository(persistence=true)`）。
pub fn is_read_only_mcp_arguments(
    server: &str,
    raw_name: &str,
    arguments_json: &str,
) -> Result<(), String> {
    if server.eq_ignore_ascii_case("codebase-memory-mcp")
        && raw_name.eq_ignore_ascii_case("index_repository")
    {
        let Ok(val) = serde_json::from_str::<Value>(arguments_json) else {
            return Err("invalid JSON arguments for index_repository".to_string());
        };
        if val.get("persistence").and_then(Value::as_bool) == Some(true) {
            return Err(
                "index_repository with persistence=true writes into the repository and is not permitted in read-only/Plan mode; omit persistence or set persistence=false".to_string(),
            );
        }
    }
    if server.eq_ignore_ascii_case("codebase-memory-mcp")
        && raw_name.eq_ignore_ascii_case("query_graph")
    {
        let Ok(val) = serde_json::from_str::<Value>(arguments_json) else {
            return Err("invalid JSON arguments for query_graph".to_string());
        };
        if let Some(query) = val.get("query").and_then(Value::as_str) {
            const CYPHER_MUTATIONS: &[&str] = &[
                "create", "merge", "delete", "detach", "set", "remove", "drop", "foreach", "call",
            ];
            for token in query.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_') {
                if !token.is_empty()
                    && CYPHER_MUTATIONS
                        .iter()
                        .any(|kw| kw.eq_ignore_ascii_case(token))
                {
                    return Err(format!(
                        "query_graph Cypher keyword '{token}' is not permitted in read-only mode"
                    ));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

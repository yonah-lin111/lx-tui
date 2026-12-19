//! 只读 MCP 策略单测：验证标注只读、图检索精确例外、写/索引工具拒绝与未知工具拒绝。

use serde_json::json;

use super::is_mcp_tool_read_only;
use crate::mcp::McpToolEntry;

fn entry(server: &str, original: &str, read_only_hint: bool) -> McpToolEntry {
    McpToolEntry {
        qualified: format!("mcp__{server}__{original}"),
        server: server.into(),
        raw_name: original.into(),
        description: String::new(),
        parameters: json!({"type": "object"}),
        read_only_hint,
        destructive_hint: false,
    }
}

#[test]
fn read_only_policy_allows_hinted_and_audited_graph_tools_and_blocks_writers() {
    // 明确标注 read_only_hint 的普通只读工具放行。
    assert!(is_mcp_tool_read_only(&entry("docs", "lookup", true)));

    // 经审核的图检索精确例外，即使未标 read_only_hint 也放行。
    assert!(is_mcp_tool_read_only(&entry(
        "codegraph",
        "codegraph_explore",
        false
    )));
    assert!(is_mcp_tool_read_only(&entry(
        "codebase-memory-mcp",
        "search_graph",
        false
    )));
    assert!(is_mcp_tool_read_only(&entry(
        "codebase-memory-mcp",
        "trace_path",
        false
    )));

    // 索引变更、删除项目、ADR 写、执行器即使被误标 read_only_hint 也必须拒绝。
    assert!(!is_mcp_tool_read_only(&entry(
        "codebase-memory-mcp",
        "index_repository",
        true
    )));
    assert!(!is_mcp_tool_read_only(&entry(
        "codebase-memory-mcp",
        "delete_project",
        false
    )));
    assert!(!is_mcp_tool_read_only(&entry(
        "codebase-memory-mcp",
        "manage_adr",
        true
    )));
    assert!(!is_mcp_tool_read_only(&entry(
        "custom",
        "search_and_mutate",
        false
    )));

    // destructive_hint == true 或含写/执行动词（bash/shell/create_file/patch_file）一律拒绝。
    let mut destructive = entry("docs", "lookup", true);
    destructive.destructive_hint = true;
    assert!(!is_mcp_tool_read_only(&destructive));
    assert!(!is_mcp_tool_read_only(&entry("custom", "run_shell", true)));
    assert!(!is_mcp_tool_read_only(&entry(
        "custom",
        "create_file",
        true
    )));
    assert!(!is_mcp_tool_read_only(&entry("custom", "patch_file", true)));

    // query_graph Cypher 只读参数校验。
    assert!(
        super::is_read_only_mcp_arguments(
            "codebase-memory-mcp",
            "query_graph",
            r#"{"query":"MATCH (n) RETURN n LIMIT 5"}"#
        )
        .is_ok()
    );
    assert!(
        super::is_read_only_mcp_arguments(
            "codebase-memory-mcp",
            "query_graph",
            r#"{"query":"MATCH (n) DETACH DELETE n"}"#
        )
        .is_err()
    );
    assert!(
        super::is_read_only_mcp_arguments(
            "codebase-memory-mcp",
            "query_graph",
            r#"{"query":"CREATE (n:Evil {name: 'x'})"}"#
        )
        .is_err()
    );
}

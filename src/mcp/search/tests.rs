use super::*;
use crate::mcp::{McpToolEntry, McpToolSnapshot};

fn entry(
    server: &str,
    raw: &str,
    desc: &str,
    read_only: bool,
    params: serde_json::Value,
) -> McpToolEntry {
    McpToolEntry {
        server: server.to_string(),
        raw_name: raw.to_string(),
        qualified: format!("mcp__{server}__{raw}"),
        description: desc.to_string(),
        parameters: params,
        read_only_hint: read_only,
        destructive_hint: !read_only,
    }
}

#[test]
fn search_ranks_exact_name_and_server_higher_deterministically() {
    let snap = McpToolSnapshot::for_test(vec![
        entry(
            "ssh-manager",
            "ssh_connect",
            "Connect to an SSH server",
            false,
            serde_json::json!({"type":"object","properties":{"host":{"type":"string"}}}),
        ),
        entry(
            "ssh-manager",
            "ssh_execute",
            "Execute a command over SSH",
            false,
            serde_json::json!({"type":"object","properties":{"command":{"type":"string"}}}),
        ),
        entry(
            "codegraph",
            "codegraph_explore",
            "Explore code symbols and call graph",
            true,
            serde_json::json!({"type":"object","properties":{"query":{"type":"string"}}}),
        ),
    ]);

    let res = search_mcp_tools(&snap, "ssh execute", None, false, 8);
    assert_eq!(res.total_available, 3);
    assert!(!res.hits.is_empty());
    assert_eq!(res.hits[0].tool, "mcp__ssh-manager__ssh_execute");

    // read_only_only 仅返回只读工具。
    let ro = search_mcp_tools(&snap, "", None, true, 8);
    assert_eq!(ro.hits.len(), 1);
    assert_eq!(ro.hits[0].tool, "mcp__codegraph__codegraph_explore");
}

#[test]
fn resolve_mcp_call_target_accepts_qualified_and_colon_syntax() {
    let snap = McpToolSnapshot::for_test(vec![entry(
        "ssh-manager",
        "ssh_execute",
        "Run command",
        false,
        serde_json::json!({"type":"object"}),
    )]);

    assert_eq!(
        resolve_mcp_call_target(&snap, "mcp__ssh-manager__ssh_execute")
            .map(|e| e.qualified.as_str()),
        Some("mcp__ssh-manager__ssh_execute")
    );
    assert_eq!(
        resolve_mcp_call_target(&snap, "ssh-manager:ssh_execute").map(|e| e.qualified.as_str()),
        Some("mcp__ssh-manager__ssh_execute")
    );
    assert!(resolve_mcp_call_target(&snap, "missing:tool").is_none());
}

#[test]
fn exact_tool_name_short_circuits_without_padding_fuzzy_hits() {
    let snap = McpToolSnapshot::for_test(vec![
        entry(
            "ssh-manager",
            "ssh_connect",
            "Connect to SSH",
            false,
            serde_json::json!({"type":"object"}),
        ),
        entry(
            "ssh-manager",
            "ssh_execute",
            "Execute over SSH",
            false,
            serde_json::json!({"type":"object"}),
        ),
        entry(
            "ssh-manager",
            "ssh_list_connections",
            "List active SSH connections",
            true,
            serde_json::json!({"type":"object"}),
        ),
    ]);

    let res = search_mcp_tools(&snap, "ssh_list_connections", None, false, 8);
    assert_eq!(
        res.hits.len(),
        1,
        "exact tool name query must short-circuit instead of padding fuzzy ssh_* hits"
    );
    assert_eq!(res.hits[0].tool, "mcp__ssh-manager__ssh_list_connections");
}

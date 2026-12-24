use super::*;
use crate::config::mcp::McpSection;
use std::collections::BTreeMap;

#[test]
fn snapshot_prompt_lists_ready_servers_only() {
    let snapshot = McpToolSnapshot {
        project: None,
        tools: Vec::new(),
        servers: vec![ServerSnapshot {
            name: "github".into(),
            instructions: Some("use issues".into()),
            has_resources: false,
        }],
        always_load_servers: std::collections::BTreeSet::new(),
        defer_threshold: None,
    };
    let prompt = snapshot.instructions_prompt().expect("prompt");
    assert!(prompt.contains("## MCP servers"));
    assert!(prompt.contains("### github"));
    assert!(prompt.contains("use issues"));
    assert!(McpToolSnapshot::default().instructions_prompt().is_none());
}

#[test]
fn empty_config_fingerprint_is_stable() {
    let manager = McpManager::new();
    let server = EffectiveServer {
        name: "x".into(),
        scope: crate::config::mcp::McpScope::User,
        config: McpServerConfig {
            enabled: true,
            transport: McpTransportConfig::Stdio {
                command: "true".into(),
                args: Vec::new(),
                cwd: None,
                env: BTreeMap::new(),
                env_vars: Vec::new(),
            },
            startup_timeout_sec: None,
            tool_timeout_sec: None,
            enabled_tools: None,
            disabled_tools: Vec::new(),
            always_load: false,
        },
        shadowed_user: false,
    };
    assert_eq!(manager.fingerprint(&server), manager.fingerprint(&server));
    let _ = McpSection::default();
}

#[test]
fn snapshot_without_servers_filters_tools_prompts_and_resources() {
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::Arc;

    let snapshot = Arc::new(McpToolSnapshot {
        project: Some(PathBuf::from("/repo")),
        tools: vec![
            McpToolEntry {
                qualified: "mcp__github__list_issues".into(),
                server: "github".into(),
                raw_name: "list_issues".into(),
                description: "List issues".into(),
                parameters: serde_json::json!({"type": "object"}),
                read_only_hint: true,
                destructive_hint: false,
            },
            McpToolEntry {
                qualified: "mcp__codegraph__explore".into(),
                server: "codegraph".into(),
                raw_name: "explore".into(),
                description: "Explore graph".into(),
                parameters: serde_json::json!({"type": "object"}),
                read_only_hint: true,
                destructive_hint: false,
            },
        ],
        servers: vec![
            ServerSnapshot {
                name: "github".into(),
                instructions: Some("use github issues".into()),
                has_resources: true,
            },
            ServerSnapshot {
                name: "codegraph".into(),
                instructions: Some("use codegraph explore".into()),
                has_resources: false,
            },
        ],
        ..McpToolSnapshot::default()
    });

    // Empty disabled set returns the exact same Arc without cloning inner vectors.
    let unchanged = snapshot.without_servers(&BTreeSet::new());
    assert!(Arc::ptr_eq(&snapshot, &unchanged));
    assert!(unchanged.has_resources());

    // Disabling "github" strips its tools, instructions, and resources capability.
    let mut disabled = BTreeSet::new();
    disabled.insert("github".to_string());
    let filtered = snapshot.without_servers(&disabled);
    assert_eq!(filtered.tools().len(), 1);
    assert_eq!(filtered.tools()[0].server, "codegraph");
    assert!(filtered.tool("mcp__github__list_issues").is_none());
    assert!(filtered.tool("mcp__codegraph__explore").is_some());
    assert!(filtered.server("github").is_none());
    assert!(filtered.server("codegraph").is_some());
    assert!(!filtered.has_resources());

    let prompt = filtered.instructions_prompt().expect("prompt");
    assert!(!prompt.contains("### github"));
    assert!(prompt.contains("### codegraph"));
}

#[test]
fn merge_monotonic_preserves_existing_servers_and_rejects_cross_root_overwrite() {
    let ws = PathBuf::from("/tmp/repo");
    let wt = PathBuf::from("/tmp/repo/.worktrees/feat");
    let make_tool = |server: &str, name: &str| McpToolEntry {
        qualified: format!("mcp__{server}__{name}"),
        server: server.into(),
        raw_name: name.into(),
        description: name.into(),
        parameters: serde_json::json!({"type": "object"}),
        read_only_hint: true,
        destructive_hint: false,
    };

    let base = Arc::new(McpToolSnapshot {
        project: Some(ws.clone()),
        servers: vec![
            ServerSnapshot {
                name: "codebase-memory-mcp".into(),
                instructions: Some("cbm".into()),
                has_resources: false,
            },
            ServerSnapshot {
                name: "codegraph".into(),
                instructions: Some("cg".into()),
                has_resources: false,
            },
        ],
        tools: vec![
            make_tool("codebase-memory-mcp", "list_projects"),
            make_tool("codegraph", "codegraph_explore"),
        ],
        ..McpToolSnapshot::default()
    });

    // 同根返回仅含 codegraph 的局部子集：不得抹掉已有 codebase-memory-mcp。
    let partial_same_root = Arc::new(McpToolSnapshot {
        project: Some(ws.clone()),
        servers: vec![ServerSnapshot {
            name: "codegraph".into(),
            instructions: Some("cg-v2".into()),
            has_resources: false,
        }],
        tools: vec![make_tool("codegraph", "codegraph_explore")],
        ..McpToolSnapshot::default()
    });
    let merged = base.merge_monotonic(&partial_same_root);
    assert!(merged.server("codebase-memory-mcp").is_some());
    assert!(
        merged
            .tool("mcp__codebase-memory-mcp__list_projects")
            .is_some()
    );
    assert_eq!(
        merged
            .server("codegraph")
            .and_then(|s| s.instructions.as_deref()),
        Some("cg-v2")
    );

    // 跨不同根（如 worktree 冷启动局部快照）：绝不覆盖主仓完整快照。
    let partial_other_root = Arc::new(McpToolSnapshot {
        project: Some(wt),
        servers: vec![ServerSnapshot {
            name: "codegraph".into(),
            instructions: Some("wt-only".into()),
            has_resources: false,
        }],
        tools: vec![make_tool("codegraph", "codegraph_explore")],
        ..McpToolSnapshot::default()
    });
    let preserved = base.merge_monotonic(&partial_other_root);
    assert!(Arc::ptr_eq(&preserved, &base));

    // 同根新就绪第三个 server（context7）：单调合并新增工具与 server。
    let added = Arc::new(McpToolSnapshot {
        project: Some(ws),
        servers: vec![ServerSnapshot {
            name: "context7".into(),
            instructions: Some("c7".into()),
            has_resources: false,
        }],
        tools: vec![make_tool("context7", "query-docs")],
        ..McpToolSnapshot::default()
    });
    let expanded = base.merge_monotonic(&added);
    assert_eq!(expanded.servers().len(), 3);
    assert!(
        expanded
            .tool("mcp__codebase-memory-mcp__list_projects")
            .is_some()
    );
    assert!(expanded.tool("mcp__codegraph__codegraph_explore").is_some());
    assert!(expanded.tool("mcp__context7__query-docs").is_some());
}
mod integration;

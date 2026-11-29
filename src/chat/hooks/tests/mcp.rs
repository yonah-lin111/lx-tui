//! `mcp_runner` 单元测试：`${a.b}` 模板替换、类型保留、缺失键报错与结果映射。

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio::sync::watch;

use crate::chat::hooks::mcp_runner::{HookMcpExecutor, expand_mcp_argument_template, run_mcp_tool};
use crate::mcp::{McpCallOutcome, McpFailureKind};

struct StubMcpExecutor {
    captured: Arc<Mutex<Vec<(String, Value)>>>,
    outcome: McpCallOutcome,
}

impl HookMcpExecutor for StubMcpExecutor {
    fn call_tool<'a>(
        &'a self,
        _server: &'a str,
        _tool: &'a str,
        qualified: &'a str,
        arguments: Value,
        _cancel: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = McpCallOutcome> + Send + 'a>> {
        if let Ok(mut guard) = self.captured.lock() {
            guard.push((qualified.to_string(), arguments));
        }
        let outcome = self.outcome.clone();
        Box::pin(async move { outcome })
    }
}

#[test]
fn template_expansion_preserves_json_types_and_rejects_missing_keys() {
    let event = json!({
        "cwd": "/repo",
        "tool_input": {
            "count": 3,
            "nested": { "flag": true }
        }
    });
    let mut template = Map::new();
    template.insert("count".into(), Value::String("${tool_input.count}".into()));
    template.insert(
        "flag".into(),
        Value::String("${tool_input.nested.flag}".into()),
    );
    template.insert("msg".into(), Value::String("dir=${cwd}".into()));

    let resolved = expand_mcp_argument_template(&template, &event).expect("expand");
    assert_eq!(resolved["count"], json!(3));
    assert_eq!(resolved["flag"], json!(true));
    assert_eq!(resolved["msg"], json!("dir=/repo"));

    let mut missing = Map::new();
    missing.insert("bad".into(), Value::String("${tool_input.missing}".into()));
    let err = expand_mcp_argument_template(&missing, &event).expect_err("missing key");
    assert!(err.contains("tool_input.missing"));
}

#[tokio::test]
async fn run_mcp_tool_maps_success_and_failure() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let ok_exec = StubMcpExecutor {
        captured: Arc::clone(&captured),
        outcome: McpCallOutcome::Success {
            text: r#"{"systemMessage":"notified"}"#.into(),
            images: Vec::new(),
            images_omitted: 0,
            truncated: false,
        },
    };
    let mut tpl = Map::new();
    tpl.insert("text".into(), Value::String("${cwd}".into()));
    let event = json!({ "cwd": "/work" });
    let (_tx, cancel) = watch::channel(false);

    let res = run_mcp_tool(
        Some(&ok_exec),
        "feishu",
        "send",
        &tpl,
        10,
        &event,
        cancel.clone(),
    )
    .await;
    assert_eq!(res.exit_code, Some(0));
    assert!(res.stdout.contains("notified"));
    assert_eq!(
        captured.lock().expect("lock")[0],
        ("mcp__feishu__send".into(), json!({"text": "/work"}))
    );

    let fail_exec = StubMcpExecutor {
        captured,
        outcome: McpCallOutcome::Failure {
            kind: McpFailureKind::ToolError,
            text: "boom".into(),
        },
    };
    let fail = run_mcp_tool(Some(&fail_exec), "feishu", "send", &tpl, 10, &event, cancel).await;
    assert!(fail.error.as_deref().is_some_and(|e| e.contains("boom")));
}

//! Prompt Cache 前缀稳定性：历史轮字节不随当前轮环境变化，工具回放走落库模型文本。

use super::*;

fn assembly(messages: &[ChatMessage], draft: &str, environment: &str) -> Assembly {
    super::super::assemble(&crate::chat::AssemblyInput {
        messages,
        draft,
        draft_attachments: &[],
        model: &crate::db::chat::ModelSnapshot {
            provider: "example".into(),
            model: "m".into(),
            variant: None,
        },
        context_limit: Some(200_000),
        output_limit: Some(4096),
        variant_params: None,
        compact: None,
        model_identity: Some("<model_identity>m</model_identity>"),
        environment: Some(environment),
        instructions: Some("<instructions>rules</instructions>"),
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        skill_blocks: &[],
        supports_image_input: true,
    })
}

/// 历史轮的 `<turn_context>` 与消息项逐字节稳定；当前轮环境只影响尾部。
#[test]
fn historical_turn_bytes_do_not_depend_on_current_environment() {
    let mut user = message("m1", 0, 0, "user", "complete", "old question");
    user.turn_context = Some("<environment_context>old</environment_context>".into());
    let assistant = message("m2", 1, 0, "assistant", "complete", "old answer");
    let messages = vec![user, assistant];

    let first = assembly(
        &messages,
        "new question",
        "<environment_context>new A</environment_context>",
    );
    let second = assembly(
        &messages,
        "new question",
        "<environment_context>new B</environment_context>",
    );

    // 当前轮上下文之前的所有项（环境 + 旧问答）必须完全相等。
    let stable_len = first.request.items.len() - 2;
    assert!(stable_len > 0);
    assert_eq!(
        first.request.items[..stable_len],
        second.request.items[..stable_len]
    );
    assert_eq!(
        first.request.items[0],
        ModelItem::UserText("<environment_context>old</environment_context>".into())
    );
    assert_eq!(
        first.request.items[1],
        ModelItem::UserText("old question".into())
    );
    assert_ne!(
        first.request.items[stable_len..],
        second.request.items[stable_len..]
    );
    // 系统提示不再内联环境快照：tools + system 前缀在轮间保持稳定。
    assert!(!first.system_prompt.contains("<environment_context>"));
}

/// v34 落库的模型文本优先于 UI 结果 JSON，保证跨轮回放逐字节一致。
#[test]
fn tool_replay_prefers_persisted_model_output() {
    let mut record = tool(
        0,
        "call-1",
        "read",
        "completed",
        r#"{"path":"a.rs"}"#,
        Some(r#"{"content":"raw","diff":"ui only"}"#),
        None,
    );
    record.model_output = Some("file a.rs\nline 1".into());
    let mut assistant = message("m2", 1, 0, "assistant", "complete", "done");
    assistant.tools = vec![record];
    let user = message("m1", 0, 0, "user", "complete", "look");
    let result = assembly(&[user, assistant], "next", "<env/>");
    assert!(
        result.request.items.iter().any(|item| matches!(
            item,
            ModelItem::ToolResult { content, .. } if content == "file a.rs\nline 1"
        )),
        "必须回放 model_output"
    );
}

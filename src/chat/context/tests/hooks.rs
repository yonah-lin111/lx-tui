//! 上下文装配 Hook 注入测试：sequence 顺序插入、XML 转义、预算扣除与 compact 过滤。

use super::*;
use crate::db::chat::HookContextRecord;

#[test]
fn hook_contexts_inject_in_sequence_order_with_xml_escaping() {
    let messages = vec![
        message("u0", 1, 0, "user", "complete", "turn 1"),
        message("a0", 2, 0, "assistant", "complete", "ans 1"),
    ];
    let hook_contexts = vec![
        HookContextRecord {
            sequence: 0,
            event_name: "SessionStart".into(),
            injected_context: "Rule <tag> & \"quote\"".into(),
        },
        HookContextRecord {
            sequence: 3,
            event_name: "UserPromptSubmit".into(),
            injected_context: "extra </hook-context> context".into(),
        },
    ];
    let assembly = assemble(&AssemblyInput {
        messages: &messages,
        draft: "draft 2",
        draft_attachments: &[],
        model: &model(),
        context_limit: None,
        output_limit: None,
        variant_params: None,
        compact: None,
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &hook_contexts,
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });

    assert_eq!(
        assembly.request.items,
        vec![
            ModelItem::UserText(
                "<hook-context event=\"SessionStart\">\nRule &lt;tag&gt; &amp; &quot;quote&quot;\n</hook-context>"
                    .into()
            ),
            ModelItem::UserText("turn 1".into()),
            ModelItem::AssistantText("ans 1".into()),
            ModelItem::UserText(
                "<hook-context event=\"UserPromptSubmit\">\nextra &lt;/hook-context&gt; context\n</hook-context>"
                    .into()
            ),
            ModelItem::UserText("draft 2".into()),
        ]
    );
}

#[test]
fn hook_contexts_deduct_from_budget_and_respect_compact_checkpoint() {
    let base_reserve =
        super::super::ENVELOPE_RESERVE_TOKENS + super::super::USER_SHELL_INJECTION_RESERVE_TOKENS;
    let turn_text = "t".repeat(1_600);
    let messages = vec![
        message("u0", 0, 0, "user", "complete", &turn_text),
        message("a0", 1, 0, "assistant", "complete", "ok"),
        message("u1", 3, 1, "user", "complete", &"n".repeat(1_600)),
        message("a1", 4, 1, "assistant", "complete", "ok"),
    ];
    let hook_contexts = vec![
        HookContextRecord {
            sequence: 2,
            event_name: "PostToolUse".into(),
            injected_context: "h".repeat(1_600),
        },
        HookContextRecord {
            sequence: 5,
            event_name: "SessionStart".into(),
            injected_context: "post-compact context".into(),
        },
    ];

    let assembly = assemble(&AssemblyInput {
        messages: &messages,
        draft: "go",
        draft_attachments: &[],
        model: &model(),
        context_limit: Some(base_reserve + 900),
        output_limit: Some(0),
        variant_params: None,
        compact: None,
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &hook_contexts,
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });
    assert_eq!(assembly.omitted_turns, 1, "Hook 上下文体积计入预算扣除");

    let compact = CompactContext {
        end_sequence: 4,
        summary: "summary".into(),
        model_label: "gpt".into(),
    };
    let after_compact = assemble(&AssemblyInput {
        messages: &messages,
        draft: "go",
        draft_attachments: &[],
        model: &model(),
        context_limit: None,
        output_limit: None,
        variant_params: None,
        compact: Some(&compact),
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &hook_contexts,
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });
    let text = format!("{:?}", after_compact.request.items);
    assert!(!text.contains(&"h".repeat(50)));
    assert!(text.contains("post-compact context"));
}

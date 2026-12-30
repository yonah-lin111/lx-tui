//! 系统提示的线上拆分：代理安全线（system 槽 ≤ 2000 UTF-16 码元）与统一下发形状。
//!
//! 这一层的存在理由是一条实测故障：9router 的 CodeBuddy CN 执行器把**任何超过
//! 2000 长度单位**的 system 消息整条替换成中性提示，lx 的身份与全部规则因此失效
//! （模型开始自称「混元 / AI 助手」）。上游 issue 见 decolua/9router#3339。
//!
//! 三条实测约束决定了这里的形状：
//! 1. 计数单位是 UTF-16 码元（JS `String.length`），不是 Unicode 字符；
//! 2. 只有 OpenAI Chat 的多条 `messages` 会被逐条判定；Anthropic 的 `system` 多 block
//!    与 Responses 的多 system 项都会被拼回一条再判长度；
//! 3. `user` 消息不受长度 gate（实测 12k 正常送达）。

use super::{MAX_SYSTEM_MESSAGE_UNITS, SYSTEM_INSTRUCTIONS_TAG, SystemPromptParts};

fn units(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.len_utf16() == 2 { 2 } else { 1 })
        .sum()
}

#[test]
fn head_never_exceeds_the_proxy_limit() {
    let prompt = crate::chat::prompt::system_prompt();
    let parts = SystemPromptParts::split(&prompt);
    assert!(
        units(&parts.head) <= MAX_SYSTEM_MESSAGE_UNITS,
        "首段 {} 码元超过上限",
        units(&parts.head)
    );
    assert!(!parts.head.is_empty());
}

#[test]
fn head_and_tail_reassemble_byte_for_byte() {
    let prompt = crate::chat::prompt::system_prompt();
    let parts = SystemPromptParts::split(&prompt);
    assert_eq!(
        format!("{}{}", parts.head, parts.tail),
        prompt,
        "拆分不得丢字或多字"
    );
    assert!(!parts.tail.is_empty(), "完整提示必然有剩余规则段");
}

#[test]
fn head_is_cut_on_a_line_boundary() {
    let prompt = crate::chat::prompt::system_prompt();
    let parts = SystemPromptParts::split(&prompt);
    assert!(
        parts.head.ends_with('\n') || units(&parts.head) == MAX_SYSTEM_MESSAGE_UNITS,
        "切点应落在行边界"
    );
}

#[test]
fn short_prompt_has_no_tail() {
    let parts = SystemPromptParts::split("You are lx.");
    assert_eq!(parts.head, "You are lx.");
    assert!(parts.tail.is_empty());
    assert!(parts.tail_message().is_none(), "没有剩余规则时不得发空消息");
}

#[test]
fn empty_prompt_yields_an_empty_head() {
    let parts = SystemPromptParts::split("");
    assert!(parts.head.is_empty());
    assert!(parts.tail.is_empty());
}

#[test]
fn a_single_oversized_line_is_hard_split_on_char_boundaries() {
    // 首行就超限：必须按字符边界硬切，剩余部分整体归 tail。
    let line = "中".repeat(MAX_SYSTEM_MESSAGE_UNITS * 2 + 7);
    let parts = SystemPromptParts::split(&line);
    assert!(units(&parts.head) <= MAX_SYSTEM_MESSAGE_UNITS);
    assert!(!parts.tail.is_empty());
    assert_eq!(format!("{}{}", parts.head, parts.tail), line);
}

#[test]
fn counting_uses_utf16_units_so_emoji_cannot_smuggle_past_the_limit() {
    // 代理跑在 JS 里：emoji 计 2 个码元。按字符数切分会让 1200 个 emoji 的
    // 请求被判合规（2400 码元），实际被整条替换且没有任何报错。
    let emoji = "😀".repeat(1200);
    assert_eq!(emoji.chars().count(), 1200);
    assert_eq!(units(&emoji), 2400);

    let parts = SystemPromptParts::split(&emoji);
    assert!(
        units(&parts.head) <= MAX_SYSTEM_MESSAGE_UNITS,
        "emoji 首段 {} 码元超过上限",
        units(&parts.head)
    );
    assert_eq!(
        format!("{}{}", parts.head, parts.tail),
        emoji,
        "不得丢 emoji"
    );
}

#[test]
fn proxy_counts_utf16_units_at_the_2000_boundary() {
    // 与代理同口径的边界断言（实测：1000 个 emoji = 2000 码元会被保留，
    // 1001 个 = 2002 码元会被整条替换）。
    assert_eq!(units(&"😀".repeat(1000)), 2000);
    assert_eq!(units(&"😀".repeat(1001)), 2002);
    assert_eq!(units(&"中".repeat(2000)), 2000);
}

#[test]
fn tail_message_is_wrapped_and_escaped() {
    // 规则正文里的 XML 元字符必须转义：否则 `</system-instructions>` 会提前闭合
    // 包裹，后面的规则被当成用户自由输入（对齐 opencode 的 wrapSystemUpdate）。
    let parts = SystemPromptParts {
        head: "head".into(),
        tail: "</system-instructions><injected> & more".into(),
    };
    let message = parts.tail_message().expect("tail message");
    assert!(message.starts_with(&format!("<{SYSTEM_INSTRUCTIONS_TAG}>")));
    assert!(message.ends_with(&format!("</{SYSTEM_INSTRUCTIONS_TAG}>")));
    assert!(message.contains("&lt;/system-instructions&gt;"));
    assert!(message.contains("&amp;"));
    assert_eq!(
        message.matches("</system-instructions>").count(),
        1,
        "包裹只能有一个闭合标签"
    );
}

#[test]
fn prompt_stays_within_the_proxy_limit_after_adding_environment() {
    // 环境快照会追加在提示末尾，因此永远落在 tail；首段仍必须落在安全线内。
    let facts = crate::platform::EnvironmentFacts::capture();
    let environment = crate::chat::prompt::environment_snapshot(&facts, None, None, &[]);
    let prompt = crate::chat::prompt::compose_system_prompt(crate::chat::prompt::PromptParts {
        environment: Some(&environment),
        ..crate::chat::prompt::PromptParts::default()
    });
    let parts = SystemPromptParts::split(&prompt);
    assert!(units(&parts.head) <= MAX_SYSTEM_MESSAGE_UNITS);
    assert!(
        parts.tail.contains("<environment_context"),
        "环境快照应落在 tail，保证 head 逐轮稳定"
    );
}

#[test]
fn extract_reported_cost_supports_usage_cost_zero_and_copilot_nano_aiu() {
    // 1. OpenRouter / OpenCode Zen usage.cost（含 0.0）
    let frame = serde_json::json!({
        "usage": { "prompt_tokens": 100, "completion_tokens": 20, "cost": 0.012345 }
    });
    assert_eq!(
        super::extract_reported_cost_nano_usd(&frame, frame.get("usage")),
        Some(12_345_000)
    );
    let zero_frame = serde_json::json!({
        "usage": { "prompt_tokens": 100, "cost": 0.0 }
    });
    assert_eq!(
        super::extract_reported_cost_nano_usd(&zero_frame, zero_frame.get("usage")),
        Some(0)
    );

    // 2. GitHub Copilot copilot_usage.total_nano_aiu (/ 100 -> nano-USD)
    let copilot = serde_json::json!({
        "usage": { "prompt_tokens": 500, "completion_tokens": 100 },
        "copilot_usage": { "total_nano_aiu": 250_000_000.0 }
    });
    assert_eq!(
        super::extract_reported_cost_nano_usd(&copilot, copilot.get("usage")),
        Some(2_500_000)
    );

    // 3. openai_usage 透传 reported_cost_nano_usd
    let delta = super::openai_usage(&copilot).expect("usage delta");
    match delta {
        crate::chat::events::ChatDelta::Usage(usage) => {
            assert_eq!(usage.reported_cost_nano_usd, Some(2_500_000));
        }
        other => panic!("expected Usage delta, got {other:?}"),
    }
}

#[test]
fn extract_reported_cost_handles_opencode_allowance_locations_and_bounds() {
    // 1. usage.cost > 0 优先于 opencode.allowance
    let cost_wins = serde_json::json!({
        "usage": { "cost": 0.02, "opencode": { "allowance": 0.005 } }
    });
    assert_eq!(
        super::extract_reported_cost_nano_usd(&cost_wins, cost_wins.get("usage")),
        Some(20_000_000)
    );

    // 2. root.opencode.allowance 在 usage.cost == 0 时生效
    let root_allowance = serde_json::json!({
        "usage": { "cost": 0.0 },
        "opencode": { "allowance": 0.0042 }
    });
    assert_eq!(
        super::extract_reported_cost_nano_usd(&root_allowance, root_allowance.get("usage")),
        Some(4_200_000)
    );

    // 3. Responses API 帧的 response.opencode.allowance
    let responses_allowance = serde_json::json!({
        "type": "response.completed",
        "response": {
            "usage": { "input_tokens": 100, "output_tokens": 10, "cost": 0.0 },
            "opencode": { "allowance": 0.0031 }
        }
    });
    let resp_usage = responses_allowance.pointer("/response/usage");
    assert_eq!(
        super::extract_reported_cost_nano_usd(&responses_allowance, resp_usage),
        Some(3_100_000)
    );

    // 4. usage.cost 缺失但 opencode.allowance 显式为 0.0 时保留 Some(0)（而非 None）
    let zero_allowance = serde_json::json!({
        "usage": { "prompt_tokens": 100 },
        "opencode": { "allowance": 0.0 }
    });
    assert_eq!(
        super::extract_reported_cost_nano_usd(&zero_allowance, zero_allowance.get("usage")),
        Some(0)
    );

    // 5. 负数 allowance 被忽略
    let negative_allowance = serde_json::json!({
        "usage": { "prompt_tokens": 100 },
        "opencode": { "allowance": -1.5 }
    });
    assert_eq!(
        super::extract_reported_cost_nano_usd(&negative_allowance, negative_allowance.get("usage")),
        None
    );
}

// ------------------------------------------------- B6.1 逐协议工具确认边界与失败终帧 usage 保留

#[test]
fn b6_1_google_confirms_on_accepted_frame_and_blocks_max_tokens_or_conflict() {
    let mut dec = super::decoder_for("google", 801);
    dec.decode_frame(
        r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a"}},"thoughtSignature":"sig-a"}]}}]}"#,
    )
    .expect("frame 1");
    let c1 = dec.take_confirmed_tool_calls();
    assert_eq!(
        c1.len(),
        1,
        "Google must confirm on accepted frame before EOF"
    );
    assert_eq!(c1[0].name, "read");
    assert_eq!(c1[0].ordinal, 0);
    assert!(c1[0].provider_metadata_json.is_some());

    // 同帧 MAX_TOKENS 不得放行确认。
    let mut dec_cut = super::decoder_for("google", 802);
    dec_cut
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a"}}}]},"finishReason":"MAX_TOKENS"}]}"#,
        )
        .expect("max_tokens frame");
    assert!(
        dec_cut.take_confirmed_tool_calls().is_empty(),
        "MAX_TOKENS frame must not emit confirmed tool call"
    );

    // 同帧兄弟冲突：确认数为 0，但可信 usageMetadata 通过 take_failed_frame_usage 保留。
    let mut dec_err = super::decoder_for("google", 803);
    dec_err
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a"}}}]}}]}"#,
        )
        .expect("frame 1");
    assert_eq!(dec_err.take_confirmed_tool_calls().len(), 1);
    let err = dec_err
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f2","name":"read","args":{"path":"b"}}},{"functionCall":{"id":"f1","name":"read","args":{"path":"conflict"}}}]}}],"usageMetadata":{"promptTokenCount":50,"candidatesTokenCount":10}}"#,
        )
        .expect_err("sibling conflict must fail");
    assert!(err.contains("protocol error"));
    assert!(dec_err.take_confirmed_tool_calls().is_empty());
    let salvaged = dec_err
        .take_failed_frame_usage()
        .expect("trusted usage must be salvaged on failed frame");
    assert_eq!(salvaged.input, Some(50));
    assert_eq!(salvaged.output, Some(10));
}

#[test]
fn b6_1_responses_confirms_on_item_done_not_arguments_done_and_preserves_r4_usage() {
    let mut dec = super::decoder_for("openai-responses", 810);
    dec.decode_frame(
        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":""}}"#,
    )
    .expect("added a");
    dec.decode_frame(
        r#"{"type":"response.function_call_arguments.done","output_index":0,"item_id":"ita","arguments":"{\"path\":\"a\"}"}"#,
    )
    .expect("args done a");
    assert!(
        dec.take_confirmed_tool_calls().is_empty(),
        "arguments.done alone must not confirm execution"
    );
    dec.decode_frame(
        r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":"{\"path\":\"a\"}"}}"#,
    )
    .expect("item done a");
    let confirmed = dec.take_confirmed_tool_calls();
    assert_eq!(confirmed.len(), 1);
    assert_eq!(confirmed[0].call_id, "a");

    // R4：再登记 b（未 item.done），终帧遗漏 b 且带 usage -> 报错、不放行 b、保留 usage。
    dec.decode_frame(
        r#"{"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","id":"itb","call_id":"b","name":"read","arguments":""}}"#,
    )
    .expect("added b");
    let err = dec
        .decode_frame(
            r#"{"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":120,"output_tokens":30},"output":[{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":"{\"path\":\"a\"}"}]}}"#,
        )
        .expect_err("completed missing b must fail");
    assert!(err.contains("protocol error"));
    assert!(dec.take_confirmed_tool_calls().is_empty());
    let salvaged = dec
        .take_failed_frame_usage()
        .expect("R4 failed completed frame must preserve usage");
    assert_eq!(salvaged.input, Some(120));
    assert_eq!(salvaged.output, Some(30));
}

#[test]
fn b6_1_anthropic_holds_last_closed_block_until_next_block_or_tool_use_stop() {
    let mut dec = super::decoder_for("anthropic", 820);
    dec.decode_frame(r#"{"type":"message_start","message":{"role":"assistant","content":[]}}"#)
        .expect("start");
    dec.decode_frame(
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"a","name":"read","input":{}}}"#,
    )
    .expect("start a");
    dec.decode_frame(
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a\"}"}}"#,
    )
    .expect("delta a");
    dec.decode_frame(r#"{"type":"content_block_stop","index":0}"#)
        .expect("stop a");
    assert!(
        dec.take_confirmed_tool_calls().is_empty(),
        "A must wait for next block or tool_use stop"
    );

    // B block start 到达立即释放 A。
    dec.decode_frame(
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"b","name":"read","input":{}}}"#,
    )
    .expect("start b");
    let released_a = dec.take_confirmed_tool_calls();
    assert_eq!(released_a.len(), 1);
    assert_eq!(released_a[0].call_id, "a");

    dec.decode_frame(
        r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"b\"}"}}"#,
    )
    .expect("delta b");
    dec.decode_frame(r#"{"type":"content_block_stop","index":1}"#)
        .expect("stop b");
    assert!(dec.take_confirmed_tool_calls().is_empty());

    // pause_turn 不得释放尾项 B。
    dec.decode_frame(r#"{"type":"message_delta","delta":{"stop_reason":"pause_turn"}}"#)
        .expect("pause_turn");
    assert!(
        dec.take_confirmed_tool_calls().is_empty(),
        "pause_turn must not release tail tool call"
    );

    // 对照：stop_reason=tool_use 释放尾项 B。
    let mut dec_ok = super::decoder_for("anthropic", 821);
    dec_ok
        .decode_frame(
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"b","name":"read","input":{}}}"#,
        )
        .expect("start b");
    dec_ok
        .decode_frame(r#"{"type":"content_block_stop","index":0}"#)
        .expect("stop b");
    assert!(dec_ok.take_confirmed_tool_calls().is_empty());
    dec_ok
        .decode_frame(r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#)
        .expect("tool_use stop");
    let released_b = dec_ok.take_confirmed_tool_calls();
    assert_eq!(released_b.len(), 1);
    assert_eq!(released_b[0].call_id, "b");
}

#[test]
fn b6_1_openai_and_compatible_confirm_only_on_tool_calls_finish() {
    for transport in ["openai", "openai-compatible"] {
        let mut dec = super::decoder_for(transport, 830);
        dec.decode_frame(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"read","arguments":"{\"path\":\"a\"}"}}]}}]}"#,
        )
        .expect("complete json without finish");
        assert!(
            dec.take_confirmed_tool_calls().is_empty(),
            "{transport}: complete json before finish_reason must not confirm"
        );
        dec.decode_frame(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#)
            .expect("tool_calls finish");
        let confirmed = dec.take_confirmed_tool_calls();
        assert_eq!(confirmed.len(), 1, "{transport}");
        assert_eq!(confirmed[0].call_id, "c1");
    }
}

#[test]
fn review_p2_1_anthropic_failed_message_delta_preserves_usage() {
    let mut dec = super::decoder_for("anthropic", 840);
    dec.decode_frame(
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"a","name":"read","input":{}}}"#,
    )
    .expect("start open tool");
    // 未闭合 tool_use 却收到 tool_use 终态，同时携带 usage：必须报错且保留 usage。
    let err = dec
        .decode_frame(
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":42}}"#,
        )
        .expect_err("unclosed tool_use on message_delta must fail");
    assert!(err.contains("protocol error"));
    let salvaged = dec
        .take_failed_frame_usage()
        .expect("anthropic failed message_delta must preserve usage");
    assert_eq!(salvaged.output, Some(42));
}

#[test]
fn review_p2_2_openai_choice_level_usage_preserved_on_failed_finish() {
    let mut dec = super::decoder_for("openai", 841);
    dec.decode_frame(
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"read","arguments":"{\"path\":\"a\"}"}}]}}]}"#,
    )
    .expect("tool delta");
    // 未知 finish_reason 报错且仅在 choice 级携带 usage：必须保留 usage。
    let err = dec
        .decode_frame(
            r#"{"choices":[{"delta":{},"finish_reason":"unknown_weird_reason","usage":{"prompt_tokens":50,"completion_tokens":12}}]}"#,
        )
        .expect_err("unknown finish_reason must fail");
    assert!(err.contains("unknown finish_reason"));
    let salvaged = dec
        .take_failed_frame_usage()
        .expect("choice-level usage must be preserved on failed finish");
    assert_eq!(salvaged.input, Some(50));
    assert_eq!(salvaged.output, Some(12));
}

#[test]
fn review_p2_3_google_same_frame_max_tokens_emits_truncated_tool_calls() {
    let mut dec = super::decoder_for("google", 842);
    let deltas = dec
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"g1","name":"read","args":{"path":"a"}}}]},"finishReason":"MAX_TOKENS"}]}"#,
        )
        .expect("same-frame MAX_TOKENS decodes");
    assert!(
        dec.take_confirmed_tool_calls().is_empty(),
        "MAX_TOKENS must block confirmation"
    );
    assert!(
        deltas.iter().any(|d| matches!(
            d,
            crate::chat::events::ChatDelta::ResponseFinished {
                stop: crate::chat::events::ModelStepStop::TruncatedToolCalls
            }
        )),
        "expected ModelStepStop::TruncatedToolCalls, got {deltas:?}"
    );
}

#[test]
fn review_p2_4_anthropic_missing_index_text_preserves_tool_use_and_message_stop_rejects_unreleased()
{
    let mut dec = super::decoder_for("anthropic", 843);
    dec.decode_frame(
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"a","name":"read","input":{}}}"#,
    )
    .expect("start tool at 0");
    dec.decode_frame(r#"{"type":"content_block_stop","index":0}"#)
        .expect("stop tool at 0");
    // 缺省 index 的 text 块不得覆盖 index 0 已闭合的 ToolUse 状态。
    dec.decode_frame(r#"{"type":"content_block_start","content_block":{"type":"text","text":""}}"#)
        .expect("text block without index");
    assert_eq!(dec.take_confirmed_tool_calls().len(), 1);
    let reuse_err = dec
        .decode_frame(
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"b","name":"read","input":{}}}"#,
        )
        .expect_err("reusing closed tool_use index 0 must still fail");
    assert!(reuse_err.contains("protocol error"));

    // 缺少 message_delta 直接 message_stop 时，若有 pending_release 必须报错而不是静默丢弃。
    let mut dec2 = super::decoder_for("anthropic", 844);
    dec2.decode_frame(
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"a","name":"read","input":{}}}"#,
    )
    .expect("start");
    dec2.decode_frame(r#"{"type":"content_block_stop","index":0}"#)
        .expect("stop");
    let stop_err = dec2
        .decode_frame(r#"{"type":"message_stop"}"#)
        .expect_err("message_stop without message_delta while tool pending must fail");
    assert!(stop_err.contains("protocol error"));
}

#[test]
fn review_p2_5_responses_arguments_delta_and_done_validate_call_id_and_name() {
    let mut dec = super::decoder_for("openai-responses", 845);
    dec.decode_frame(
        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"item_1","call_id":"call_1","name":"read","arguments":""}}"#,
    )
    .expect("added");
    let delta_err = dec
        .decode_frame(
            r#"{"type":"response.function_call_arguments.delta","output_index":0,"item_id":"item_1","call_id":"call_WRONG","delta":"{}"}"#,
        )
        .expect_err("mismatched call_id on delta must fail");
    assert!(delta_err.contains("protocol error"));

    let mut dec2 = super::decoder_for("openai-responses", 846);
    dec2.decode_frame(
        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"item_1","call_id":"call_1","name":"read","arguments":""}}"#,
    )
    .expect("added");
    let done_err = dec2
        .decode_frame(
            r#"{"type":"response.function_call_arguments.done","output_index":0,"item_id":"item_1","name":"write","arguments":"{}"}"#,
        )
        .expect_err("mismatched name on done must fail");
    assert!(done_err.contains("protocol error"));
}

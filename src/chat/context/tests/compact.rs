//! compact 上下文的装配测试：摘要前缀、检查点之后的消息与预算整形。
//!
//! 不变量（design §3.3 与 §6.5）：
//! - 有 active 检查点时只回放 `end_sequence` 之后的消息；
//! - 摘要进入系统段而不是伪造 user/assistant 消息；
//! - 撤销（`compact: None`）立即回到完整历史，不依赖任何缓存。

use super::*;

fn model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "example".into(),
        model: "m".into(),
        variant: None,
    }
}

fn assemble_with(
    messages: &[ChatMessage],
    draft: &str,
    compact: Option<&CompactContext>,
) -> Assembly {
    assemble(&AssemblyInput {
        messages,
        draft,
        draft_attachments: &[],
        model: &model(),
        context_limit: None,
        output_limit: None,
        variant_params: None,
        compact,
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    })
}

/// 两轮历史；第一轮在检查点范围内，第二轮在其之后。
fn two_turns() -> Vec<ChatMessage> {
    vec![
        message("u0", 0, 0, "user", "complete", "first question"),
        message("a0", 1, 0, "assistant", "complete", "first answer"),
        message("u1", 2, 1, "user", "complete", "second question"),
        message("a1", 3, 1, "assistant", "complete", "second answer"),
    ]
}

/// 有检查点：只回放检查点之后的消息，摘要进入系统提示。
#[test]
fn compact_replaces_earlier_messages_with_summary() {
    let messages = two_turns();
    let compact = CompactContext {
        end_sequence: 1,
        summary: "The user first asked about widgets; we agreed on the layout.".into(),
        model_label: "gpt-5".into(),
    };
    let assembly = assemble_with(&messages, "third question", Some(&compact));
    // 压缩摘要（items 首项）+ 检查点之后的消息（2 条）+ 当前草稿。
    assert_eq!(
        assembly.request.items.len(),
        4,
        "摘要 + user/assistant + 当前草稿"
    );
    let debug = format!("{:?}", assembly.request.items);
    assert!(debug.contains("second question"));
    assert!(
        !debug.contains("first question"),
        "检查点之前的原文不得再次回放"
    );
    // 摘要置于历史窗口最前方，不改写静态系统前缀。
    assert!(
        !assembly.system_prompt.contains("<compact_summary"),
        "手动 compact 摘要不得污染静态 system_prompt"
    );
    assert_eq!(
        assembly.request.system_prompt.as_deref(),
        Some(assembly.system_prompt.as_str())
    );
    assert!(
        matches!(
            assembly.request.items.first(),
            Some(ModelItem::UserText(text)) if text.contains("<compact_summary") && text.contains("widgets")
        ),
        "compact 摘要应置入 items 首项: {:?}",
        assembly.request.items
    );
}

/// 没有检查点：完整历史照常回放（撤销后立即生效）。
#[test]
fn without_compact_the_full_history_is_replayed() {
    let messages = two_turns();
    let assembly = assemble_with(&messages, "third question", None);
    let debug = format!("{:?}", assembly.request.items);
    assert!(debug.contains("first question"));
    assert!(debug.contains("second question"));
    assert!(!assembly.system_prompt.contains("<compact_summary"));
}

/// 摘要属性转义：模型名里的引号不能伪造结构。
#[test]
fn compact_summary_escapes_the_model_attribute() {
    let compact = CompactContext {
        end_sequence: 0,
        summary: "s".into(),
        model_label: "bad\" injected=\"x".into(),
    };
    let prompt = compact.as_prompt();
    assert!(!prompt.contains("injected=\"x\""), "属性必须转义：{prompt}");
    assert!(prompt.starts_with("<compact_summary model="));
    assert!(prompt.contains("do not answer it as a new request"));
}

/// 空摘要不注入：避免系统提示里出现空段落。
#[test]
fn empty_summary_is_not_injected() {
    let prompt = crate::chat::prompt::compose_system_prompt(crate::chat::prompt::PromptParts {
        compact: Some("   "),
        ..crate::chat::prompt::PromptParts::default()
    });
    assert!(!prompt.contains("<compact_summary"));
}

fn streaming_turn(turn: i64, user_seq: i64, asst_seq: i64) -> [ChatMessage; 2] {
    [
        message(
            &format!("u{turn}"),
            user_seq,
            turn,
            "user",
            "complete",
            "current turn",
        ),
        message(
            &format!("a{turn}"),
            asst_seq,
            turn,
            "assistant",
            "streaming",
            "",
        ),
    ]
}

fn terminal_shell_message(id: &str, seq: i64, turn: i64, cmd: &str) -> ChatMessage {
    let mut msg = message(id, seq, turn, "user", "complete", "");
    msg.kind = "user_shell".into();
    msg.parts.clear();
    msg.user_shell = Some(crate::db::chat::UserShellRecord {
        command: cmd.into(),
        cwd: "/tmp".into(),
        shell: "/bin/zsh".into(),
        state: "completed".into(),
        exit_code: Some(0),
        duration_ms: Some(12),
        output: "ok".into(),
        output_start: 0,
        output_end: 2,
        dropped_bytes: 0,
        truncated: false,
        runtime_epoch: None,
        process_id: None,
        revision: 1,
    });
    msg
}

#[test]
fn plan_completed_prefix_computes_exact_dual_cutpoints_and_keeps_trailing_shell_and_updates_in_suffix()
 {
    let mut stored = two_turns();
    // 末个完整问答之后追加一条 user_shell 与当前活跃流式轮。
    stored.push(terminal_shell_message("sh-after", 4, 2, "git status"));
    stored.extend(streaming_turn(3, 5, 6));

    let pre_draft_cwd = crate::db::cwd_switch::CwdSwitchRecord {
        id: "cwd-1".into(),
        sequence: 5,
        from_cwd: "/a".into(),
        to_cwd: "/b".into(),
        source: crate::db::cwd_switch::CwdSwitchSource::User,
        injected_prompt: "User switched working directory to /b".into(),
        created_at_ms: 100,
    };
    let prior_cp = crate::db::chat::CompactCheckpoint {
        id: "cp-1".into(),
        sequence: 2,
        operation_id: "autocompact-1".into(),
        base_checkpoint_id: None,
        start_sequence: 0,
        end_sequence: 1,
        summary_text: "prior summary".into(),
        model_label: "m".into(),
        kind: crate::db::chat::CompactKind::Compact,
        state: "active".into(),
        created_at_ms: 50,
    };
    let compact = CompactContext {
        end_sequence: prior_cp.end_sequence,
        summary: prior_cp.summary_text.clone(),
        model_label: prior_cp.model_label.clone(),
    };
    let assembly = assemble(&AssemblyInput {
        messages: &stored,
        draft: "current turn",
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
        cwd_switches: &[pre_draft_cwd],
        hook_contexts: &[],
        skill_blocks: &[],
        runtime_summary: None,
        supports_image_input: true,
        current_user_sequence: None,
    });
    assert!(assembly.has_compact_prompt);
    assert!(assembly.synthetic_user_indices.contains(&0));

    let plan = plan_completed_prefix(&CompletedPrefixPlanInput {
        assembly: &assembly,
        stored_messages: &stored,
        session_id: "sess-1",
        active_assistant_id: "a3",
        pane_active_checkpoint_id: Some("cp-1"),
        db_active_checkpoint: Some(&prior_cp),
        expected_revision: 7,
    })
    .expect("valid completed prefix plan");

    assert_eq!(plan.assistant_id, "a3");
    assert_eq!(plan.end_assistant_id, "a1");
    assert_eq!(plan.base_checkpoint_id.as_deref(), Some("cp-1"));
    assert_eq!(plan.expected_revision, 7);
    assert_eq!(plan.start_sequence, 2);
    assert_eq!(plan.end_sequence, 3);
    assert!(plan.had_prior_compact_item);

    // 切点包含旧摘要首项 + turn 1，但不包含 trailing user_shell、pre-draft cwd switch 与 current turn。
    let prefix = &assembly.request.items[..plan.item_cut];
    let suffix = &assembly.request.items[plan.item_cut..];
    assert!(matches!(&prefix[0], ModelItem::UserText(t) if t.contains("<compact_summary")));
    assert!(
        suffix
            .iter()
            .any(|it| matches!(it, ModelItem::UserText(t) if t.contains("git status")))
    );
    assert!(suffix.iter().any(
        |it| matches!(it, ModelItem::UserText(t) if t.contains("switched working directory"))
    ));
    assert!(
        suffix
            .iter()
            .any(|it| matches!(it, ModelItem::UserText(t) if t == "current turn"))
    );
    // `turns` 切点精确覆盖 turn 1 的 (user, assistant)，不吞掉 trailing user_shell 和草稿。
    assert_eq!(plan.turn_cut, 2);
    assert_eq!(assembly.request.turns[plan.turn_cut..].len(), 2);
}

#[test]
fn plan_completed_prefix_rejects_negative_cases() {
    // 1. 空历史（只有当前活跃流式轮）。
    let only_active = streaming_turn(0, 0, 1);
    let asm_empty = assemble_with(&only_active, "current turn", None);
    assert!(
        plan_completed_prefix(&CompletedPrefixPlanInput {
            assembly: &asm_empty,
            stored_messages: &only_active,
            session_id: "s",
            active_assistant_id: "a0",
            pane_active_checkpoint_id: None,
            db_active_checkpoint: None,
            expected_revision: 1,
        })
        .is_none(),
        "空历史不得生成正式前缀计划"
    );

    // 2. 伪序号（view 传入下标序号与 stored_messages 真实序号不一致）。
    let mut stored_real = two_turns();
    stored_real[0].sequence = 10;
    stored_real[1].sequence = 11;
    stored_real[2].sequence = 12;
    stored_real[3].sequence = 13;
    stored_real.extend(streaming_turn(2, 14, 15));
    let mut view_fake = stored_real.clone();
    for (idx, msg) in view_fake.iter_mut().enumerate() {
        msg.sequence = idx as i64;
    }
    let asm_fake = assemble_with(&view_fake, "current turn", None);
    assert!(
        plan_completed_prefix(&CompletedPrefixPlanInput {
            assembly: &asm_fake,
            stored_messages: &stored_real,
            session_id: "s",
            active_assistant_id: "a2",
            pane_active_checkpoint_id: None,
            db_active_checkpoint: None,
            expected_revision: 1,
        })
        .is_none(),
        "view_map 伪序号与 DB 真实序号不一致时必须拒绝"
    );

    // 3. 含未闭合工具（running）的旧轮不得纳入正式前缀。
    let mut unclosed = vec![
        message("u0", 0, 0, "user", "complete", "q0"),
        message("a0", 1, 0, "assistant", "complete", "a0"),
    ];
    unclosed[1].tools.push(crate::db::chat::ToolCallRecord {
        call_id: "c-run".into(),
        message_id: "a0".into(),
        name: "read".into(),
        arguments_json: "{}".into(),
        position: 0,
        status: "running".into(),
        result_json: None,
        error_text: None,
        model_output: None,
        provider_metadata_json: None,
        context_cleared_at_ms: None,
        context_trim_anchor: None,
        started_at_ms: 1,
        completed_at_ms: None,
        duration_ms: None,
    });
    unclosed.extend(streaming_turn(1, 2, 3));
    let asm_unclosed = assemble_with(&unclosed, "current turn", None);
    assert!(
        plan_completed_prefix(&CompletedPrefixPlanInput {
            assembly: &asm_unclosed,
            stored_messages: &unclosed,
            session_id: "s",
            active_assistant_id: "a1",
            pane_active_checkpoint_id: None,
            db_active_checkpoint: None,
            expected_revision: 1,
        })
        .is_none(),
        "包含未闭合工具的轮次不得推进正式检查点"
    );

    // 4. 仅由 `user_shell` 构成的前缀不能独自充当问答终点。
    let mut shell_only = vec![terminal_shell_message("sh-0", 0, 0, "ls")];
    shell_only.extend(streaming_turn(1, 1, 2));
    let asm_shell = assemble_with(&shell_only, "current turn", None);
    assert!(
        plan_completed_prefix(&CompletedPrefixPlanInput {
            assembly: &asm_shell,
            stored_messages: &shell_only,
            session_id: "s",
            active_assistant_id: "a1",
            pane_active_checkpoint_id: None,
            db_active_checkpoint: None,
            expected_revision: 1,
        })
        .is_none(),
        "user_shell 不能独自充当正式问答终点"
    );

    // 5. 省略旧轮（预算裁剪 omitted_turns > 0）禁止推进正式边界。
    let mut big_turns = vec![
        message("u0", 0, 0, "user", "complete", &"A".repeat(40_000)),
        message("a0", 1, 0, "assistant", "complete", &"B".repeat(40_000)),
        message("u1", 2, 1, "user", "complete", "short q1"),
        message("a1", 3, 1, "assistant", "complete", "short a1"),
    ];
    big_turns.extend(streaming_turn(2, 4, 5));
    let asm_omitted = assemble(&AssemblyInput {
        messages: &big_turns,
        draft: "current turn",
        draft_attachments: &[],
        model: &model(),
        context_limit: Some(6_000),
        output_limit: Some(512),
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
        hook_contexts: &[],
        skill_blocks: &[],
        runtime_summary: None,
        supports_image_input: true,
        current_user_sequence: None,
    });
    assert!(asm_omitted.omitted_turns > 0);
    assert!(
        plan_completed_prefix(&CompletedPrefixPlanInput {
            assembly: &asm_omitted,
            stored_messages: &big_turns,
            session_id: "s",
            active_assistant_id: "a2",
            pane_active_checkpoint_id: None,
            db_active_checkpoint: None,
            expected_revision: 1,
        })
        .is_none(),
        "存在被预算省略的旧轮时禁止推进正式检查点"
    );

    // 6. 中间有未配对消息缺口时，边界不得越过缺口。
    let mut with_gap = vec![
        message("u0", 0, 0, "user", "complete", "q0"),
        message("a0", 1, 0, "assistant", "complete", "a0"),
        // turn 1 缺 assistant，形成回放缺口
        message("u1-orphan", 2, 1, "user", "complete", "orphan"),
        message("u2", 3, 2, "user", "complete", "q2"),
        message("a2", 4, 2, "assistant", "complete", "a2"),
    ];
    with_gap.extend(streaming_turn(3, 5, 6));
    let asm_gap = assemble_with(&with_gap, "current turn", None);
    let plan_gap = plan_completed_prefix(&CompletedPrefixPlanInput {
        assembly: &asm_gap,
        stored_messages: &with_gap,
        session_id: "s",
        active_assistant_id: "a3",
        pane_active_checkpoint_id: None,
        db_active_checkpoint: None,
        expected_revision: 1,
    })
    .expect("gap before turn 2 should stop safely at turn 0");
    assert_eq!(plan_gap.end_assistant_id, "a0");
    assert_eq!(plan_gap.end_sequence, 1);

    // 7. 仅有不可转写图片附件、无任何正文的历史不得声称为已转写。
    let mut img_only = vec![
        message("u0", 0, 0, "user", "complete", ""),
        message("a0", 1, 0, "assistant", "complete", "   "),
    ];
    img_only[0]
        .attachments
        .push(crate::db::chat::MessageAttachmentMeta {
            id: "img-1".into(),
            position: 0,
            kind: crate::db::chat::MessageAttachmentKind::Image,
            label: "shot.png".into(),
            marker_start: None,
            marker_end: None,
            source_path: None,
            mime: Some("image/png".into()),
            width: Some(10),
            height: Some(10),
        });
    img_only.extend(streaming_turn(1, 2, 3));
    let asm_img = assemble_with(&img_only, "current turn", None);
    assert!(
        plan_completed_prefix(&CompletedPrefixPlanInput {
            assembly: &asm_img,
            stored_messages: &img_only,
            session_id: "s",
            active_assistant_id: "a1",
            pane_active_checkpoint_id: None,
            db_active_checkpoint: None,
            expected_revision: 1,
        })
        .is_none(),
        "仅有不可转写附件/空白的历史不得标为已完整转写"
    );
}

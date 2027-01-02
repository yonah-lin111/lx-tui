//! 模型切换 `<system-update>` 注入与系统提示词 `# Your Model` / `AGENTS.md` 装配测试。

use crate::db::chat::ModelSwitchRecord;

use super::*;

fn switch_record(sequence: i64, to_label: &str, prompt: &str) -> ModelSwitchRecord {
    ModelSwitchRecord {
        id: format!("msw-{sequence}"),
        sequence,
        after_user_sequence: None,
        from_provider: Some("anthropic".into()),
        from_model: Some("claude-sonnet-4".into()),
        from_variant: Some("high".into()),
        to_provider: "9router".into(),
        to_model: "deepseek-v4.1-flash".into(),
        to_variant: Some("max".into()),
        from_label: Some("Claude Sonnet 4 (high)".into()),
        to_label: to_label.into(),
        updated_sources: vec!["core/model".into()],
        injected_prompt: prompt.into(),
        created_at_ms: 1_700_000_000_000,
    }
}

#[test]
fn model_switch_injects_system_update_in_sequence_order_before_draft() {
    let messages = vec![
        message("u0", 0, 0, "user", "complete", "turn 1 question"),
        message("a0", 1, 0, "assistant", "complete", "turn 1 answer"),
        message("u1", 3, 1, "user", "complete", "turn 2 question"),
        message("a1", 4, 1, "assistant", "complete", "turn 2 answer"),
    ];
    let switches = vec![
        switch_record(2, "DeepSeek V4.1 Flash", "Switched before turn 2"),
        switch_record(5, "GPT-5", "Switched before draft"),
    ];
    let assembly = assemble(&AssemblyInput {
        messages: &messages,
        draft: "current draft",
        draft_attachments: &[],
        model: &model(),
        context_limit: None,
        output_limit: None,
        variant_params: None,
        compact: None,
        model_identity: Some("# Your Model\n- Name: GPT-5"),
        environment: Some("<environment_context/>"),
        instructions: Some(
            "# AGENTS.md instructions for /work\n\n<INSTRUCTIONS>\nUse rtk\n</INSTRUCTIONS>",
        ),
        skills: None,
        mcp: None,
        model_switches: &switches,
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });

    assert!(
        assembly
            .system_prompt
            .contains("# Your Model\n- Name: GPT-5")
    );
    assert!(
        assembly
            .system_prompt
            .contains("# AGENTS.md instructions for /work")
    );
    assert_eq!(
        assembly.request.items,
        vec![
            ModelItem::UserText("turn 1 question".into()),
            ModelItem::AssistantText("turn 1 answer".into()),
            ModelItem::UserText("<system-update>\nSwitched before turn 2\n</system-update>".into()),
            ModelItem::UserText("turn 2 question".into()),
            ModelItem::AssistantText("turn 2 answer".into()),
            ModelItem::UserText("<system-update>\nSwitched before draft\n</system-update>".into()),
            ModelItem::UserText("<turn_context>\n<environment_context/>\n</turn_context>".into()),
            ModelItem::UserText("current draft".into()),
        ]
    );
}

#[test]
fn trimmed_history_retains_latest_prior_model_switch_and_accounts_for_system_prompt_budget() {
    // 每轮正文 ≈ 1000 token；历史预算只够一轮，三轮合计远超。
    let long_text = |label: &str| format!("{label}{}", "x".repeat(4_000));
    let first = long_text("turn 1 ");
    let second = long_text("turn 2 ");
    let third = long_text("turn 3 ");
    let messages = vec![
        message("u0", 0, 0, "user", "complete", &first),
        message("a0", 1, 0, "assistant", "complete", "ok"),
        message("u1", 3, 1, "user", "complete", &second),
        message("a1", 4, 1, "assistant", "complete", "ok"),
        message("u2", 6, 2, "user", "complete", &third),
        message("a2", 7, 2, "assistant", "complete", "ok"),
    ];
    let switches = vec![
        switch_record(2, "Earlier Model", "Earlier switch"),
        switch_record(5, "Latest Prior Model", "Latest prior switch"),
    ];
    let environment = "<environment_context/>";
    let instructions = format!(
        "# AGENTS.md instructions\n\n<INSTRUCTIONS>\n{}\n</INSTRUCTIONS>",
        "r".repeat(40_000)
    );
    // 与 `assemble` 同一口径算出动态系统提示词（AGENTS.md）占用：本测试的预算只够一轮，正是因为它被扣除。
    let system_tokens = super::super::estimate_tokens(&instructions) as u64;
    let history_budget = 1_256;
    let context_limit = system_tokens
        + super::super::ENVELOPE_RESERVE_TOKENS
        + super::super::USER_SHELL_INJECTION_RESERVE_TOKENS
        + history_budget;

    let assembly = assemble(&AssemblyInput {
        messages: &messages,
        draft: "current draft",
        draft_attachments: &[],
        model: &model(),
        context_limit: Some(context_limit),
        output_limit: Some(0),
        variant_params: None,
        compact: None,
        model_identity: None,
        environment: Some(environment),
        instructions: Some(&instructions),
        skills: None,
        mcp: None,
        model_switches: &switches,
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });

    // 系统提示词（≈13k token）计入预算后只剩一轮；不计入时三轮都会保留。
    assert_eq!(
        assembly.omitted_turns, 2,
        "系统提示词开销必须从历史预算中扣除"
    );
    assert_eq!(
        assembly.request.items,
        vec![
            ModelItem::UserText("<system-update>\nLatest prior switch\n</system-update>".into()),
            ModelItem::UserText(third),
            ModelItem::AssistantText("ok".into()),
            ModelItem::UserText("<turn_context>\n<environment_context/>\n</turn_context>".into()),
            ModelItem::UserText("current draft".into()),
        ],
        "被裁掉轮次区间内的最后一条模型切换必须注入首个保留轮次之前"
    );
    assert!(
        !format!("{:?}", assembly.request.items).contains("Earlier switch"),
        "只保留紧邻首轮的最后一条历史切换"
    );
}

#[test]
fn compact_checkpoint_filters_earlier_model_switches() {
    let messages = vec![
        message("u0", 0, 0, "user", "complete", "turn 1"),
        message("a0", 1, 0, "assistant", "complete", "ans 1"),
        message("u1", 4, 1, "user", "complete", "turn 2"),
        message("a1", 5, 1, "assistant", "complete", "ans 2"),
    ];
    let switches = vec![
        switch_record(2, "Old Switch", "Before compact"),
        switch_record(6, "New Switch", "After compact"),
    ];
    let compact = CompactContext {
        end_sequence: 3,
        summary: "compacted summary".into(),
        model_label: "DeepSeek".into(),
    };
    let assembly = assemble(&AssemblyInput {
        messages: &messages,
        draft: "next",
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
        model_switches: &switches,
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });

    let serialized = format!("{:?}", assembly.request.items);
    assert!(!serialized.contains("Before compact"));
    assert!(serialized.contains("After compact"));
}

#[test]
fn permission_switches_interleave_with_model_switches_in_sequence_order() {
    let messages = vec![
        message("u0", 0, 0, "user", "complete", "turn 1"),
        message("a0", 1, 0, "assistant", "complete", "ans 1"),
    ];
    let model_switches = vec![switch_record(3, "GPT-5", "Model switched at 3")];
    let perm_switches = vec![crate::db::chat::PermissionSwitchRecord {
        id: "psw-1".into(),
        sequence: 2,
        from_mode: "workspace-write".into(),
        to_mode: "read-only".into(),
        injected_prompt: "Permission switched at 2".into(),
        created_at_ms: 0,
    }];
    let assembly = assemble(&AssemblyInput {
        messages: &messages,
        draft: "next",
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
        model_switches: &model_switches,
        permission_switches: &perm_switches,
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });
    assert_eq!(
        assembly.request.items,
        vec![
            ModelItem::UserText("turn 1".into()),
            ModelItem::AssistantText("ans 1".into()),
            ModelItem::UserText(
                "<system-update>\nPermission switched at 2\n</system-update>".into()
            ),
            ModelItem::UserText("<system-update>\nModel switched at 3\n</system-update>".into()),
            ModelItem::UserText("next".into()),
        ]
    );
}

#[test]
fn narrow_budget_with_empty_kept_retains_only_latest_switches() {
    let long_turn = "x".repeat(4_000);
    let messages = vec![
        message("u0", 0, 0, "user", "complete", &long_turn),
        message("a0", 1, 0, "assistant", "complete", "ok"),
        message("u1", 4, 1, "user", "complete", &long_turn),
        message("a1", 5, 1, "assistant", "complete", "ok"),
    ];
    let model_switches = vec![
        switch_record(2, "Early Model", "Early model switch"),
        switch_record(6, "Latest Model", "Latest model switch"),
    ];
    let perm_switches = vec![
        crate::db::chat::PermissionSwitchRecord {
            id: "psw-1".into(),
            sequence: 3,
            from_mode: "workspace-write".into(),
            to_mode: "read-only".into(),
            injected_prompt: "Early perm switch".into(),
            created_at_ms: 0,
        },
        crate::db::chat::PermissionSwitchRecord {
            id: "psw-2".into(),
            sequence: 7,
            from_mode: "read-only".into(),
            to_mode: "danger-full-access".into(),
            injected_prompt: "Latest perm switch".into(),
            created_at_ms: 0,
        },
    ];
    let context_limit = super::super::ENVELOPE_RESERVE_TOKENS
        + super::super::USER_SHELL_INJECTION_RESERVE_TOKENS
        + 500;
    let assembly = assemble(&AssemblyInput {
        messages: &messages,
        draft: "go",
        draft_attachments: &[],
        model: &model(),
        context_limit: Some(context_limit),
        output_limit: Some(0),
        variant_params: None,
        compact: None,
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &model_switches,
        permission_switches: &perm_switches,
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });

    assert_eq!(assembly.omitted_turns, 2);
    assert_eq!(
        assembly.request.items,
        vec![
            ModelItem::UserText("<system-update>\nLatest model switch\n</system-update>".into()),
            ModelItem::UserText("<system-update>\nLatest perm switch\n</system-update>".into()),
            ModelItem::UserText("go".into()),
        ],
        "kept 为空但裁剪过旧轮次时，只保留最新一条模型切换与最新一条权限切换"
    );
}

#[test]
fn skill_blocks_and_retained_updates_deduct_from_context_budget() {
    let base_reserve =
        super::super::ENVELOPE_RESERVE_TOKENS + super::super::USER_SHELL_INJECTION_RESERVE_TOKENS;

    // 1. skill_blocks 计入预算扣除与超限判定。
    let messages_skill = vec![
        message("u0", 0, 0, "user", "complete", &"q".repeat(4_000)),
        message("a0", 1, 0, "assistant", "complete", "ok"),
    ];
    let skill_blocks = vec!["s".repeat(2_000)];
    let assembly_skill = assemble(&AssemblyInput {
        messages: &messages_skill,
        draft: "go",
        draft_attachments: &[],
        model: &model(),
        context_limit: Some(base_reserve + 1_200),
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
        hook_contexts: &[],
        skill_blocks: &skill_blocks,
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });
    assert_eq!(
        assembly_skill.omitted_turns, 1,
        "计入 skill_blocks 后历史轮次应被裁剪"
    );
    assert!(!assembly_skill.draft_exceeds);

    let assembly_skill_exceeds = assemble(&AssemblyInput {
        messages: &messages_skill,
        draft: "go",
        draft_attachments: &[],
        model: &model(),
        context_limit: Some(base_reserve + 400),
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
        hook_contexts: &[],
        skill_blocks: &skill_blocks,
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });
    assert!(
        assembly_skill_exceeds.draft_exceeds,
        "skill_blocks 与草稿合计超限必须触发 draft_exceeds"
    );

    // 2. 体积较大的 `<system-update>` 计入预算：两轮本身放得下，但加上切换块后会再裁掉最老一轮。
    let turn_text = "t".repeat(1_600);
    let messages_sw = vec![
        message("u0", 0, 0, "user", "complete", &turn_text),
        message("a0", 1, 0, "assistant", "complete", "ok"),
        message("u1", 3, 1, "user", "complete", &"n".repeat(1_600)),
        message("a1", 4, 1, "assistant", "complete", "ok"),
    ];
    let perm_switches = vec![crate::db::chat::PermissionSwitchRecord {
        id: "psw-big".into(),
        sequence: 2,
        from_mode: "workspace-write".into(),
        to_mode: "read-only".into(),
        injected_prompt: "p".repeat(1_600),
        created_at_ms: 0,
    }];
    let assembly_sw = assemble(&AssemblyInput {
        messages: &messages_sw,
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
        permission_switches: &perm_switches,
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
    });
    assert_eq!(
        assembly_sw.omitted_turns, 1,
        "计入 `<system-update>` 开销后必须再裁掉最老一轮"
    );
    let serialized = format!("{:?}", assembly_sw.request.items);
    assert!(!serialized.contains(&turn_text));
    assert!(serialized.contains(&"n".repeat(1_600)));
    assert!(serialized.contains(&"p".repeat(1_600)));
}

fn cwd_switch_record(sequence: i64, to: &str, prompt: &str) -> crate::db::chat::CwdSwitchRecord {
    crate::db::chat::CwdSwitchRecord {
        id: format!("csw-{sequence}"),
        sequence,
        from_cwd: "/work".into(),
        to_cwd: to.into(),
        source: crate::db::chat::CwdSwitchSource::User,
        injected_prompt: prompt.into(),
        created_at_ms: 1_700_000_000_000,
    }
}

#[test]
fn cwd_switches_interleave_with_model_and_permission_switches_and_skip_empty() {
    let messages = vec![
        message("u0", 0, 0, "user", "complete", "turn 1"),
        message("a0", 1, 0, "assistant", "complete", "ans 1"),
    ];
    let model_switches = vec![switch_record(2, "GPT-5", "Model switched at 2")];
    let perm_switches = vec![crate::db::chat::PermissionSwitchRecord {
        id: "psw-2".into(),
        sequence: 2,
        from_mode: "workspace-write".into(),
        to_mode: "read-only".into(),
        injected_prompt: "Permission switched at 2".into(),
        created_at_ms: 0,
    }];
    let cwd_switches = vec![
        cwd_switch_record(2, "/work/sub", "Cwd switched at 2"),
        cwd_switch_record(3, "/work/empty", "   "),
        cwd_switch_record(4, "/work/other", "Cwd switched at 4"),
    ];
    let assembly = assemble(&AssemblyInput {
        messages: &messages,
        draft: "next",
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
        model_switches: &model_switches,
        permission_switches: &perm_switches,
        cwd_switches: &cwd_switches,
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
        hook_contexts: &[],
    });
    assert_eq!(
        assembly.request.items,
        vec![
            ModelItem::UserText("turn 1".into()),
            ModelItem::AssistantText("ans 1".into()),
            ModelItem::UserText("<system-update>\nModel switched at 2\n</system-update>".into()),
            ModelItem::UserText(
                "<system-update>\nPermission switched at 2\n</system-update>".into()
            ),
            ModelItem::UserText("<system-update>\nCwd switched at 2\n</system-update>".into()),
            ModelItem::UserText("<system-update>\nCwd switched at 4\n</system-update>".into()),
            ModelItem::UserText("next".into()),
        ],
        "同 sequence 下必须按 model(0) -> permission(1) -> cwd(2) 排序，且跳过空白 injected_prompt"
    );
}

#[test]
fn trimmed_history_retains_latest_prior_and_narrow_cwd_switch_and_counts_tokens() {
    let base_reserve =
        super::super::ENVELOPE_RESERVE_TOKENS + super::super::USER_SHELL_INJECTION_RESERVE_TOKENS;
    let turn_text = "t".repeat(1_600);
    let messages = vec![
        message("u0", 0, 0, "user", "complete", &turn_text),
        message("a0", 1, 0, "assistant", "complete", "ok"),
        message("u1", 4, 1, "user", "complete", &"n".repeat(1_600)),
        message("a1", 5, 1, "assistant", "complete", "ok"),
    ];
    let cwd_switches = vec![
        cwd_switch_record(2, "/work/early", "Early cwd switch"),
        cwd_switch_record(3, "/work/big", &"c".repeat(1_600)),
        cwd_switch_record(6, "/work/empty", ""),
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
        cwd_switches: &cwd_switches,
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
        hook_contexts: &[],
    });
    assert_eq!(assembly.omitted_turns, 1);
    let serialized = format!("{:?}", assembly.request.items);
    assert!(!serialized.contains("Early cwd switch"));
    assert!(serialized.contains(&"c".repeat(1_600)));

    // 极窄预算裁剪掉全部历史轮时，仅保留最后一条非空切换。
    let narrow_cwd = vec![
        cwd_switch_record(2, "/work/first", "First cwd"),
        cwd_switch_record(6, "/work/latest", "Latest cwd"),
    ];
    let narrow = assemble(&AssemblyInput {
        messages: &messages,
        draft: "go",
        draft_attachments: &[],
        model: &model(),
        context_limit: Some(base_reserve + 200),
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
        cwd_switches: &narrow_cwd,
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
        hook_contexts: &[],
    });
    assert_eq!(narrow.omitted_turns, 2);
    assert_eq!(
        narrow.request.items,
        vec![
            ModelItem::UserText("<system-update>\nLatest cwd\n</system-update>".into()),
            ModelItem::UserText("go".into()),
        ]
    );
}

#[test]
fn tool_source_cwd_switches_are_never_replayed_as_system_updates() {
    let base_reserve =
        super::super::ENVELOPE_RESERVE_TOKENS + super::super::USER_SHELL_INJECTION_RESERVE_TOKENS;
    let messages = vec![
        message("u0", 0, 0, "user", "complete", "turn 1"),
        message("a0", 1, 0, "assistant", "complete", "ans 1"),
        message("u1", 4, 1, "user", "complete", &"u".repeat(1_600)),
        message("a1", 5, 1, "assistant", "complete", "ans 2"),
    ];
    let mut legacy_auto_tool = cwd_switch_record(
        6,
        "/tmp/deleted-desktop-dir",
        "Automatically switched to /tmp/deleted-desktop-dir before write",
    );
    legacy_auto_tool.source = crate::db::chat::CwdSwitchSource::Tool;
    let mut explicit_tool_back = cwd_switch_record(7, "/work", "");
    explicit_tool_back.source = crate::db::chat::CwdSwitchSource::Tool;
    let manual_cd = cwd_switch_record(2, "/work/sub", "Manual cd to /work/sub");

    let cwd_switches = vec![manual_cd, legacy_auto_tool, explicit_tool_back];

    // 1. 常规回放：即便历史库中残留非空 injected_prompt 的 Tool 记录，也绝不注入 `<system-update>`；
    //    仅 User 来源（手动 `/cd`）照常注入。
    let assembly = assemble(&AssemblyInput {
        messages: &messages,
        draft: "turn 3",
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
        cwd_switches: &cwd_switches,
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
        hook_contexts: &[],
    });
    let serialized = format!("{:?}", assembly.request.items);
    assert!(
        serialized.contains("Manual cd to /work/sub"),
        "手动 /cd 必须正常注入: {serialized}"
    );
    assert!(
        !serialized.contains("deleted-desktop-dir"),
        "Tool 来源（含历史遗留非空 AutoBeforeWrite）绝不得跨轮倒置重放: {serialized}"
    );

    // 2. 裁剪历史轮（omitted_turns > 0）：前置保留也只挑 User 来源，不把 Tool 记录当最后一条。
    let trimmed = assemble(&AssemblyInput {
        messages: &messages,
        draft: "go",
        draft_attachments: &[],
        model: &model(),
        context_limit: Some(base_reserve + 200),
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
        cwd_switches: &cwd_switches,
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: None,
        runtime_summary: None,
        hook_contexts: &[],
    });
    assert_eq!(trimmed.omitted_turns, 2);
    assert_eq!(
        trimmed.request.items,
        vec![
            ModelItem::UserText("<system-update>\nManual cd to /work/sub\n</system-update>".into()),
            ModelItem::UserText("go".into()),
        ]
    );
}

#[test]
fn same_model_replays_reasoning_and_signatures_while_cross_model_drops_them() {
    use crate::chat::context::{ReplayModel, assistant_items_for_model};
    use crate::db::chat::ChatPart;

    let sig_r = r#"{"google":{"thoughtSignature":"sig-r"}}"#.to_string();
    let sig_t = r#"{"google":{"thoughtSignature":"sig-t"}}"#.to_string();
    let sig_c = r#"{"google":{"thoughtSignature":"sig-c"}}"#.to_string();

    let mut msg = message("a-gem", 1, 0, "assistant", "complete", "");
    msg.model_provider = Some("google".into());
    msg.model_id = Some("gemini-4-neon".into());
    msg.parts = vec![
        ChatPart {
            position: 0,
            kind: "reasoning".into(),
            content: "deep thought".into(),
            provider_metadata_json: Some(sig_r.clone()),
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
        ChatPart {
            position: 2,
            kind: "text".into(),
            content: "final answer".into(),
            provider_metadata_json: Some(sig_t.clone()),
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
    ];
    let mut t = tool(
        1,
        "c1",
        "read",
        "completed",
        r#"{"path":"a.rs"}"#,
        Some(r#"{"ok":true}"#),
        None,
    );
    t.provider_metadata_json = Some(sig_c.clone());
    msg.tools = vec![t];

    // 同模型：保留 reasoning、签名正文与签名工具调用。
    let same = assistant_items_for_model(&msg, Some(ReplayModel::new("google", "gemini-4-neon")));
    assert!(matches!(
        &same[0],
        ModelItem::AssistantReasoning { text, provider_metadata_json }
            if text == "deep thought" && provider_metadata_json.as_deref() == Some(sig_r.as_str())
    ));
    assert!(matches!(
        &same[1],
        ModelItem::AssistantToolCall { provider_metadata_json, .. }
            if provider_metadata_json.as_deref() == Some(sig_c.as_str())
    ));
    assert!(matches!(
        &same[3],
        ModelItem::AssistantSignedText { text, provider_metadata_json }
            if text == "final answer" && provider_metadata_json == &sig_t
    ));

    // 跨模型：跳过历史 reasoning，剥离正文与工具调用上的供应商签名。
    let cross = assistant_items_for_model(
        &msg,
        Some(ReplayModel::new("opencode-go", "deepseek-v4.1-flash")),
    );
    assert!(
        !cross
            .iter()
            .any(|item| matches!(item, ModelItem::AssistantReasoning { .. })),
        "cross-model replay must skip historical reasoning"
    );
    assert!(matches!(
        &cross[0],
        ModelItem::AssistantToolCall {
            provider_metadata_json: None,
            ..
        }
    ));
    assert_eq!(cross[2], ModelItem::AssistantText("final answer".into()));

    // 中断消息：同模型下丢弃尾部孤立 reasoning 且剥离尾部正文签名。
    let mut cut_msg = msg.clone();
    cut_msg.status = "interrupted".into();
    cut_msg.parts.push(ChatPart {
        position: 3,
        kind: "reasoning".into(),
        content: "orphan tail thought".into(),
        provider_metadata_json: Some(sig_r.clone()),
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    });
    let cut_items =
        assistant_items_for_model(&cut_msg, Some(ReplayModel::new("google", "gemini-4-neon")));
    assert!(
        !cut_items.iter().any(|item| matches!(
            item,
            ModelItem::AssistantReasoning { text, .. } if text == "orphan tail thought"
        )),
        "interrupted trailing orphan reasoning must be dropped"
    );
}

#[test]
fn anchored_model_switch_inserts_after_real_user_before_skills_and_replays_identically() {
    let mut sw = switch_record(45, "DeepSeek V4.1 Flash", "Model switched A -> B");
    sw.after_user_sequence = Some(43);

    let history = vec![
        message("u0", 0, 0, "user", "complete", "turn 1 question"),
        message("a0", 1, 0, "assistant", "complete", "turn 1 answer"),
    ];
    let skill_blocks = vec!["<skill>extra skill</skill>".to_string()];

    // 1. 当轮发送（user=43，物理更新=45，锚点=43）：位于真实 user 之后、skill_blocks 之前。
    let first = assemble(&AssemblyInput {
        messages: &history,
        draft: "Fix the parser.",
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
        model_switches: &[sw.clone()],
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &skill_blocks,
        supports_image_input: true,
        current_user_sequence: Some(43),
        runtime_summary: None,
    });
    let user_pos = first
        .request
        .items
        .iter()
        .position(|item| matches!(item, ModelItem::UserText(t) if t == "Fix the parser."))
        .expect("real user item");
    let update_pos = first
        .request
        .items
        .iter()
        .position(|item| {
            matches!(
                item,
                ModelItem::UserText(t) if t == "<system-update>\nModel switched A -> B\n</system-update>"
            )
        })
        .expect("anchored update item");
    let skill_pos = first
        .request
        .items
        .iter()
        .position(
            |item| matches!(item, ModelItem::UserText(t) if t == "<skill>extra skill</skill>"),
        )
        .expect("skill item");
    assert_eq!(update_pos, user_pos + 1, "锚定更新必须紧随真实用户消息");
    assert_eq!(skill_pos, update_pos + 1, "skill 块位于锚定更新之后");
    assert!(first.synthetic_user_indices.contains(&update_pos));
    assert!(!first.synthetic_user_indices.contains(&user_pos));
    assert!(
        first
            .request
            .turns
            .iter()
            .all(|t| !t.text.contains("Model switched")),
        "纯文本 turns 视图只保留真人内容"
    );

    // 2. 下一轮回放（user=43, assistant=44 已成为历史，新草稿 user=46）：
    //    锚定更新仍在 user 43 后、assistant 44 前，字节完全一致，且不漂移到 user 46 前（M09/M14）。
    let history2 = vec![
        message("u0", 0, 0, "user", "complete", "turn 1 question"),
        message("a0", 1, 0, "assistant", "complete", "turn 1 answer"),
        message("u43", 43, 1, "user", "complete", "Fix the parser."),
        message("a44", 44, 1, "assistant", "complete", "Fixed it."),
    ];
    let second = assemble(&AssemblyInput {
        messages: &history2,
        draft: "Run the test.",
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
        model_switches: &[sw.clone()],
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: Some(46),
        runtime_summary: None,
    });
    let u43_pos = second
        .request
        .items
        .iter()
        .position(|item| matches!(item, ModelItem::UserText(t) if t == "Fix the parser."))
        .expect("u43");
    let upd2_pos = second
        .request
        .items
        .iter()
        .position(|item| {
            matches!(
                item,
                ModelItem::UserText(t) if t == "<system-update>\nModel switched A -> B\n</system-update>"
            )
        })
        .expect("replayed update");
    let a44_pos = second
        .request
        .items
        .iter()
        .position(|item| matches!(item, ModelItem::AssistantText(t) if t == "Fixed it."))
        .expect("a44");
    assert_eq!(upd2_pos, u43_pos + 1);
    assert_eq!(a44_pos, upd2_pos + 1);
    assert_eq!(
        second.request.items[upd2_pos], first.request.items[update_pos],
        "当轮与下一轮回放字节必须完全一致"
    );
    assert!(second.groups()[1].max_pre_update_sequence.is_none());

    // 3. checkpoint 覆盖至 44 时，物理 45（锚点 43）已随宿主被覆盖，不得在压缩后再补一次（M14）。
    let compact = crate::chat::context::CompactContext {
        end_sequence: 44,
        summary: "Summary up to 44".into(),
        model_label: "Model B".into(),
    };
    let after_compact = assemble(&AssemblyInput {
        messages: &history2,
        draft: "After compact",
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
        model_switches: &[sw],
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        supports_image_input: true,
        current_user_sequence: Some(46),
        runtime_summary: None,
    });
    assert!(
        !after_compact.request.items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(t) if t.contains("Model switched A -> B")
        )),
        "checkpoint 覆盖 44 后不得再重放锚定到 43 的物理 45 记录"
    );
}

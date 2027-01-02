use std::path::PathBuf;

use super::*;
use crate::db::chat::RewindCommit;

fn open_test_db(label: &str) -> (Database, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "lx-model-switch-db-{label}-{}-{nanos}",
        std::process::id()
    ));
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).expect("workspace");
    let db = Database::open(&root.join("lx.db")).expect("open db");
    db.ensure_workspace(&workspace).expect("ensure workspace");
    (db, workspace)
}

/// 构造切换提交所需的模型身份（测试只关心提示词重算，不关心展示细节）。
fn identity(model: &ModelSnapshot, display_name: &str) -> crate::chat::agent::ModelIdentity {
    crate::chat::agent::ModelIdentity {
        display_name: display_name.into(),
        provider_id: model.provider.clone(),
        model_id: model.model.clone(),
        variant: model.variant.clone(),
        supports_image_input: false,
    }
}

#[test]
fn record_model_switch_allocates_shared_sequence_and_skips_unchanged() {
    let (db, workspace) = open_test_db("sequence");
    let initial_model = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: Some("high".into()),
    };
    let turn1 = db
        .begin_turn(&workspace, None, "hello", &initial_model)
        .expect("turn1");
    assert_eq!(turn1.user_sequence, 0);
    assert_eq!(turn1.assistant_sequence, 1);

    // 同一模型与等级重复设置不产生切换记录
    let noop = db
        .record_model_switch(
            &workspace,
            &ModelSwitchCommit {
                session_id: turn1.session_id.clone(),
                model: initial_model.clone(),
                from_label: Some("Claude Sonnet 4 (high)".into()),
                to_label: "Claude Sonnet 4".into(),
                updated_sources: vec!["core/model".into()],
                injected_prompt: String::new(),
                cwd: None,
                to_identity: identity(&initial_model, "Claude Sonnet 4"),
            },
        )
        .expect("noop switch");
    assert!(noop.is_none());

    // 切换到新模型：sequence 接在 assistant_sequence(1) 之后为 2
    let next_model = ModelSnapshot {
        provider: "9router".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("max".into()),
    };
    let sw1 = db
        .record_model_switch(
            &workspace,
            &ModelSwitchCommit {
                session_id: turn1.session_id.clone(),
                model: next_model.clone(),
                from_label: Some("Claude Sonnet 4 (high)".into()),
                to_label: "DeepSeek V4.1 Flash".into(),
                updated_sources: vec!["core/model".into(), "core/agents_md".into()],
                injected_prompt: "# Your Model\n- Name: DeepSeek V4.1 Flash".into(),
                cwd: None,
                to_identity: identity(&next_model, "DeepSeek V4.1 Flash"),
            },
        )
        .expect("record switch")
        .expect("created");
    assert_eq!(sw1.sequence, 2);
    assert!(!sw1.is_variant_only());
    assert_eq!(sw1.from_provider.as_deref(), Some("anthropic"));
    assert_eq!(sw1.to_provider, "9router");

    // 仅切换思考等级：sequence 递增为 3，且识别为 variant_only
    let variant_only_model = ModelSnapshot {
        provider: "9router".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("high".into()),
    };
    let sw2 = db
        .record_model_switch(
            &workspace,
            &ModelSwitchCommit {
                session_id: turn1.session_id.clone(),
                model: variant_only_model.clone(),
                from_label: Some("DeepSeek V4.1 Flash (max)".into()),
                to_label: "DeepSeek V4.1 Flash".into(),
                updated_sources: vec!["core/reasoning_effort".into()],
                injected_prompt: "# Your Model\n- Name: DeepSeek V4.1 Flash".into(),
                cwd: None,
                to_identity: identity(&variant_only_model, "DeepSeek V4.1 Flash"),
            },
        )
        .expect("record variant switch")
        .expect("created");
    assert_eq!(sw2.sequence, 3);
    assert!(sw2.is_variant_only());

    // 下一轮消息的 user_sequence 必须跨过模型切换 sequence(3) 分配为 4
    let turn2 = db
        .begin_turn(
            &workspace,
            Some(&turn1.session_id),
            "follow up",
            &variant_only_model,
        )
        .expect("turn2");
    assert_eq!(turn2.user_sequence, 4);
    assert_eq!(turn2.assistant_sequence, 5);

    let switches = db
        .model_switches(&workspace, &turn1.session_id)
        .expect("load switches");
    assert_eq!(switches.len(), 2);
    assert_eq!(switches[0].sequence, 2);
    assert_eq!(switches[1].sequence, 3);
}

#[test]
fn revert_model_switch_restores_previous_model_and_deletes_latest() {
    let (db, workspace) = open_test_db("revert-switch");
    let model_a = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: Some("high".into()),
    };
    let model_b = ModelSnapshot {
        provider: "9router".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("max".into()),
    };
    let turn = db
        .begin_turn(&workspace, None, "hello", &model_a)
        .expect("turn");
    let switch = db
        .record_model_switch(
            &workspace,
            &ModelSwitchCommit {
                session_id: turn.session_id.clone(),
                model: model_b.clone(),
                from_label: Some("Claude".into()),
                to_label: "DeepSeek".into(),
                updated_sources: vec!["core/model".into()],
                injected_prompt: "prompt b".into(),
                cwd: None,
                to_identity: identity(&model_b, "DeepSeek"),
            },
        )
        .expect("switch")
        .expect("created");
    let revision = db.session_revision(&turn.session_id).expect("revision");
    let previous = db
        .revert_model_switch(
            &workspace,
            &turn.session_id,
            &switch.id,
            revision,
            "op-revert-model",
        )
        .expect("revert");
    assert_eq!(previous, Some(model_a.clone()));
    assert!(
        db.model_switches(&workspace, &turn.session_id)
            .expect("switches")
            .is_empty(),
        "撤销后时间线条目必须删除"
    );
    assert_eq!(
        db.chat_session_model(&workspace, &turn.session_id)
            .expect("session model"),
        Some(model_a)
    );
    assert_eq!(
        db.session_revision(&turn.session_id).expect("revision"),
        revision + 1
    );
}

#[test]
fn rewind_deletes_model_switches_at_or_after_rewound_turn() {
    let (db, workspace) = open_test_db("rewind");
    let model_a = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: Some("high".into()),
    };
    let model_b = ModelSnapshot {
        provider: "9router".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("max".into()),
    };
    let model_c = ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };

    let turn1 = db
        .begin_turn(&workspace, None, "turn 1", &model_a)
        .expect("turn1");
    let sw_before_turn2 = db
        .record_model_switch(
            &workspace,
            &ModelSwitchCommit {
                session_id: turn1.session_id.clone(),
                model: model_b.clone(),
                from_label: Some("Claude".into()),
                to_label: "DeepSeek".into(),
                updated_sources: vec!["core/model".into()],
                injected_prompt: "prompt b".into(),
                cwd: None,
                to_identity: identity(&model_b, "DeepSeek"),
            },
        )
        .expect("sw1")
        .expect("created");
    let turn2 = db
        .begin_turn(&workspace, Some(&turn1.session_id), "turn 2", &model_b)
        .expect("turn2");
    let _sw_after_turn2 = db
        .record_model_switch(
            &workspace,
            &ModelSwitchCommit {
                session_id: turn1.session_id.clone(),
                model: model_c.clone(),
                from_label: Some("DeepSeek".into()),
                to_label: "GPT-5".into(),
                updated_sources: vec!["core/model".into()],
                injected_prompt: "prompt c".into(),
                cwd: None,
                to_identity: identity(&model_c, "GPT-5"),
            },
        )
        .expect("sw2")
        .expect("created");

    // 回退第 2 轮（sequence >= turn2.user_sequence）：第 2 轮之后的切换应被清理，第 1 轮之后的切换保留
    db.begin_operation(
        &workspace,
        "op-rewind-2",
        &turn1.session_id,
        &turn2.user_message_id,
        turn2.revision,
        "delete_only",
        "turn 2",
    )
    .expect("begin_operation");
    db.commit_rewind(
        &workspace,
        &RewindCommit {
            operation_id: "op-rewind-2".into(),
            session_id: turn1.session_id.clone(),
            target_user_message_id: turn2.user_message_id,
            expected_revision: turn2.revision,
            delete_conversation: true,
            revert_files: false,
            kind: "delete_only".into(),
            restored_file_count: 0,
            files_already_restored: false,
        },
    )
    .expect("rewind turn2");

    let remaining = db
        .model_switches(&workspace, &turn1.session_id)
        .expect("remaining switches");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, sw_before_turn2.id);
}

#[test]
fn rewind_restores_session_model_to_surviving_state() {
    let (db, workspace) = open_test_db("rewind-restore-model");
    let model_a = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: Some("high".into()),
    };
    let model_b = ModelSnapshot {
        provider: "9router".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("max".into()),
    };
    let model_c = ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };

    let turn1 = db
        .begin_turn(&workspace, None, "turn 1", &model_a)
        .expect("turn1");
    db.record_model_switch(
        &workspace,
        &ModelSwitchCommit {
            session_id: turn1.session_id.clone(),
            model: model_b.clone(),
            from_label: Some("Claude".into()),
            to_label: "DeepSeek".into(),
            updated_sources: vec!["core/model".into()],
            injected_prompt: "prompt b".into(),
            cwd: None,
            to_identity: identity(&model_b, "DeepSeek"),
        },
    )
    .expect("switch b")
    .expect("created");
    let turn2 = db
        .begin_turn(&workspace, Some(&turn1.session_id), "turn 2", &model_b)
        .expect("turn2");
    // 切到 C 但未产生消息：回退第 2 轮后该切换应被删除，模型回落到 B。
    db.record_model_switch(
        &workspace,
        &ModelSwitchCommit {
            session_id: turn1.session_id.clone(),
            model: model_c.clone(),
            from_label: Some("DeepSeek".into()),
            to_label: "GPT-5".into(),
            updated_sources: vec!["core/model".into()],
            injected_prompt: "prompt c".into(),
            cwd: None,
            to_identity: identity(&model_c, "GPT-5"),
        },
    )
    .expect("switch c")
    .expect("created");
    assert_eq!(
        db.chat_session_model(&workspace, &turn1.session_id)
            .expect("model before rewind"),
        Some(model_c.clone())
    );

    db.begin_operation(
        &workspace,
        "op-rewind-restore-model",
        &turn1.session_id,
        &turn2.user_message_id,
        turn2.revision,
        "delete_only",
        "turn 2",
    )
    .expect("begin_operation");
    db.commit_rewind(
        &workspace,
        &RewindCommit {
            operation_id: "op-rewind-restore-model".into(),
            session_id: turn1.session_id.clone(),
            target_user_message_id: turn2.user_message_id,
            expected_revision: turn2.revision,
            delete_conversation: true,
            revert_files: false,
            kind: "delete_only".into(),
            restored_file_count: 0,
            files_already_restored: false,
        },
    )
    .expect("rewind turn2");

    assert_eq!(
        db.chat_session_model(&workspace, &turn1.session_id)
            .expect("model after rewind"),
        Some(model_b.clone()),
        "回退后必须回滚到最后一条存活切换的目标模型"
    );

    // 没有切换记录时回落到最后一条存活 assistant 消息的模型。
    let turn3 = db
        .begin_turn(&workspace, None, "plain 1", &model_a)
        .expect("turn3");
    let turn4 = db
        .begin_turn(&workspace, Some(&turn3.session_id), "plain 2", &model_b)
        .expect("turn4");
    assert_eq!(
        db.chat_session_model(&workspace, &turn3.session_id)
            .expect("model before plain rewind"),
        Some(model_b.clone())
    );
    db.begin_operation(
        &workspace,
        "op-rewind-plain",
        &turn3.session_id,
        &turn4.user_message_id,
        turn4.revision,
        "delete_only",
        "plain 2",
    )
    .expect("begin_operation plain");
    db.commit_rewind(
        &workspace,
        &RewindCommit {
            operation_id: "op-rewind-plain".into(),
            session_id: turn3.session_id.clone(),
            target_user_message_id: turn4.user_message_id,
            expected_revision: turn4.revision,
            delete_conversation: true,
            revert_files: false,
            kind: "delete_only".into(),
            restored_file_count: 0,
            files_already_restored: false,
        },
    )
    .expect("rewind plain");

    assert_eq!(
        db.chat_session_model(&workspace, &turn3.session_id)
            .expect("model after plain rewind"),
        Some(model_a),
        "无切换记录时回落到最后一条存活 assistant 消息的模型"
    );
}

#[test]
fn v21_upgrade_creates_agent_model_switch_table_and_cascades() {
    let (db, workspace) = open_test_db("v22-upgrade");
    let model_a = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: None,
    };
    let model_b = ModelSnapshot {
        provider: "9router".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("max".into()),
    };
    let model_c = ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    let turn = db
        .begin_turn(&workspace, None, "hello", &model_a)
        .expect("turn");
    let db_path = workspace.parent().expect("root").join("lx.db");

    // 模拟 v21 库：v22 表尚不存在。
    db.connection()
        .execute_batch("DROP TABLE agent_model_switch; PRAGMA user_version = 21;")
        .expect("downgrade to v21");
    drop(db);

    let database = Database::open(&db_path).expect("reopen v21");
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, crate::db::SCHEMA_VERSION_FOR_TESTS);
    let created: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_model_switch'",
            [],
            |row| row.get(0),
        )
        .expect("table lookup");
    assert_eq!(created, 1, "v21 -> v22 迁移必须补建 agent_model_switch");

    // 级联删除：会话删除时切换记录随之清理。
    let switch = database
        .record_model_switch(
            &workspace,
            &ModelSwitchCommit {
                session_id: turn.session_id.clone(),
                model: model_b,
                from_label: Some("Claude".into()),
                to_label: "DeepSeek".into(),
                updated_sources: vec!["core/model".into()],
                injected_prompt: "prompt".into(),
                cwd: None,
                to_identity: identity(&model_c, "GPT-5"),
            },
        )
        .expect("record switch")
        .expect("created");
    assert_eq!(switch.to_provider, "9router");
    database
        .delete_chat_session(&workspace, &turn.session_id)
        .expect("delete session");
    let remaining: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM agent_model_switch WHERE session_id = ?1",
            rusqlite::params![turn.session_id],
            |row| row.get(0),
        )
        .expect("count switches");
    assert_eq!(remaining, 0, "删除会话必须级联删除切换记录");
}

#[test]
fn begin_turn_with_context_writes_anchored_net_change_and_ignores_synthetic_baseline() {
    let (database, workspace) = open_test_db("anchored-tx");
    let model_a_low = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: Some("low".into()),
    };
    let model_b_high = ModelSnapshot {
        provider: "9router".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("high".into()),
    };
    let model_b_max = ModelSnapshot {
        provider: "9router".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("max".into()),
    };
    let mut names = std::collections::HashMap::new();
    names.insert(
        ("anthropic".into(), "claude-sonnet-4".into()),
        "Claude Sonnet 4".into(),
    );
    names.insert(
        ("9router".into(), "deepseek-v4.1-flash".into()),
        "DeepSeek V4.1 Flash".into(),
    );

    // 1. 首条真人提示词：仅建立基线 A/low，不生成切换记录（M01）。
    let id_a = identity(&model_a_low, "Claude Sonnet 4");
    let t1 = database
        .begin_turn_with_context(
            &workspace,
            None,
            "first question",
            &[],
            &model_a_low,
            "native",
            &crate::db::chat::BeginTurnContext {
                is_prompt_turn: true,
                cd_project_cwd: Some(Path::new("/repo/linked")),
                to_identity: Some(&id_a),
                instruction_sources: &[],
                model_display_names: &names,
            },
        )
        .expect("turn 1");
    assert!(t1.model_switch.is_none());
    assert_eq!(t1.user_sequence, 0);
    assert_eq!(t1.assistant_sequence, 1);
    assert_eq!(
        database
            .session_cd_project_cwd(&workspace, &t1.session_id)
            .expect("cd_project_cwd"),
        Some(std::path::PathBuf::from("/repo/linked"))
    );

    // 2. 合成后台轮使用 B/high（is_prompt_turn = false）：不生成卡，也不消费基线 A/low（M07）。
    let id_b_high = identity(&model_b_high, "DeepSeek V4.1 Flash");
    let t_synth = database
        .begin_turn_with_context(
            &workspace,
            Some(&t1.session_id),
            "background report",
            &[],
            &model_b_high,
            "native",
            &crate::db::chat::BeginTurnContext {
                is_prompt_turn: false,
                cd_project_cwd: None,
                to_identity: Some(&id_b_high),
                instruction_sources: &[],
                model_display_names: &names,
            },
        )
        .expect("synthetic turn");
    assert!(t_synth.model_switch.is_none());

    // 3. 下一条真人提示词使用 B/high：基线仍是 A/low，原子写入 N+2 且 after_user_sequence = N（M03/M07）。
    let t2 = database
        .begin_turn_with_context(
            &workspace,
            Some(&t1.session_id),
            "second question",
            &[],
            &model_b_high,
            "native",
            &crate::db::chat::BeginTurnContext {
                is_prompt_turn: true,
                cd_project_cwd: None,
                to_identity: Some(&id_b_high),
                instruction_sources: &["AGENTS.md".into()],
                model_display_names: &names,
            },
        )
        .expect("turn 2");
    let sw = t2.model_switch.as_ref().expect("anchored switch created");
    assert_eq!(sw.after_user_sequence, Some(t2.user_sequence));
    assert_eq!(sw.sequence, t2.user_sequence + 2);
    assert_eq!(sw.from_provider.as_deref(), Some("anthropic"));
    assert_eq!(sw.from_model.as_deref(), Some("claude-sonnet-4"));
    assert_eq!(sw.from_variant.as_deref(), Some("low"));
    assert_eq!(sw.to_provider, "9router");
    assert_eq!(sw.to_model, "deepseek-v4.1-flash");
    assert_eq!(sw.to_variant.as_deref(), Some("high"));
    assert!(sw.injected_prompt.contains("Claude Sonnet 4 (low)"));
    assert!(sw.injected_prompt.contains("DeepSeek V4.1 Flash (high)"));
    assert!(
        sw.injected_prompt
            .contains("Active instruction files: AGENTS.md")
    );

    // 4. 仅变更思考等级（B/high -> B/max）：使用 Reasoning effort changed 文案（M04）。
    let id_b_max = identity(&model_b_max, "DeepSeek V4.1 Flash");
    let t3 = database
        .begin_turn_with_context(
            &workspace,
            Some(&t1.session_id),
            "third question",
            &[],
            &model_b_max,
            "native",
            &crate::db::chat::BeginTurnContext {
                is_prompt_turn: true,
                cd_project_cwd: None,
                to_identity: Some(&id_b_max),
                instruction_sources: &[],
                model_display_names: &names,
            },
        )
        .expect("turn 3");
    assert_eq!(
        t3.user_sequence,
        sw.sequence + 1,
        "后续物理序号紧跟 N+2 之后的 N+3"
    );
    let sw2 = t3.model_switch.as_ref().expect("variant-only switch");
    assert_eq!(sw2.after_user_sequence, Some(t3.user_sequence));
    assert!(
        sw2.injected_prompt
            .contains("Reasoning effort changed from high to max."),
        "仅思考等级变化不应误称模型切换: {}",
        sw2.injected_prompt
    );

    // 5. 同配置再发一条真人提示词：无新切换记录（M04）。
    let t4 = database
        .begin_turn_with_context(
            &workspace,
            Some(&t1.session_id),
            "fourth question",
            &[],
            &model_b_max,
            "native",
            &crate::db::chat::BeginTurnContext {
                is_prompt_turn: true,
                cd_project_cwd: None,
                to_identity: Some(&id_b_max),
                instruction_sources: &[],
                model_display_names: &names,
            },
        )
        .expect("turn 4");
    assert!(t4.model_switch.is_none());
}

#[test]
fn fork_preserves_is_prompt_turn_for_synthetic_turns() {
    let (db, workspace) = open_test_db("fork-preserves-is-prompt-turn");
    let model_a = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: Some("low".into()),
    };
    let model_b = ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: Some("high".into()),
    };
    let mut names = std::collections::HashMap::new();
    names.insert(
        ("anthropic".into(), "claude-sonnet-4".into()),
        "Claude Sonnet 4".into(),
    );
    names.insert(("openai".into(), "gpt-5".into()), "GPT-5".into());

    let id_a = identity(&model_a, "Claude Sonnet 4");
    let id_b = identity(&model_b, "GPT-5");

    // 1. 首条真人提示词建立基线 A/low。
    let t1 = db
        .begin_turn_with_context(
            &workspace,
            None,
            "first real prompt",
            &[],
            &model_a,
            "native",
            &crate::db::chat::BeginTurnContext {
                is_prompt_turn: true,
                cd_project_cwd: Some(Path::new("/repo")),
                to_identity: Some(&id_a),
                instruction_sources: &[],
                model_display_names: &names,
            },
        )
        .expect("turn 1");
    db.finish(
        &workspace,
        &t1.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("end_turn".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish t1");

    // 2. 合成非真人轮（is_prompt_turn = false，无 subagent_report_json）使用 B/high。
    let t_synth = db
        .begin_turn_with_context(
            &workspace,
            Some(&t1.session_id),
            "synthetic follow-up",
            &[],
            &model_b,
            "native",
            &crate::db::chat::BeginTurnContext {
                is_prompt_turn: false,
                cd_project_cwd: None,
                to_identity: Some(&id_b),
                instruction_sources: &[],
                model_display_names: &names,
            },
        )
        .expect("synthetic turn");
    assert!(t_synth.model_switch.is_none());
    db.finish(
        &workspace,
        &t_synth.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("end_turn".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish t_synth");

    // 3. 分叉整个会话：若 fork 丢失 is_prompt_turn，合成轮在旧库兜底查询中会被误当作基线 B/high。
    let forked = db
        .fork_chat_session(&workspace, &t1.session_id, None)
        .expect("fork session");

    // 4. 在分叉会话以 B/high 发送真人提示词：基线仍必须是 A/low，必须生成 A/low -> B/high 切换卡。
    let t_after_fork = db
        .begin_turn_with_context(
            &workspace,
            Some(&forked.session_id),
            "prompt after fork",
            &[],
            &model_b,
            "native",
            &crate::db::chat::BeginTurnContext {
                is_prompt_turn: true,
                cd_project_cwd: None,
                to_identity: Some(&id_b),
                instruction_sources: &[],
                model_display_names: &names,
            },
        )
        .expect("turn after fork");
    let sw = t_after_fork
        .model_switch
        .as_ref()
        .expect("forked session must preserve is_prompt_turn=0 and emit A->B switch");
    assert_eq!(sw.from_provider.as_deref(), Some("anthropic"));
    assert_eq!(sw.from_model.as_deref(), Some("claude-sonnet-4"));
    assert_eq!(sw.to_provider, "openai");
    assert_eq!(sw.to_model, "gpt-5");
}

#[test]
fn take_back_unanswered_turn_deletes_own_anchored_model_switch() {
    let (db, workspace) = open_test_db("take-back-anchored-model-switch");
    let model_a = ModelSnapshot {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        variant: Some("low".into()),
    };
    let model_b = ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: Some("high".into()),
    };
    let mut names = std::collections::HashMap::new();
    names.insert(
        ("anthropic".into(), "claude-sonnet-4".into()),
        "Claude Sonnet 4".into(),
    );
    names.insert(("openai".into(), "gpt-5".into()), "GPT-5".into());
    let id_a = identity(&model_a, "Claude Sonnet 4");
    let id_b = identity(&model_b, "GPT-5");

    let t1 = db
        .begin_turn_with_context(
            &workspace,
            None,
            "turn 1",
            &[],
            &model_a,
            "native",
            &crate::db::chat::BeginTurnContext {
                is_prompt_turn: true,
                cd_project_cwd: Some(Path::new("/repo")),
                to_identity: Some(&id_a),
                instruction_sources: &[],
                model_display_names: &names,
            },
        )
        .expect("turn 1");
    db.finish(
        &workspace,
        &t1.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("end_turn".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish t1");

    // 第 2 轮切换为 B/high（在开轮事务中写入锚定在 t2.user_sequence 的 model_switch），尚未作答即中断。
    let t2 = db
        .begin_turn_with_context(
            &workspace,
            Some(&t1.session_id),
            "interrupted draft",
            &[],
            &model_b,
            "native",
            &crate::db::chat::BeginTurnContext {
                is_prompt_turn: true,
                cd_project_cwd: None,
                to_identity: Some(&id_b),
                instruction_sources: &[],
                model_display_names: &names,
            },
        )
        .expect("turn 2");
    assert!(t2.model_switch.is_some());
    db.finish(
        &workspace,
        &t2.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Interrupted,
        crate::db::chat::Usage::default(),
    )
    .expect("cancel t2");

    let taken = db
        .take_back_unanswered_turn(
            &workspace,
            &crate::db::chat::TakeBackUnansweredTurn {
                session_id: t1.session_id.clone(),
                user_message_id: t2.user_message_id.clone(),
                assistant_message_id: t2.assistant_message_id.clone(),
                expected_revision: t2.revision,
            },
        )
        .expect("unanswered turn with own anchored model switch must be take-backable");
    assert_eq!(taken.user_text, "interrupted draft");
    assert!(
        db.model_switches(&workspace, &t1.session_id)
            .expect("switches after take-back")
            .is_empty(),
        "取回未答末轮必须原子删除其从属的锚定 model_switch"
    );
}

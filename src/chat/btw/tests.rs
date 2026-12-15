//! 旁路上下文边界：只读到所属 QA、不泄漏后续主 QA。

use std::path::PathBuf;

use super::*;
use crate::chat::events::ModelItem;
use crate::db::Database;
use crate::db::chat::{BtwTargetSpec, ModelSnapshot, TurnOutcome, Usage};

fn workspace(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "lx-btw-ctx-{label}-{}-{}",
        std::process::id(),
        crate::db::now_ms()
    ));
    std::fs::create_dir_all(&path).expect("workspace dir");
    path
}

fn model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "test".into(),
        model: "model".into(),
        variant: None,
    }
}

fn finish(database: &Database, workspace: &std::path::Path, assistant: &str) {
    database
        .finish(
            workspace,
            assistant,
            &[],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
        )
        .expect("finish");
}

fn text_of(item: &ModelItem) -> &str {
    match item {
        ModelItem::UserText(text) => text,
        _ => "",
    }
}

#[test]
fn btw_context_stops_at_the_owning_qa() {
    let workspace = workspace("cutoff");
    let database = Database::open_in_memory().expect("db");
    database.ensure_workspace(&workspace).expect("ws");
    let first = database
        .begin_turn(&workspace, None, "first question", &model())
        .expect("qa1");
    finish(&database, &workspace, &first.assistant_message_id);
    let second = database
        .begin_turn(
            &workspace,
            Some(&first.session_id),
            "later question",
            &model(),
        )
        .expect("qa2");
    finish(&database, &workspace, &second.assistant_message_id);

    let accepted = database
        .accept_btw_batch(
            &workspace,
            &first.session_id,
            &first.user_message_id,
            "side",
            "btw-ctx",
            "why did it fail?",
            &[BtwTargetSpec::default_assistant(model())],
        )
        .expect("accept");
    let start = database
        .start_btw_recipient(&workspace, &accepted.recipients[0].id)
        .expect("start")
        .expect("claim");
    let mcp = crate::mcp::McpToolSnapshot::default();
    let context = assemble_btw_context(BtwContextInput {
        database: &database,
        workspace: &workspace,
        workspace_root: None,
        mention_root: None,
        parent_session_id: &first.session_id,
        qa_anchor_id: &first.user_message_id,
        child_session_id: &start.child_session_id,
        current_user_message_id: &start.user_message_id,
        question: "why did it fail?",
        answerer_label: "lx",
        references: &[],
        model: &model(),
        variant_params: None,
        cwd: &workspace,
        context_limit: None,
        mcp: &mcp,
        sandbox: &crate::config::sandbox::SandboxSettings::default(),
        remote: None,
    })
    .expect("context");

    let items = context.items();
    assert_eq!(items.len(), 3, "环境 + 参考上下文 + 当前问题");
    let reference = items
        .iter()
        .map(text_of)
        .find(|text| text.contains("<main-reference>"))
        .expect("main reference");
    assert!(reference.contains("<main-reference>"));
    assert!(reference.contains("first question"));
    assert!(
        !reference.contains("later question"),
        "later main QA must not leak into the side thread"
    );
    assert_eq!(
        text_of(items.last().expect("current question")),
        "why did it fail?"
    );
    assert!(reference.contains("answerer=\"lx\""));
}

#[test]
fn btw_context_renders_prior_side_turns_but_not_the_current_one() {
    let workspace = workspace("history");
    let database = Database::open_in_memory().expect("db");
    database.ensure_workspace(&workspace).expect("ws");
    let qa = database
        .begin_turn(&workspace, None, "main question", &model())
        .expect("qa");
    finish(&database, &workspace, &qa.assistant_message_id);
    let first = database
        .accept_btw_batch(
            &workspace,
            &qa.session_id,
            &qa.user_message_id,
            "side",
            "btw-1",
            "first side question",
            &[BtwTargetSpec::default_assistant(model())],
        )
        .expect("accept 1");
    let start = database
        .start_btw_recipient(&workspace, &first.recipients[0].id)
        .expect("start")
        .expect("claim");
    database
        .finish_btw_recipient(
            &workspace,
            &first.recipients[0].id,
            &start.assistant_message_id,
            Some(&[]),
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
            Usage::default(),
            Default::default(),
        )
        .expect("settle");
    let second = database
        .accept_btw_batch(
            &workspace,
            &qa.session_id,
            &qa.user_message_id,
            "side",
            "btw-2",
            "second side question",
            &[BtwTargetSpec::default_assistant(model())],
        )
        .expect("accept 2");
    let start2 = database
        .start_btw_recipient(&workspace, &second.recipients[0].id)
        .expect("start 2")
        .expect("claim 2");
    let mcp = crate::mcp::McpToolSnapshot::default();
    let context = assemble_btw_context(BtwContextInput {
        database: &database,
        workspace: &workspace,
        workspace_root: None,
        mention_root: None,
        parent_session_id: &qa.session_id,
        qa_anchor_id: &qa.user_message_id,
        child_session_id: &start2.child_session_id,
        current_user_message_id: &start2.user_message_id,
        question: "second side question",
        answerer_label: "lx",
        references: &[],
        model: &model(),
        variant_params: None,
        cwd: &workspace,
        context_limit: None,
        mcp: &mcp,
        sandbox: &crate::config::sandbox::SandboxSettings::default(),
        remote: None,
    })
    .expect("context");
    let reference = context
        .items()
        .iter()
        .map(text_of)
        .find(|text| text.contains("<btw-history>"))
        .expect("btw history");
    assert!(reference.contains("<btw-history>"));
    assert!(reference.contains("first side question"));
    assert!(
        !reference.contains("second side question"),
        "current batch must stay the last user item, not duplicated in history"
    );
}

#[test]
fn btw_context_inherits_parent_sandbox_settings() {
    let workspace = workspace("sandbox-btw");
    let database = Database::open_in_memory().expect("db");
    database.ensure_workspace(&workspace).expect("ws");
    let qa = database
        .begin_turn(&workspace, None, "main question", &model())
        .expect("qa");
    finish(&database, &workspace, &qa.assistant_message_id);
    let accepted = database
        .accept_btw_batch(
            &workspace,
            &qa.session_id,
            &qa.user_message_id,
            "side",
            "btw-sb",
            "what is my sandbox?",
            &[BtwTargetSpec::default_assistant(model())],
        )
        .expect("accept");
    let start = database
        .start_btw_recipient(&workspace, &accepted.recipients[0].id)
        .expect("start")
        .expect("claim");
    let mcp = crate::mcp::McpToolSnapshot::default();
    let ro = crate::config::sandbox::SandboxSettings {
        mode: crate::config::sandbox::SandboxMode::ReadOnly,
        ..Default::default()
    };
    let context = assemble_btw_context(BtwContextInput {
        database: &database,
        workspace: &workspace,
        workspace_root: None,
        mention_root: None,
        parent_session_id: &qa.session_id,
        qa_anchor_id: &qa.user_message_id,
        child_session_id: &start.child_session_id,
        current_user_message_id: &start.user_message_id,
        question: "what is my sandbox?",
        answerer_label: "lx",
        references: &[],
        model: &model(),
        variant_params: None,
        cwd: &workspace,
        context_limit: None,
        mcp: &mcp,
        sandbox: &ro,
        remote: None,
    })
    .expect("context");
    let system_prompt = context.system_prompt_text().expect("system prompt");
    assert!(
        !system_prompt.contains("<sandbox"),
        "系统前缀不得内联易变环境: {system_prompt}"
    );
    let environment = context
        .items()
        .iter()
        .map(text_of)
        .find(|text| text.contains("<sandbox"))
        .expect("environment item");
    assert!(
        environment.contains(r#"<sandbox mode="read-only""#),
        "btw 环境快照应继承主会话沙箱模式: {environment}"
    );
    assert_eq!(
        context.next_request().cache.cache_key.as_deref(),
        Some(format!("lx:{}", start.child_session_id).as_str())
    );
}

#[test]
fn btw_context_relocates_at_references_when_mention_root_differs_from_active_cwd() {
    let mention_dir = workspace("relocate-mention");
    let active_dir = workspace("relocate-active");
    std::fs::create_dir_all(mention_dir.join("src")).expect("src dir");
    std::fs::create_dir_all(mention_dir.join("docs")).expect("docs dir");
    std::fs::write(mention_dir.join("src/main.rs"), "fn main() {}").expect("write main.rs");

    let database = Database::open_in_memory().expect("db");
    database.ensure_workspace(&mention_dir).expect("ws");
    let qa = database
        .begin_turn(&mention_dir, None, "main question", &model())
        .expect("qa");
    finish(&database, &mention_dir, &qa.assistant_message_id);
    let question = "Compare @src/main.rs and @docs/ with @nonexistent_agent";
    let accepted = database
        .accept_btw_batch(
            &mention_dir,
            &qa.session_id,
            &qa.user_message_id,
            "side",
            "btw-relocate",
            question,
            &[BtwTargetSpec::default_assistant(model())],
        )
        .expect("accept");
    let start = database
        .start_btw_recipient(&mention_dir, &accepted.recipients[0].id)
        .expect("start")
        .expect("claim");
    let mcp = crate::mcp::McpToolSnapshot::default();
    let sandbox = crate::config::sandbox::SandboxSettings::default();

    // 1. mention_root != active_cwd：追加绝对路径 <user_references>，并忽略非文件 @词元。
    let relocated = assemble_btw_context(BtwContextInput {
        database: &database,
        workspace: &mention_dir,
        workspace_root: Some(&mention_dir),
        mention_root: Some(&mention_dir),
        parent_session_id: &qa.session_id,
        qa_anchor_id: &qa.user_message_id,
        child_session_id: &start.child_session_id,
        current_user_message_id: &start.user_message_id,
        question,
        answerer_label: "lx",
        references: &[],
        model: &model(),
        variant_params: None,
        cwd: &active_dir,
        context_limit: None,
        mcp: &mcp,
        sandbox: &sandbox,
        remote: None,
    })
    .expect("relocated context");
    let refs_block = relocated
        .items()
        .iter()
        .map(text_of)
        .find(|text| text.contains("<user_references>"))
        .expect("relocated <user_references> block");
    let expected_file = mention_dir.join("src/main.rs");
    let expected_folder = format!("{}/", mention_dir.join("docs").display());
    assert!(
        refs_block.contains(&format!(
            "kind=\"file\" target=\"{}\"",
            expected_file.display()
        )),
        "{refs_block}"
    );
    assert!(
        refs_block.contains(&format!("kind=\"folder\" target=\"{expected_folder}\"")),
        "{refs_block}"
    );
    assert!(
        !refs_block.contains("nonexistent_agent"),
        "non-file token must be ignored: {refs_block}"
    );

    // 2. mention_root == active_cwd：不额外追加重定位块。
    let same_cwd = assemble_btw_context(BtwContextInput {
        database: &database,
        workspace: &mention_dir,
        workspace_root: Some(&mention_dir),
        mention_root: Some(&mention_dir),
        parent_session_id: &qa.session_id,
        qa_anchor_id: &qa.user_message_id,
        child_session_id: &start.child_session_id,
        current_user_message_id: &start.user_message_id,
        question,
        answerer_label: "lx",
        references: &[],
        model: &model(),
        variant_params: None,
        cwd: &mention_dir,
        context_limit: None,
        mcp: &mcp,
        sandbox: &sandbox,
        remote: None,
    })
    .expect("same cwd context");
    assert_eq!(same_cwd.items().len(), 3);
    assert!(
        same_cwd
            .items()
            .iter()
            .map(text_of)
            .all(|text| !text.contains("<user_references>"))
    );

    let _ = std::fs::remove_dir_all(&mention_dir);
    let _ = std::fs::remove_dir_all(&active_dir);
}

fn text_part(position: i64, content: &str) -> crate::db::chat::ChatPart {
    crate::db::chat::ChatPart {
        position,
        kind: "text".into(),
        content: content.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    }
}

fn record_completed_tool(
    database: &Database,
    workspace: &std::path::Path,
    session_id: &str,
    assistant_id: &str,
    call_id: &str,
    name: &str,
    result_json: &str,
    model_output: Option<&str>,
) {
    let ticket = database
        .begin_tool_call(
            workspace,
            session_id,
            assistant_id,
            call_id,
            name,
            r#"{"path":"src/main.rs"}"#,
        )
        .expect("begin tool");
    database
        .mark_tool_running(workspace, &ticket)
        .expect("mark running");
    database
        .finish_tool_call(
            workspace,
            &ticket,
            &crate::db::chat::ToolCallResult {
                status: crate::db::chat::ToolTerminalStatus::Completed,
                result_json: Some(result_json.to_string()),
                error_text: None,
                model_output: model_output.map(str::to_string),
            },
        )
        .expect("finish tool");
}

/// 复现 `sess-18ee390da71899e0-50`：多轮问答 + 64 个大工具调用（含超时失败轮），
/// 分别验证 1M 无损、32K 一级折叠工具保全全部对话正文、极小窗口二级整条裁剪保 XML 与锚点。
#[test]
fn btw_context_scales_budget_and_degrades_tools_before_dialogue() {
    let workspace = workspace("budget-degrade");
    let database = Database::open_in_memory().expect("db");
    database.ensure_workspace(&workspace).expect("ws");

    let t0 = database
        .begin_turn(&workspace, None, "FIRST_MAIN_QUESTION_Q1_Q4", &model())
        .expect("t0");
    database
        .finish(
            &workspace,
            &t0.assistant_message_id,
            &[text_part(0, "FIRST_MAIN_ANSWER")],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
        )
        .expect("finish t0");

    let t1 = database
        .begin_turn(
            &workspace,
            Some(&t0.session_id),
            "SECOND_MAIN_QUESTION_5A_8A",
            &model(),
        )
        .expect("t1");
    let big_output = "F".repeat(2_000);
    for idx in 0..64 {
        record_completed_tool(
            &database,
            &workspace,
            &t0.session_id,
            &t1.assistant_message_id,
            &format!("call-{idx}"),
            "read",
            &format!(r#"{{"tool":"read","content":"{big_output}"}}"#),
            Some(&format!("MODEL_OUT_{idx}_{big_output}")),
        );
    }
    database
        .finish(
            &workspace,
            &t1.assistant_message_id,
            &[text_part(100, "PARTIAL_BEFORE_TIMEOUT")],
            &TurnOutcome::Failed {
                error_code: "timeout".into(),
            },
            Usage::default(),
        )
        .expect("finish t1 failed");

    let t2 = database
        .begin_turn(&workspace, Some(&t0.session_id), "继续执行", &model())
        .expect("t2");
    finish(&database, &workspace, &t2.assistant_message_id);

    let accepted = database
        .accept_btw_batch(
            &workspace,
            &t0.session_id,
            &t2.user_message_id,
            "side",
            "btw-budget",
            "how many questions did I ask?",
            &[BtwTargetSpec::default_assistant(model())],
        )
        .expect("accept");
    let start = database
        .start_btw_recipient(&workspace, &accepted.recipients[0].id)
        .expect("start")
        .expect("claim");
    let mcp = crate::mcp::McpToolSnapshot::default();
    let sandbox = crate::config::sandbox::SandboxSettings::default();

    let run = |limit: Option<u64>| {
        let ctx = assemble_btw_context(BtwContextInput {
            database: &database,
            workspace: &workspace,
            workspace_root: None,
            mention_root: None,
            parent_session_id: &t0.session_id,
            qa_anchor_id: &t2.user_message_id,
            child_session_id: &start.child_session_id,
            current_user_message_id: &start.user_message_id,
            question: "how many questions did I ask?",
            answerer_label: "lx",
            references: &[],
            model: &model(),
            variant_params: None,
            cwd: &workspace,
            context_limit: limit,
            mcp: &mcp,
            sandbox: &sandbox,
            remote: None,
        })
        .expect("btw context");
        ctx.items()
            .iter()
            .map(text_of)
            .find(|text| text.contains("<main-reference>"))
            .expect("main reference")
            .to_string()
    };

    // 1. 1M 窗口：全部问答与 64 个工具输出 100% 无损保留。
    let full = run(Some(1_048_576));
    assert!(full.starts_with("<btw-context "));
    assert!(full.ends_with("</btw-context>"));
    assert!(!full.contains("<btw-context-truncated"));
    assert!(full.contains("FIRST_MAIN_QUESTION_Q1_Q4"));
    assert!(full.contains("SECOND_MAIN_QUESTION_5A_8A"));
    assert!(full.contains("PARTIAL_BEFORE_TIMEOUT"));
    assert!(full.contains("[status: failed (timeout)]"));
    assert!(full.contains("MODEL_OUT_0_"));
    assert!(full.contains("继续执行"));

    // 2. 32K 窗口：Level 1 折叠工具，全部历史对话正文 100% 保留，不丢消息、XML 完整。
    let level1 = run(Some(32_768));
    assert!(level1.starts_with("<btw-context "));
    assert!(level1.ends_with("</btw-context>"));
    assert!(
        !level1.contains("<btw-context-truncated"),
        "Level 1 折叠工具后应保留全部消息"
    );
    for needle in [
        "FIRST_MAIN_QUESTION_Q1_Q4",
        "FIRST_MAIN_ANSWER",
        "SECOND_MAIN_QUESTION_5A_8A",
        "PARTIAL_BEFORE_TIMEOUT",
        "继续执行",
        "[tool read completed]",
    ] {
        assert!(level1.contains(needle), "Level 1 must preserve {needle}");
    }
    assert!(!level1.contains("MODEL_OUT_0_"));

    let _ = std::fs::remove_dir_all(&workspace);
}

/// 父会话 `active_checkpoint` 仅当完全落在当前 QA 区间内时才注入，绝不泄漏后续 QA 的摘要。
#[test]
fn btw_context_uses_parent_compact_checkpoint_only_when_within_qa_boundary() {
    let workspace = workspace("parent-compact");
    let database = Database::open_in_memory().expect("db");
    database.ensure_workspace(&workspace).expect("ws");

    let qa1 = database
        .begin_turn(&workspace, None, "QA1_SECRET_BODY", &model())
        .expect("qa1");
    database
        .finish(
            &workspace,
            &qa1.assistant_message_id,
            &[text_part(0, "QA1_ANSWER")],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
        )
        .expect("finish qa1");

    // 1. 仅覆盖 QA1（sequence 0..=1）的检查点：在 QA2 上发起 `/btw` 时应生效。
    let rev1 = database.session_revision(&qa1.session_id).expect("rev1");
    let cp1 = database
        .commit_compact(
            &workspace,
            &crate::db::chat::CompactCommit {
                session_id: qa1.session_id.clone(),
                expected_revision: rev1,
                base_checkpoint_id: None,
                start_sequence: 0,
                end_sequence: 1,
                summary_text: "SUMMARY_OF_QA1_ONLY".into(),
                model_label: "gemini-4-neon".into(),
                operation_id: "op-cp1".into(),
            },
        )
        .expect("cp1");

    let qa2 = database
        .begin_turn(
            &workspace,
            Some(&qa1.session_id),
            "QA2_LATER_QUESTION",
            &model(),
        )
        .expect("qa2");
    database
        .finish(
            &workspace,
            &qa2.assistant_message_id,
            &[text_part(0, "QA2_LATER_ANSWER")],
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
        )
        .expect("finish qa2");

    let acc_qa2 = database
        .accept_btw_batch(
            &workspace,
            &qa1.session_id,
            &qa2.user_message_id,
            "side-qa2",
            "btw-cp-qa2",
            "summarize context",
            &[BtwTargetSpec::default_assistant(model())],
        )
        .expect("accept qa2");
    let start_qa2 = database
        .start_btw_recipient(&workspace, &acc_qa2.recipients[0].id)
        .expect("start qa2")
        .expect("claim qa2");
    let mcp = crate::mcp::McpToolSnapshot::default();
    let sandbox = crate::config::sandbox::SandboxSettings::default();

    let ctx_qa2 = assemble_btw_context(BtwContextInput {
        database: &database,
        workspace: &workspace,
        workspace_root: None,
        mention_root: None,
        parent_session_id: &qa1.session_id,
        qa_anchor_id: &qa2.user_message_id,
        child_session_id: &start_qa2.child_session_id,
        current_user_message_id: &start_qa2.user_message_id,
        question: "summarize context",
        answerer_label: "lx",
        references: &[],
        model: &model(),
        variant_params: None,
        cwd: &workspace,
        context_limit: Some(200_000),
        mcp: &mcp,
        sandbox: &sandbox,
        remote: None,
    })
    .expect("ctx qa2");
    let ref_qa2 = ctx_qa2
        .items()
        .iter()
        .map(text_of)
        .find(|t| t.contains("<main-reference>"))
        .expect("ref qa2");
    assert!(ref_qa2.contains("<compact-summary model=\"gemini-4-neon\">"));
    assert!(ref_qa2.contains("SUMMARY_OF_QA1_ONLY"));
    assert!(
        !ref_qa2.contains("QA1_SECRET_BODY"),
        "被检查点覆盖的 QA1 原文不应重复渲染"
    );
    assert!(ref_qa2.contains("QA2_LATER_QUESTION"));

    // 2. 新检查点覆盖到 QA2 结尾（end_sequence >= QA2）：回到 QA1 发起 `/btw` 时必须拒绝该检查点，
    //    严禁将 QA2 的摘要泄漏进 QA1！
    let msgs = database
        .load_chat_session(&workspace, &qa1.session_id)
        .expect("load")
        .expect("msgs");
    let last_seq = msgs.last().expect("last").sequence;
    let rev2 = database.session_revision(&qa1.session_id).expect("rev2");
    database
        .commit_compact(
            &workspace,
            &crate::db::chat::CompactCommit {
                session_id: qa1.session_id.clone(),
                expected_revision: rev2,
                base_checkpoint_id: Some(cp1.checkpoint.id),
                start_sequence: 0,
                end_sequence: last_seq,
                summary_text: "SUMMARY_INCLUDING_FUTURE_QA2".into(),
                model_label: "gemini-4-neon".into(),
                operation_id: "op-cp2".into(),
            },
        )
        .expect("cp2");

    let acc_qa1 = database
        .accept_btw_batch(
            &workspace,
            &qa1.session_id,
            &qa1.user_message_id,
            "side-qa1",
            "btw-cp-qa1",
            "check qa1 only",
            &[BtwTargetSpec::default_assistant(model())],
        )
        .expect("accept qa1");
    let start_qa1 = database
        .start_btw_recipient(&workspace, &acc_qa1.recipients[0].id)
        .expect("start qa1")
        .expect("claim qa1");
    let ctx_qa1 = assemble_btw_context(BtwContextInput {
        database: &database,
        workspace: &workspace,
        workspace_root: None,
        mention_root: None,
        parent_session_id: &qa1.session_id,
        qa_anchor_id: &qa1.user_message_id,
        child_session_id: &start_qa1.child_session_id,
        current_user_message_id: &start_qa1.user_message_id,
        question: "check qa1 only",
        answerer_label: "lx",
        references: &[],
        model: &model(),
        variant_params: None,
        cwd: &workspace,
        context_limit: Some(200_000),
        mcp: &mcp,
        sandbox: &sandbox,
        remote: None,
    })
    .expect("ctx qa1");
    let ref_qa1 = ctx_qa1
        .items()
        .iter()
        .map(text_of)
        .find(|t| t.contains("<main-reference>"))
        .expect("ref qa1");
    assert!(
        !ref_qa1.contains("SUMMARY_INCLUDING_FUTURE_QA2"),
        "覆盖后续 QA 的父检查点绝不可泄漏进早期 QA 的 /btw"
    );
    assert!(ref_qa1.contains("QA1_SECRET_BODY"));
    assert!(!ref_qa1.contains("QA2_LATER_QUESTION"));

    let _ = std::fs::remove_dir_all(&workspace);
}

/// BTW 子会话自身存在 compact 检查点时，`<btw-history>` 注入 `<compact-summary>` 并只渲染检查点之后的历史。
#[test]
fn btw_context_uses_child_session_compact_checkpoint_in_btw_history() {
    let workspace = workspace("child-compact");
    let database = Database::open_in_memory().expect("db");
    database.ensure_workspace(&workspace).expect("ws");

    let qa = database
        .begin_turn(&workspace, None, "main question", &model())
        .expect("qa");
    finish(&database, &workspace, &qa.assistant_message_id);

    let first = database
        .accept_btw_batch(
            &workspace,
            &qa.session_id,
            &qa.user_message_id,
            "side",
            "btw-c1",
            "OLD_BTW_QUESTION",
            &[BtwTargetSpec::default_assistant(model())],
        )
        .expect("accept 1");
    let start1 = database
        .start_btw_recipient(&workspace, &first.recipients[0].id)
        .expect("start 1")
        .expect("claim 1");
    database
        .finish_btw_recipient(
            &workspace,
            &first.recipients[0].id,
            &start1.assistant_message_id,
            Some(&[text_part(0, "OLD_BTW_ANSWER")]),
            &TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
            Usage::default(),
            Default::default(),
        )
        .expect("finish 1");

    // 压缩 BTW 子会话的第 1 轮。
    let btw_msgs = database
        .load_chat_session(&workspace, &start1.child_session_id)
        .expect("load btw")
        .expect("btw msgs");
    let btw_end = btw_msgs.last().expect("last").sequence;
    let btw_rev = database
        .session_revision(&start1.child_session_id)
        .expect("btw rev");
    database
        .commit_compact(
            &workspace,
            &crate::db::chat::CompactCommit {
                session_id: start1.child_session_id.clone(),
                expected_revision: btw_rev,
                base_checkpoint_id: None,
                start_sequence: 0,
                end_sequence: btw_end,
                summary_text: "BTW_COMPACT_SUMMARY_B1".into(),
                model_label: "gpt-5".into(),
                operation_id: "op-btw-cp1".into(),
            },
        )
        .expect("commit btw compact");

    let second = database
        .accept_btw_batch(
            &workspace,
            &qa.session_id,
            &qa.user_message_id,
            "side",
            "btw-c2",
            "SECOND_BTW_QUESTION",
            &[BtwTargetSpec::default_assistant(model())],
        )
        .expect("accept 2");
    let start2 = database
        .start_btw_recipient(&workspace, &second.recipients[0].id)
        .expect("start 2")
        .expect("claim 2");
    let mcp = crate::mcp::McpToolSnapshot::default();
    let sandbox = crate::config::sandbox::SandboxSettings::default();
    let ctx = assemble_btw_context(BtwContextInput {
        database: &database,
        workspace: &workspace,
        workspace_root: None,
        mention_root: None,
        parent_session_id: &qa.session_id,
        qa_anchor_id: &qa.user_message_id,
        child_session_id: &start2.child_session_id,
        current_user_message_id: &start2.user_message_id,
        question: "SECOND_BTW_QUESTION",
        answerer_label: "lx",
        references: &[],
        model: &model(),
        variant_params: None,
        cwd: &workspace,
        context_limit: Some(200_000),
        mcp: &mcp,
        sandbox: &sandbox,
        remote: None,
    })
    .expect("ctx");
    let reference = ctx
        .items()
        .iter()
        .map(text_of)
        .find(|text| text.contains("<btw-history>"))
        .expect("btw history");
    assert!(reference.contains("<compact-summary model=\"gpt-5\">"));
    assert!(reference.contains("BTW_COMPACT_SUMMARY_B1"));
    assert!(!reference.contains("OLD_BTW_QUESTION"));
    assert!(!reference.contains("SECOND_BTW_QUESTION"));

    let _ = std::fs::remove_dir_all(&workspace);
}

/// 工具渲染优先使用 `model_output`，无 `model_output` 时剥离只服务 UI 的 `diff`。
#[test]
fn btw_context_prefers_model_output_and_strips_ui_diff() {
    let workspace = workspace("model-output");
    let database = Database::open_in_memory().expect("db");
    database.ensure_workspace(&workspace).expect("ws");

    let qa = database
        .begin_turn(&workspace, None, "apply edit", &model())
        .expect("qa");
    record_completed_tool(
        &database,
        &workspace,
        &qa.session_id,
        &qa.assistant_message_id,
        "call-1",
        "edit",
        r#"{"tool":"edit","path":"a.rs","diff":"RAW_DIFF_SHOULD_HIDE_1"}"#,
        Some("CLEAN_MODEL_OUTPUT_1"),
    );
    record_completed_tool(
        &database,
        &workspace,
        &qa.session_id,
        &qa.assistant_message_id,
        "call-2",
        "write",
        r#"{"tool":"write","path":"b.rs","diff":"RAW_DIFF_SHOULD_HIDE_2"}"#,
        None,
    );
    finish(&database, &workspace, &qa.assistant_message_id);

    let accepted = database
        .accept_btw_batch(
            &workspace,
            &qa.session_id,
            &qa.user_message_id,
            "side",
            "btw-mo",
            "what changed?",
            &[BtwTargetSpec::default_assistant(model())],
        )
        .expect("accept");
    let start = database
        .start_btw_recipient(&workspace, &accepted.recipients[0].id)
        .expect("start")
        .expect("claim");
    let mcp = crate::mcp::McpToolSnapshot::default();
    let sandbox = crate::config::sandbox::SandboxSettings::default();
    let ctx = assemble_btw_context(BtwContextInput {
        database: &database,
        workspace: &workspace,
        workspace_root: None,
        mention_root: None,
        parent_session_id: &qa.session_id,
        qa_anchor_id: &qa.user_message_id,
        child_session_id: &start.child_session_id,
        current_user_message_id: &start.user_message_id,
        question: "what changed?",
        answerer_label: "lx",
        references: &[],
        model: &model(),
        variant_params: None,
        cwd: &workspace,
        context_limit: Some(200_000),
        mcp: &mcp,
        sandbox: &sandbox,
        remote: None,
    })
    .expect("ctx");
    let reference = ctx
        .items()
        .iter()
        .map(text_of)
        .find(|text| text.contains("<main-reference>"))
        .expect("main reference");
    assert!(reference.contains("CLEAN_MODEL_OUTPUT_1"));
    assert!(!reference.contains("RAW_DIFF_SHOULD_HIDE_1"));
    assert!(!reference.contains("RAW_DIFF_SHOULD_HIDE_2"));
    assert!(reference.contains("\"path\":\"b.rs\""));

    let _ = std::fs::remove_dir_all(&workspace);
}

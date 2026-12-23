//! `exec` 运行器端到端测试：脚本化模型流驱动真实数据库、真实工具与真实装配路径。
//!
//! 不触网：模型流由 [`ScriptedFactory`] 回放脚本；其余全部走生产路径。
//! 子 agent 协同场景见 `subagent_tests`。

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::watch;

use super::super::cli::ResumeArgs;
use super::super::runner::ExecStreamFactory;
use super::super::{
    HumanOutputProcessor, JsonlOutputProcessor, RealStreamFactory, resolve_resume_session,
    run_exec_turn,
};
use super::fixtures::{
    ScriptedFactory, Step, TestDir, assemble, assemble_images, image_model_target, manual_turn,
    manual_turn_with, model_target, session_messages, text_step, tool_result_texts, tool_step,
    tool_step_with_text, write_test_png,
};
use crate::chat::agent::EXEC_ASK_UNSUPPORTED_CODE;
use crate::chat::agent_loop::TurnOutcome;
use crate::chat::events::{ModelItem, RequestPurpose, StopReason};
use crate::db::Database;

// ===== 1. 单步纯文本 =====

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn single_text_step_completes_and_writes_the_final_message() {
    let dir = TestDir::new("single-step");
    let db = Database::open_in_memory().expect("in-memory db");
    let config = assemble(&db, &dir, "say hello", None);
    let session_id = config.session_id.clone();
    let assistant_id = config.assistant_id.clone();

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let last_message = dir.join("nested/final.txt");
    let mut processor = HumanOutputProcessor::new(
        &mut stdout,
        &mut stderr,
        false,
        false,
        Some(last_message.clone()),
    );
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(
        &db,
        config,
        &mut processor,
        ScriptedFactory::new(vec![text_step("hello from exec")], Vec::new()),
        cancel_rx,
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(stdout, b"hello from exec\n");
    assert_eq!(
        std::fs::read_to_string(&last_message).expect("last message file"),
        "hello from exec"
    );

    let messages = session_messages(&db, &dir.path, &session_id);
    let assistant = messages
        .iter()
        .find(|message| message.external_id == assistant_id)
        .expect("assistant message");
    assert_eq!(assistant.status, "complete");
    assert!(
        assistant
            .parts
            .iter()
            .any(|part| part.kind == "text" && part.content == "hello from exec"),
        "assistant parts: {:?}",
        assistant.parts
    );

    let progress = String::from_utf8(stderr).expect("utf8");
    assert!(progress.contains("lx-tui exec v"), "{progress}");
    assert!(progress.contains("user\nsay hello"), "{progress}");
    assert!(progress.contains("tokens used:"), "{progress}");
}

// ===== 2. 多步工具调用 =====

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_steps_touch_the_disk_and_are_persisted_as_completed() {
    let dir = TestDir::new("tool-chain");
    let db = Database::open_in_memory().expect("in-memory db");
    let target = dir.join("notes.txt");
    let write_args = format!(
        r#"{{"path":"{}","content":"written by exec\n"}}"#,
        target.display()
    );
    let read_args = format!(r#"{{"path":"{}"}}"#, target.display());
    let exec_args = r#"{"cmd":"printf exec-ok","login":false,"yield_time_ms":2000}"#;
    let step = tool_step(&[
        ("call-write", "write", write_args.as_str()),
        ("call-read", "read", read_args.as_str()),
        ("call-exec", "exec_command", exec_args),
    ]);
    let config = assemble(&db, &dir, "prepare the notes file", None);
    let session_id = config.session_id.clone();
    let factory = ScriptedFactory::new(vec![step, text_step("all done")], Vec::new());

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(stdout, b"all done\n");
    assert_eq!(
        std::fs::read_to_string(&target).expect("written file"),
        "written by exec\n"
    );

    let messages = session_messages(&db, &dir.path, &session_id);
    let tools: Vec<_> = messages
        .iter()
        .flat_map(|message| message.tools.iter())
        .collect();
    assert_eq!(tools.len(), 3, "tools: {tools:?}");
    assert_eq!(tools[0].name, "write");
    assert_eq!(tools[1].name, "read");
    assert_eq!(tools[2].name, "exec_command");
    for tool in &tools {
        assert_eq!(tool.status, "completed", "tool {}: {tool:?}", tool.name);
    }

    // 第二步拿到真实工具结果：读取正文与命令输出，而不是占位文本。
    let requests = factory.main_requests();
    assert_eq!(requests.len(), 2);
    let results = tool_result_texts(&requests[1]);
    assert!(
        results.iter().any(|text| text.contains("written by exec")),
        "tool results: {results:?}"
    );
    assert!(
        results.iter().any(|text| text.contains("exec-ok")),
        "tool results: {results:?}"
    );
}

// ===== 3. `ask` 无头拒绝 =====

const ASK_ARGS: &str =
    r#"{"questions":[{"id":"scope","header":"Scope","question":"Which scope?"}]}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_is_rejected_without_hanging_and_the_turn_completes() {
    let dir = TestDir::new("ask-rejected");
    let db = Database::open_in_memory().expect("in-memory db");
    let config = assemble(&db, &dir, "ask me something", None);
    let session_id = config.session_id.clone();
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-ask", "ask", ASK_ARGS)]),
            text_step("done"),
        ],
        Vec::new(),
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    // ExecMain 不声明 `ask`：调用被工具面拦截（工具级失败），模型在第二步正常收尾。
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(stdout, b"done\n");
    let messages = session_messages(&db, &dir.path, &session_id);
    let ask = messages
        .iter()
        .flat_map(|message| message.tools.iter())
        .find(|tool| tool.name == "ask")
        .expect("ask tool call recorded");
    assert_eq!(ask.status, "failed");

    // 第二步请求必须携带拒绝结果，而不是挂起等待输入。
    let requests = factory.main_requests();
    assert_eq!(requests.len(), 2, "requests: {}", requests.len());
    let results = tool_result_texts(&requests[1]);
    assert!(
        results.iter().any(|text| text.contains("unavailable")),
        "tool results: {results:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_host_rejects_ask_with_the_stable_exec_code() {
    let dir = TestDir::new("ask-host-fallback");
    let db = Database::open_in_memory().expect("in-memory db");
    let config = manual_turn(&db, &dir, "ask me directly");
    let factory = ScriptedFactory::new(
        vec![tool_step(&[("call-ask", "ask", ASK_ARGS)])],
        Vec::new(),
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory, cancel_rx).await;

    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: EXEC_ASK_UNSUPPORTED_CODE.to_string()
        }
    );
}

// ===== 4. 临时内存库 =====

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ephemeral_in_memory_turn_does_not_touch_the_disk_database() {
    let dir = TestDir::new("ephemeral");
    let disk_db_path = dir.join("disk.db");
    let disk_db = Database::open(&disk_db_path).expect("open disk db");
    assert!(
        disk_db
            .list_chat_sessions(&dir.path, 0, 10)
            .expect("list disk sessions")
            .is_empty()
    );

    let ephemeral_db = Database::open_in_memory().expect("open in-memory db");
    let config = assemble(&ephemeral_db, &dir, "ephemeral question", None);
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(
        &ephemeral_db,
        config,
        &mut processor,
        ScriptedFactory::new(vec![text_step("ephemeral answer")], Vec::new()),
        cancel_rx,
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(stdout, b"ephemeral answer\n");

    // 磁盘数据库零新增会话。
    assert!(
        disk_db
            .list_chat_sessions(&dir.path, 0, 10)
            .expect("list disk sessions after ephemeral")
            .is_empty()
    );
}

// ===== 5. resume --last =====

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_last_replays_history_and_increments_turn_index() {
    let dir = TestDir::new("resume-last");
    let db = Database::open_in_memory().expect("in-memory db");

    let first = assemble(&db, &dir, "first question", None);
    let session_id = first.session_id.clone();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(
        &db,
        first,
        &mut processor,
        ScriptedFactory::new(vec![text_step("first answer")], Vec::new()),
        cancel_rx,
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);

    let args = ResumeArgs {
        last: true,
        ..ResumeArgs::default()
    };
    let resumed = resolve_resume_session(&db, &dir.path, &args).expect("resume last");
    assert_eq!(resumed, session_id);

    let second = assemble(&db, &dir, "second question", Some(&resumed));
    let factory = ScriptedFactory::new(vec![text_step("second answer")], Vec::new());
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, second, &mut processor, factory.clone(), cancel_rx).await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);

    let requests = factory.main_requests();
    assert_eq!(requests.len(), 1);
    let items = &requests[0].items;
    assert!(
        items
            .iter()
            .any(|item| matches!(item, ModelItem::UserText(text) if text == "first question")),
        "items: {items:?}"
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(item, ModelItem::AssistantText(text) if text == "first answer")),
        "items: {items:?}"
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(item, ModelItem::UserText(text) if text == "second question")),
        "items: {items:?}"
    );

    let messages = session_messages(&db, &dir.path, &session_id);
    let last_user = messages
        .iter()
        .rev()
        .find(|message| message.role == "user")
        .expect("second user message");
    assert_eq!(last_user.turn_index, 1);
    assert_eq!(last_user.status, "complete");
}

#[test]
fn assemble_exec_turn_creates_the_turn_and_freezes_the_model() {
    let dir = TestDir::new("assemble");
    let db = Database::open_in_memory().expect("in-memory db");
    let config = super::super::assemble_exec_turn(
        &db,
        &dir.path,
        &dir.path,
        None,
        "hello there",
        &[],
        &model_target(),
    )
    .expect("assemble exec turn");

    assert!(
        config.session_id.starts_with("sess"),
        "{}",
        config.session_id
    );
    assert_eq!(config.workspace, dir.path);
    assert_eq!(config.cwd, dir.path);
    assert_eq!(config.model.provider, "test-provider");
    assert_eq!(config.prompt_display, "hello there");

    let messages = session_messages(&db, &dir.path, &config.session_id);
    assert_eq!(messages.len(), 2, "messages: {messages:?}");
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[0].status, "complete");
    assert_eq!(messages[1].role, "assistant");
    assert_eq!(messages[1].status, "streaming");
}

#[test]
fn image_attachments_require_an_image_capable_model() {
    let dir = TestDir::new("assemble-image");
    let db = Database::open_in_memory().expect("in-memory db");
    let error = match super::super::assemble_exec_turn(
        &db,
        &dir.path,
        &dir.path,
        None,
        "look at this",
        &[dir.join("shot.png")],
        &model_target(),
    ) {
        Ok(_) => panic!("text-only model rejects images"),
        Err(error) => error,
    };
    assert_eq!(error, "Current model does not support image input.");
}

#[test]
fn resume_addressing_errors_are_explicit() {
    let dir = TestDir::new("resume-errors");
    let db = Database::open_in_memory().expect("in-memory db");

    let args = ResumeArgs {
        session_id: Some("sess-missing".to_string()),
        ..ResumeArgs::default()
    };
    let error = resolve_resume_session(&db, &dir.path, &args).expect_err("missing session");
    assert_eq!(
        error,
        format!(
            "Session 'sess-missing' not found in workspace {}.",
            dir.path.display()
        )
    );

    let args = ResumeArgs {
        last: true,
        ..ResumeArgs::default()
    };
    let error = resolve_resume_session(&db, &dir.path, &args).expect_err("no sessions");
    assert_eq!(
        error,
        format!(
            "No existing sessions found in workspace {}.",
            dir.path.display()
        )
    );

    let error =
        resolve_resume_session(&db, &dir.path, &ResumeArgs::default()).expect_err("no addressing");
    assert!(error.contains("--last"), "{error}");
}

// ===== 6. Ctrl+C 取消 =====

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_interrupts_an_in_flight_turn_and_persists_it() {
    let dir = TestDir::new("cancel");
    let db = Database::open_in_memory().expect("in-memory db");
    let config = assemble(&db, &dir, "start a long turn", None);
    let session_id = config.session_id.clone();
    let assistant_id = config.assistant_id.clone();
    let factory = ScriptedFactory::new(vec![Step::Hang], Vec::new());

    let mut output = Vec::new();
    let mut processor = JsonlOutputProcessor::new(&mut output, None);
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let _ = cancel_tx.send(true);
    });
    let summary = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        run_exec_turn(&db, config, &mut processor, factory, cancel_rx),
    )
    .await
    .expect("turn must finish after cancellation");
    canceller.await.expect("canceller task");

    assert_eq!(summary.outcome, TurnOutcome::Interrupted);
    let messages = session_messages(&db, &dir.path, &session_id);
    let assistant = messages
        .iter()
        .find(|message| message.external_id == assistant_id)
        .expect("assistant message");
    assert_eq!(assistant.status, "interrupted");
    assert!(assistant.completed_at_ms.is_some());

    let events = String::from_utf8(output).expect("utf8");
    assert!(events.contains("\"type\":\"turn.failed\""), "{events}");
    assert!(events.contains("turn interrupted"), "{events}");
}

// ===== 7. Review 回归（P0-2 / P0-3 / P1-1 / P1-2 / P1-5）=====

/// P0-2：主 runner 收到 `AutoCompact` 必须把摘要落成检查点，而不是只打印告警。
///
/// 自动压缩只在子 agent 上下文启用；这里让同一主 runner 执行该上下文的轮次，
/// 直接覆盖 `ExecLoopEvent::AutoCompact` 的持久化分支。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn main_turn_auto_compact_persists_a_checkpoint() {
    let dir = TestDir::new("auto-compact");
    let db = Database::open_in_memory().expect("in-memory db");
    let config = manual_turn_with(
        &db,
        &dir,
        "investigate the directory",
        RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer),
        Some(1),
    );
    let session_id = config.session_id.clone();
    // 上下文按 Subagent 用途路由：主轮采样走子 agent 队列，摘要请求走主队列。
    let factory = ScriptedFactory::new(
        vec![text_step("summary of the investigation")],
        vec![
            tool_step(&[("call-read", "read", r#"{"path":"."}"#)]),
            text_step("done"),
        ],
    );
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory, cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    // P0-1：内部 CompactSummary 流式 delta 绝不能泄漏到用户 stdout 或助手正文。
    let stdout_text = String::from_utf8_lossy(&stdout);
    assert!(
        !stdout_text.contains("summary of the investigation"),
        "内部自动压缩摘要不得泄漏到用户输出: {stdout_text}"
    );
    // P0-3 / T3.2：单段流式轮次的自动压缩绝不提前把未结束 assistant 写入 `agent_compact_checkpoint`；
    // P1-7：轮次完结后临时游标应随终态自动清理，不遗留孤儿游标。
    let checkpoints = db
        .compact_checkpoints(&dir.path, &session_id)
        .expect("compact checkpoints");
    assert!(
        checkpoints.is_empty(),
        "单段流式轮次不得提前覆盖未结束 assistant: {checkpoints:?}"
    );
    let msgs = db
        .load_chat_session(&dir.path, &session_id)
        .expect("load session")
        .expect("session exists");
    let asst = msgs
        .iter()
        .find(|m| m.role == "assistant")
        .expect("assistant message");
    assert!(
        !asst
            .parts
            .iter()
            .any(|p| p.content.contains("summary of the investigation")),
        "内部自动压缩摘要不得落入 assistant 正文 parts: {:?}",
        asst.parts
    );
    assert!(
        db.load_turn_compact_cursor(&session_id, &asst.external_id)
            .expect("load cursor")
            .is_none(),
        "轮次正常完结后必须清理对应的轮内临时压缩游标"
    );
}

/// P0-3 + P1-5：相对 `-i` 按 `-C` 解析；resume 时历史图片必须回填字节，
/// 切换到不支持图片的模型时降级为显式提示文本。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_hydrates_historical_images_and_degrades_for_text_only_models() {
    let dir = TestDir::new("resume-images");
    let db = Database::open_in_memory().expect("in-memory db");
    write_test_png(&dir.join("rel.png"));

    let image_model = image_model_target();
    let first = assemble_images(
        &db,
        &dir,
        "first image question",
        None,
        &[PathBuf::from("rel.png")],
        &image_model,
    );
    let session_id = first.session_id.clone();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(
        &db,
        first,
        &mut processor,
        ScriptedFactory::new(vec![text_step("first answer")], Vec::new()),
        cancel_rx,
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);

    // 图片模型 resume：历史 UserContent 带回非空图片字节。
    let second = assemble_images(
        &db,
        &dir,
        "second question",
        Some(&session_id),
        &[],
        &image_model,
    );
    let factory = ScriptedFactory::new(vec![text_step("second answer")], Vec::new());
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, second, &mut processor, factory.clone(), cancel_rx).await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);

    let request = &factory.main_requests()[0];
    let images = request
        .items
        .iter()
        .find_map(|item| match item {
            ModelItem::UserContent { text, images } if text == "first image question" => {
                Some(images.clone())
            }
            _ => None,
        })
        .expect("historical user content with images");
    assert!(!images.is_empty(), "history images must be hydrated");
    assert!(!images[0].bytes.is_empty(), "image bytes must be non-empty");
    assert_eq!(images[0].mime, "image/png");

    // 文本模型 resume：历史图片降级为提示文本，且当前轮仍可正常发送。
    let third = assemble_images(
        &db,
        &dir,
        "third question",
        Some(&session_id),
        &[],
        &model_target(),
    );
    let factory = ScriptedFactory::new(vec![text_step("third answer")], Vec::new());
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, third, &mut processor, factory.clone(), cancel_rx).await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);

    let degraded = factory.main_requests()[0]
        .items
        .iter()
        .find_map(|item| match item {
            ModelItem::UserText(text) if text.starts_with("first image question") => {
                Some(text.clone())
            }
            _ => None,
        })
        .expect("degraded historical text");
    assert!(degraded.contains("ERROR: Cannot read"), "{degraded}");
    assert!(
        degraded.contains("does not support image input"),
        "{degraded}"
    );
    crate::platform::remove_session_images(&session_id);
}

/// P1-1：项目 skill 目录进入系统提示，`$skill-name` 正文作为当轮块注入。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_skill_catalog_and_dollar_reference_are_injected() {
    let dir = TestDir::new("skills");
    let db = Database::open_in_memory().expect("in-memory db");
    let root = crate::config::skills::project_skills_root(&dir.path).expect("project skills root");
    let skill_dir = root.join("my-skill");
    std::fs::create_dir_all(&skill_dir).expect("create skill dir");
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: my-skill\ndescription: Handle the special task.\n---\nUse the special procedure.\n",
    )
    .expect("write skill");

    let config = assemble(&db, &dir, "please use $my-skill now", None);
    let factory = ScriptedFactory::new(vec![text_step("skill applied")], Vec::new());
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);

    let request = &factory.main_requests()[0];
    let system = request.system_prompt.as_deref().unwrap_or_default();
    assert!(system.contains("## Skills"), "{system}");
    assert!(system.contains("my-skill"), "{system}");
    assert!(
        request.items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(text)
                if text.contains("<skill>")
                    && text.contains("<name>my-skill</name>")
                    && text.contains("Use the special procedure.")
        )),
        "items: {:?}",
        request.items
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// P1-2：工具前说明只作为中间步骤输出，失败轮次不得把它当最终回复写 stdout/-o。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_preamble_text_is_not_reused_as_the_final_message() {
    let dir = TestDir::new("tool-preamble");
    let db = Database::open_in_memory().expect("in-memory db");
    let config = assemble(&db, &dir, "inspect the directory", None);
    let factory = ScriptedFactory::new(
        vec![
            tool_step_with_text(
                "I will run a tool",
                &[("call-read", "read", r#"{"path":"."}"#)],
            ),
            Step::Response {
                deltas: Vec::new(),
                stop: StopReason::Failed {
                    code: "stream failed".to_string(),
                },
            },
        ],
        Vec::new(),
    );
    let last_message = dir.join("final.txt");
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(
        &mut stdout,
        &mut stderr,
        false,
        false,
        Some(last_message.clone()),
    );
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory, cancel_rx).await;

    assert!(matches!(summary.outcome, TurnOutcome::Failed { .. }));
    assert_eq!(stdout, b"");
    assert_eq!(
        std::fs::read_to_string(&last_message).unwrap_or_default(),
        ""
    );
    let progress = String::from_utf8(stderr).expect("utf8");
    assert!(progress.contains("I will run a tool"), "{progress}");
}

// 真实网络流只在生产路径用到：此处仅锁定它仍可被构造成 trait object。
#[allow(dead_code)]
fn real_factory_is_object_safe() -> Arc<dyn ExecStreamFactory> {
    Arc::new(RealStreamFactory)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_keeps_static_tool_schema_and_loads_db_sandbox_rules() {
    use crate::config::sandbox::EscalationPolicy;
    use crate::db::sandbox::{SandboxRuleKind, SessionSandboxRule};

    let dir = TestDir::new("exec-sandbox-never");
    let db = Database::open_in_memory().expect("in-memory db");
    let config = assemble(&db, &dir, "check sandbox config", None);
    let session_id = config.session_id.clone();

    let environment = config
        .context
        .items()
        .iter()
        .filter_map(|item| match item {
            crate::chat::events::ModelItem::UserText(text) => Some(text.as_str()),
            _ => None,
        })
        .find(|text| text.contains("<environment_context"))
        .unwrap_or_default();
    assert!(
        environment.contains(r#"escalation="never""#),
        "exec turn context must declare escalation=never: {environment}"
    );
    let system = config.context.system_prompt_text().unwrap_or("");
    assert!(
        !system.contains("<environment_context"),
        "系统前缀不得内联易变环境: {system}"
    );
    let exec_tool = config
        .context
        .tools_for_tests()
        .iter()
        .find(|decl| decl.name == "exec_command")
        .expect("exec_command tool");
    let props = exec_tool
        .parameters
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .expect("properties");
    // 权限切换不得改动工具 schema，否则每轮 tools 哈希跳变、prompt cache 全失效。
    for kept in [
        "sandbox_permissions",
        "justification",
        "prefix_rule",
        "additional_permissions",
    ] {
        assert!(
            props.contains_key(kept),
            "exec must keep {kept} in the static exec_command schema"
        );
    }

    db.set_session_sandbox_mode(&dir.path, &session_id, Some("read-only"))
        .expect("set read-only");
    let allowed = dir.join("allowed.txt");
    let allowed_rule = SessionSandboxRule {
        kind: SandboxRuleKind::Exact,
        tokens: vec!["touch".into(), allowed.display().to_string()],
    };
    let prefix_rule = SessionSandboxRule {
        kind: SandboxRuleKind::Prefix,
        tokens: vec!["cargo".into(), "check".into()],
    };
    db.insert_sandbox_rule(&dir.path, &session_id, &allowed_rule)
        .expect("insert exact rule");
    db.insert_sandbox_rule(&dir.path, &session_id, &prefix_rule)
        .expect("insert prefix rule");

    let loaded_plan =
        super::super::runner::exec_sandbox_plan(&db, &dir.path, &session_id, &dir.path);
    assert_eq!(loaded_plan.escalation, EscalationPolicy::Never);
    assert!(loaded_plan.command_is_approved(&format!("touch {}", allowed.display())));
    assert!(loaded_plan.command_is_approved("cargo check --all"));

    let mut seed_stdout = Vec::new();
    let mut seed_stderr = Vec::new();
    let mut seed_processor =
        HumanOutputProcessor::new(&mut seed_stdout, &mut seed_stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let seed_summary = run_exec_turn(
        &db,
        config,
        &mut seed_processor,
        ScriptedFactory::new(vec![text_step("seeded")], Vec::new()),
        cancel_rx,
    )
    .await;
    assert_eq!(seed_summary.outcome, TurnOutcome::Complete);

    let config = assemble(
        &db,
        &dir,
        "run preapproved and escalated commands",
        Some(&session_id),
    );
    let approved_cmd = format!("touch {}", allowed.display());
    let escalated_cmd = "echo blocked".to_string();
    let step = tool_step(&[
        (
            "call-approved",
            "exec_command",
            &serde_json::json!({ "cmd": approved_cmd, "login": false, "yield_time_ms": 2000 })
                .to_string(),
        ),
        (
            "call-escalated",
            "exec_command",
            &serde_json::json!({
                "cmd": escalated_cmd,
                "login": false,
                "sandbox_permissions": "require_escalated",
                "justification": "should fail"
            })
            .to_string(),
        ),
    ]);
    let factory = ScriptedFactory::new(vec![step, text_step("done")], Vec::new());
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(
        allowed.exists(),
        "loaded DB exact rule must bypass read-only sandbox"
    );

    let results = tool_result_texts(&factory.main_requests()[1]);
    if crate::platform::sandbox::support().supports_process_sandbox() {
        assert!(
            results
                .iter()
                .any(|text| text.contains("sandbox escalation is disabled by settings")),
            "escalated call must fail when escalation=never: {results:?}"
        );
    }
}

/// 无头 exec 路径必须同步持久化用户轮 `turn_context`、工具 `model_output`、
/// 整轮墙钟 `turn_duration_ms` 与跨步累计 `billing`。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_persists_turn_context_stats_and_billing() {
    use crate::chat::events::{ChatDelta, ModelStepStop, PartDelta, PartKind};
    use crate::db::chat::Usage;

    let dir = TestDir::new("exec-v34-persist");
    std::fs::write(dir.join("note.txt"), "hello\n").expect("write note");
    let db = Database::open_in_memory().expect("in-memory db");
    let config = assemble(&db, &dir, "read note.txt", None);
    let session_id = config.session_id.clone();

    let step1 = Step::Response {
        deltas: vec![
            ChatDelta::ToolInputStarted {
                call_id: "call-1".into(),
                name: "read".into(),
                ordinal: 0,
            },
            ChatDelta::ToolInputEnded {
                call_id: "call-1".into(),
                arguments_json: r#"{"path":"note.txt"}"#.into(),
                provider_metadata_json: None,
            },
            ChatDelta::Usage(Usage {
                input: Some(100),
                output: Some(15),
                cache_read: Some(40),
                cache_write: None,
                reasoning: None,
                reported_cost_nano_usd: None,
            }),
            ChatDelta::ResponseFinished {
                stop: ModelStepStop::ToolCalls,
            },
        ],
        stop: StopReason::Complete,
    };
    let step2 = Step::Response {
        deltas: vec![
            ChatDelta::Part(PartDelta {
                kind: PartKind::Text,
                text: "done".into(),
                metadata: None,
            }),
            ChatDelta::Usage(Usage {
                input: Some(150),
                output: Some(10),
                cache_read: Some(90),
                cache_write: None,
                reasoning: None,
                reported_cost_nano_usd: None,
            }),
            ChatDelta::ResponseFinished {
                stop: ModelStepStop::Final,
            },
        ],
        stop: StopReason::Complete,
    };

    let factory = ScriptedFactory::new(vec![step1, step2], Vec::new());
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory, cancel_rx).await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);

    let messages = session_messages(&db, &dir.path, &session_id);
    assert_eq!(messages.len(), 2);
    let user_ctx = messages[0].turn_context.as_deref().expect("turn_context");
    assert!(user_ctx.contains("<environment_context"));
    assert!(!user_ctx.contains("<time>"));
    assert!(messages[1].turn_stats.duration_ms.is_some());
    assert_eq!(messages[1].output_tokens, Some(10));
    assert!(
        messages[1].tools[0]
            .model_output
            .as_deref()
            .is_some_and(|out| out.contains("hello"))
    );

    let sessions = db.list_chat_sessions(&dir.path, 0, 10).expect("list");
    let saved = sessions
        .into_iter()
        .find(|s| s.external_id == session_id)
        .expect("saved session");
    // 会话总账单必须跨步求和（15 + 10 = 25），而非只记最后一步 10。
    assert_eq!(saved.total_input_tokens, 250);
    assert_eq!(saved.total_output_tokens, 25);
}

// ===== 8. `change_directory`（D2 / D3 / D8）=====

struct NonTmpTestDir {
    path: PathBuf,
}

impl NonTmpTestDir {
    fn new(label: &str) -> Option<Self> {
        let home = crate::platform::home_dir()?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or_default();
        let raw = home.join(format!(
            ".lx-exec-cwd-test-{}-{label}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&raw).ok()?;
        let canonical =
            crate::platform::sandbox::roots::normalize_path(&std::fs::canonicalize(&raw).ok()?);
        let tmp = crate::platform::sandbox::roots::normalize_path(
            &std::fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir()),
        );
        if canonical.starts_with(&tmp) || crate::git::list_worktrees(&canonical).is_some() {
            let _ = std::fs::remove_dir_all(&canonical);
            return None;
        }
        Some(Self { path: canonical })
    }
}

impl Drop for NonTmpTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn change_directory_into_subdirectory_persists_and_moves_writable_root() {
    use crate::chat::tools::cwd::canonical_or_self;
    use crate::db::chat::CwdSwitchSource;

    let non_tmp = NonTmpTestDir::new("cd-sub");
    let fallback_tmp = TestDir::new("cd-sub");
    let root = non_tmp
        .as_ref()
        .map_or_else(|| canonical_or_self(&fallback_tmp.path), |d| d.path.clone());
    let sub = root.join("sub");
    std::fs::create_dir_all(&sub).expect("create sub");

    let db = Database::open_in_memory().expect("in-memory db");
    let config = super::super::assemble_exec_turn(
        &db,
        &root,
        &root,
        None,
        "switch into sub and write files",
        &[],
        &model_target(),
    )
    .expect("assemble turn");
    let session_id = config.session_id.clone();
    db.set_session_sandbox_mode(&root, &session_id, Some("workspace-write"))
        .expect("set workspace-write");

    let before_args = r#"{"path":"before.txt","content":"before\n"}"#;
    let cd_args = r#"{"directory":"sub","reason":"work inside sub"}"#;
    let after_args = r#"{"path":"after.txt","content":"in sub\n"}"#;
    let blocked_path = root.join("blocked.txt");
    let blocked_args = serde_json::json!({
        "path": blocked_path.display().to_string(),
        "content": "must fail\n",
    })
    .to_string();

    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[
                ("call-before", "write", before_args),
                ("call-cd", "change_directory", cd_args),
                ("call-after", "write", after_args),
            ]),
            text_step("done"),
        ],
        Vec::new(),
    );
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        std::fs::read_to_string(root.join("before.txt")).expect("before.txt"),
        "before\n"
    );
    assert_eq!(
        std::fs::read_to_string(sub.join("after.txt")).expect("after.txt"),
        "in sub\n"
    );
    assert!(
        !root.join("after.txt").exists(),
        "relative write after change_directory must target sub, not startup_cwd"
    );

    let sub_canon = canonical_or_self(&sub);
    let root_canon = canonical_or_self(&root);
    assert_eq!(
        db.session_cwd(&root, &session_id).expect("session_cwd"),
        Some(sub_canon.clone())
    );
    let switches = db.cwd_switches(&root, &session_id).expect("cwd_switches");
    assert_eq!(switches.len(), 1, "switches: {switches:?}");
    assert_eq!(switches[0].source, CwdSwitchSource::Tool);
    assert_eq!(switches[0].from_cwd, root_canon.display().to_string());
    assert_eq!(switches[0].to_cwd, sub_canon.display().to_string());
    assert!(switches[0].injected_prompt.is_empty());

    let new_plan = super::super::runner::exec_sandbox_plan(&db, &root, &session_id, &sub_canon);
    assert!(new_plan.writable_roots.contains(&sub_canon));
    assert!(!new_plan.writable_roots.contains(&root_canon));

    // 当测试目录不在 `$TMPDIR`（且未命中用户自定义可写根）时，切入子目录后未切回即直接用新沙箱回写父目录必须被拒绝。
    let root_still_covered = new_plan
        .writable_roots
        .iter()
        .any(|writable| root_canon.starts_with(writable));
    if !root_still_covered {
        let direct_ctx = crate::chat::tools::ToolContext::new(sub_canon.clone())
            .with_sandbox(new_plan.policy_view());
        let blocked_res = crate::chat::tools::execute(&direct_ctx, "write", blocked_args.as_str());
        assert_eq!(
            blocked_res.error_code(),
            Some(crate::chat::tools::ToolErrorCode::SandboxDenied),
            "unexpected result for blocked write: {blocked_res:?}"
        );
        assert!(
            !blocked_path.exists(),
            "write back in startup_cwd must be blocked after moving into sub"
        );
        let msg = format!("{blocked_res:?}");
        assert!(
            msg.contains("outside the writable roots"),
            "unexpected error for blocked write: {msg}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_auto_switch_before_write_allows_subdir_and_rejects_external_without_approval() {
    use crate::chat::tools::cwd::canonical_or_self;
    use crate::db::chat::CwdSwitchSource;

    let non_tmp = NonTmpTestDir::new("exec-auto-cd");
    let fallback_tmp = TestDir::new("exec-auto-cd");
    let root = non_tmp
        .as_ref()
        .map_or_else(|| canonical_or_self(&fallback_tmp.path), |d| d.path.clone());
    let sub = root.join(".worktrees/feat");
    let ext = NonTmpTestDir::new("exec-auto-cd-ext");
    std::fs::create_dir_all(root.join(".git")).expect("create root .git");
    std::fs::create_dir_all(&sub).expect("create worktree");
    std::fs::write(sub.join(".git"), "gitdir: ../../.git/worktrees/feat\n").expect("wt .git");

    let db = Database::open_in_memory().expect("in-memory db");
    let config = super::super::assemble_exec_turn(
        &db,
        &root,
        &root,
        None,
        "auto switch in exec",
        &[],
        &model_target(),
    )
    .expect("assemble turn");
    let session_id = config.session_id.clone();
    db.set_session_sandbox_mode(&root, &session_id, Some("workspace-write"))
        .expect("set workspace-write");

    let write_sub = serde_json::json!({
        "path": ".worktrees/feat/auto.txt",
        "content": "auto written\n"
    })
    .to_string();
    let mut steps = vec![("call-auto-sub", "write", write_sub.as_str())];
    let ext_blocked_path = ext.as_ref().map(|d| d.path.join("nope.txt"));
    let write_ext_json = ext_blocked_path.as_ref().map(|p| {
        serde_json::json!({
            "path": p.display().to_string(),
            "content": "blocked\n"
        })
        .to_string()
    });
    if let Some(ref ext_args) = write_ext_json {
        steps.push(("call-auto-ext", "write", ext_args.as_str()));
    }

    let factory = ScriptedFactory::new(vec![tool_step(&steps), text_step("done")], Vec::new());
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory, cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        std::fs::read_to_string(sub.join("auto.txt")).expect("auto.txt"),
        "auto written\n"
    );
    let sub_canon = canonical_or_self(&sub);
    assert_eq!(
        db.session_cwd(&root, &session_id).expect("session_cwd"),
        Some(sub_canon)
    );
    let switches = db.cwd_switches(&root, &session_id).expect("cwd_switches");
    assert_eq!(switches.len(), 1);
    assert_eq!(switches[0].source, CwdSwitchSource::Tool);
    assert!(
        switches[0].injected_prompt.is_empty(),
        "AutoBeforeWrite 不应写入跨轮 injected_prompt: {:?}",
        switches[0].injected_prompt
    );
    if let Some(ext_file) = ext_blocked_path {
        assert!(!ext_file.exists());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn change_directory_to_external_path_is_rejected_without_modifying_db() {
    let dir = TestDir::new("cd-ext-ws");
    let external = TestDir::new("cd-ext-outside");
    let db = Database::open_in_memory().expect("in-memory db");
    let config = assemble(&db, &dir, "try switching outside", None);
    let session_id = config.session_id.clone();
    db.set_session_sandbox_mode(&dir.path, &session_id, Some("workspace-write"))
        .expect("set workspace-write");

    let cd_args = serde_json::json!({
        "directory": external.path.display().to_string(),
        "reason": "inspect external repo",
    })
    .to_string();
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-cd-ext", "change_directory", cd_args.as_str())]),
            text_step("cannot switch outside"),
        ],
        Vec::new(),
    );
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let messages = session_messages(&db, &dir.path, &session_id);
    let cd_tool = messages
        .iter()
        .flat_map(|message| message.tools.iter())
        .find(|tool| tool.call_id == "call-cd-ext")
        .expect("change_directory tool recorded");
    assert_eq!(cd_tool.status, "failed");
    assert!(
        cd_tool
            .error_text
            .as_deref()
            .is_some_and(|text| text.contains("requires interactive approval")),
        "unexpected error_text: {:?}",
        cd_tool.error_text
    );
    assert!(
        cd_tool
            .result_json
            .as_deref()
            .is_some_and(|json| json.contains("sandbox_denied")),
        "unexpected result_json: {:?}",
        cd_tool.result_json
    );
    assert_eq!(
        db.session_cwd(&dir.path, &session_id).expect("session_cwd"),
        None
    );
    assert!(
        db.cwd_switches(&dir.path, &session_id)
            .expect("cwd_switches")
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_resume_loads_persisted_cwd_and_switches_and_falls_back_when_missing() {
    use crate::chat::tools::cwd::canonical_or_self;
    use crate::db::chat::{CwdSwitchCommit, CwdSwitchSource};

    let dir = TestDir::new("cd-resume");
    let root = canonical_or_self(&dir.path);
    let sub = root.join("sub");
    std::fs::create_dir_all(&sub).expect("create sub");

    let db = Database::open_in_memory().expect("in-memory db");
    let turn1 = super::super::assemble_exec_turn(
        &db,
        &root,
        &root,
        None,
        "move into sub",
        &[],
        &model_target(),
    )
    .expect("assemble turn1");
    let session_id = turn1.session_id.clone();
    db.set_session_sandbox_mode(&root, &session_id, Some("workspace-write"))
        .expect("set workspace-write");

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary1 = run_exec_turn(
        &db,
        turn1,
        &mut processor,
        ScriptedFactory::new(
            vec![
                tool_step(&[("call-cd-sub", "change_directory", r#"{"directory":"sub"}"#)]),
                text_step("moved"),
            ],
            Vec::new(),
        ),
        cancel_rx,
    )
    .await;
    assert_eq!(summary1.outcome, TurnOutcome::Complete);

    // 模拟用户在两轮之间通过 `/cd` 插入了一段带 `<system-update>` 的目录切换提示。
    db.record_cwd_switch(
        &root,
        &CwdSwitchCommit {
            session_id: session_id.clone(),
            from_cwd: root.display().to_string(),
            to_cwd: sub.display().to_string(),
            source: CwdSwitchSource::User,
            injected_prompt: "User switched working directory to sub.".to_string(),
        },
    )
    .expect("record user cwd switch");

    let turn2 = super::super::assemble_exec_turn(
        &db,
        &root,
        &root,
        Some(&session_id),
        "write in resumed cwd then return",
        &[],
        &model_target(),
    )
    .expect("assemble turn2");
    assert_eq!(turn2.startup_cwd, root);
    assert_eq!(turn2.cwd, sub);
    assert_eq!(turn2.context.cwd(), &sub);

    let factory2 = ScriptedFactory::new(
        vec![
            tool_step(&[
                (
                    "call-write-resumed",
                    "write",
                    r#"{"path":"resumed.txt","content":"hello sub\n"}"#,
                ),
                ("call-cd-back", "change_directory", r#"{"directory":".."}"#),
            ]),
            text_step("back at root"),
        ],
        Vec::new(),
    );
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary2 = run_exec_turn(&db, turn2, &mut processor, factory2.clone(), cancel_rx).await;
    assert_eq!(summary2.outcome, TurnOutcome::Complete);
    assert_eq!(
        std::fs::read_to_string(sub.join("resumed.txt")).expect("resumed.txt"),
        "hello sub\n"
    );
    assert_eq!(
        db.session_cwd(&root, &session_id).expect("session_cwd"),
        Some(root.clone())
    );

    let req2 = &factory2.main_requests()[0];
    assert!(
        req2.items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(text)
                if text.contains("<system-update>")
                    && text.contains("User switched working directory to sub.")
        )),
        "resumed request must inject cwd_switches <system-update>: {:?}",
        req2.items
    );
    assert!(
        req2.items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(text)
                if text.contains("<turn_context>")
                    && text.contains(&format!("<cwd>{}</cwd>", sub.display()))
        )),
        "resumed request must inject updated <cwd> in <turn_context>: {:?}",
        req2.items
    );

    // 若持久化目录已在磁盘被删除，resume 必须回退 startup_cwd 并清理失效覆盖。
    let deleted = root.join("deleted-sub");
    std::fs::create_dir_all(&deleted).expect("create deleted-sub");
    db.set_session_cwd(&root, &session_id, Some(&deleted))
        .expect("set deleted session_cwd");
    std::fs::remove_dir_all(&deleted).expect("remove deleted-sub");

    let turn3 = super::super::assemble_exec_turn(
        &db,
        &root,
        &root,
        Some(&session_id),
        "continue after missing dir",
        &[],
        &model_target(),
    )
    .expect("assemble turn3");
    assert_eq!(turn3.cwd, root);
    assert_eq!(turn3.context.cwd(), &root);
    assert_eq!(
        db.session_cwd(&root, &session_id)
            .expect("cleared session_cwd"),
        None
    );
}

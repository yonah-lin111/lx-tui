//! `exec` 子 agent 协同测试：spawn / wait、并发上限、打断续跑与自动续等。
//!
//! 夹具与主轮测试共用 `fixtures`。

use tokio::sync::watch;

use super::super::{HumanOutputProcessor, run_exec_turn};
use super::fixtures::{
    ScriptedFactory, Step, TestDir, assemble, delayed, text_step, tool_result_texts, tool_step,
};
use crate::chat::agent_loop::TurnOutcome;
use crate::chat::events::{ChatRequest, ModelItem, RequestPurpose};
use crate::db::Database;

// ===== 2. 并发上限 =====

/// 整树并发上限（默认 4）：第 5 个并发 spawn 必须以 `LIMIT_REACHED_CODE` 拒绝。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawning_a_fifth_concurrent_subagent_is_rejected_with_limit_reached() {
    let dir = TestDir::new("subagent-limit");
    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_1 = r#"{"role":"explorer","title":"a1","task":"task 1"}"#;
    let spawn_2 = r#"{"role":"explorer","title":"a2","task":"task 2"}"#;
    let spawn_3 = r#"{"role":"explorer","title":"a3","task":"task 3"}"#;
    let spawn_4 = r#"{"role":"explorer","title":"a4","task":"task 4"}"#;
    let spawn_5 = r#"{"role":"explorer","title":"a5","task":"task 5"}"#;
    let config = assemble(&db, &dir, "spawn five explorers", None);
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[
                ("call-s1", "spawn_agent", spawn_1),
                ("call-s2", "spawn_agent", spawn_2),
                ("call-s3", "spawn_agent", spawn_3),
                ("call-s4", "spawn_agent", spawn_4),
                ("call-s5", "spawn_agent", spawn_5),
            ]),
            text_step("observed limit"),
        ],
        // 4 个子 agent 全部挂起直到主轮结束被清理，确保第 5 个 spawn 时前 4 个仍在运行。
        vec![Step::Hang, Step::Hang, Step::Hang, Step::Hang],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let main = factory.main_requests();
    assert_eq!(main.len(), 2);
    let results = tool_result_texts(&main[1]);
    assert_eq!(results.len(), 5, "results: {results:?}");
    assert!(
        results[4].contains(crate::chat::agent::LIMIT_REACHED_CODE),
        "5th spawn result: {}",
        results[4]
    );
}

// ===== 6. `send_input(trigger_turn = false)` 仅入队 =====

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_input_with_trigger_turn_false_queues_without_waking_idle_subagent() {
    let dir = TestDir::new("subagent-trigger-turn");
    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_args =
        r#"{"role":"explorer","title":"reader","task":"read the notes","task_name":"reader"}"#;
    let wait_args = r#"{"timeout_ms":10000}"#;
    let resume_args = r#"{"id":"/root/reader"}"#;
    let send_args =
        r#"{"target":"/root/reader","message":"queued follow-up","trigger_turn":false}"#;
    let config = assemble(&db, &dir, "queue a follow-up for the reader", None);
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-spawn", "spawn_agent", spawn_args)]),
            tool_step(&[("call-wait", "wait_agent", wait_args)]),
            tool_step(&[("call-resume", "resume_agent", resume_args)]),
            tool_step(&[("call-send", "send_input", send_args)]),
            tool_step(&[("call-list", "list_agents", "{}")]),
            text_step("parent finished"),
        ],
        vec![text_step("reader done")],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let main = factory.main_requests();
    assert_eq!(main.len(), 6, "parent turns: {}", main.len());
    let sent = tool_result_texts(&main[4]);
    let sent = sent.last().expect("send_input result");
    assert!(
        sent.contains("trigger_turn=false") && sent.contains("queued_count=1"),
        "send_input results: {sent:?}"
    );
    let listed = tool_result_texts(&main[5]);
    let listing = listed.last().expect("list_agents result");
    assert!(
        listing.contains("/root/reader")
            && listing.contains("status=idle")
            && listing.contains("queued_count=1"),
        "list_agents results: {listed:?}"
    );
    let child_requests = factory
        .requests()
        .iter()
        .filter(|request| matches!(request.purpose, RequestPurpose::Subagent(_)))
        .count();
    assert_eq!(
        child_requests, 1,
        "trigger_turn=false must not wake the idle subagent"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_subagent_inherits_cwd_after_change_directory() {
    use crate::chat::tools::cwd::canonical_or_self;

    let dir = TestDir::new("subagent-cd");
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).expect("create sub");
    std::fs::write(sub.join("sub-note.txt"), "subagent sees sub\n").expect("write sub note");
    let sub_canon = canonical_or_self(&sub);

    let db = Database::open_in_memory().expect("in-memory db");
    let config = assemble(&db, &dir, "switch to sub then spawn explorer", None);
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-cd", "change_directory", r#"{"directory":"sub"}"#)]),
            tool_step(&[(
                "call-spawn",
                "spawn_agent",
                r#"{"role":"explorer","title":"read relative","task":"read sub-note.txt"}"#,
            )]),
            tool_step(&[("call-wait", "wait_agent", r#"{"timeout_ms":10000}"#)]),
            text_step("done"),
        ],
        vec![
            tool_step(&[("child-read", "read", r#"{"path":"sub-note.txt"}"#)]),
            text_step("found sub-note"),
        ],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let requests = factory.requests();
    let child_requests: Vec<&ChatRequest> = requests
        .iter()
        .filter(|request| matches!(request.purpose, RequestPurpose::Subagent(_)))
        .collect();
    assert_eq!(child_requests.len(), 2);
    assert!(
        child_requests[0].items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(text) if text.contains(&format!("<cwd>{}</cwd>", sub_canon.display()))
        )),
        "new subagent must inherit updated <cwd>: {:?}",
        child_requests[0].items
    );
    let child_results = tool_result_texts(child_requests[1]);
    assert!(
        child_results
            .iter()
            .any(|text| text.contains("subagent sees sub")),
        "relative read inside subagent must resolve in sub: {child_results:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subagent_pool_preserves_startup_cwd_for_roles_and_instructions_while_using_session_cwd() {
    use crate::chat::tools::cwd::canonical_or_self;

    let dir = TestDir::new("subagent-startup-cwd");
    let workspace = canonical_or_self(&dir.path);
    let startup_dir = workspace.join("startup_pkg");
    let switched_dir = workspace.join("switched_pkg");
    std::fs::create_dir_all(startup_dir.join(".lx/agents")).expect("create startup agents");
    std::fs::create_dir_all(switched_dir.join(".lx/agents")).expect("create switched agents");
    std::fs::write(startup_dir.join("AGENTS.md"), "STARTUP_AGENTS_ONLY\n")
        .expect("write startup AGENTS.md");
    std::fs::write(
        switched_dir.join("AGENTS.md"),
        "SWITCHED_AGENTS_NEVER_LOAD\n",
    )
    .expect("write switched AGENTS.md");
    std::fs::write(
        startup_dir.join(".lx/agents/startup_scout.json"),
        r#"{"baseRole":"explorer","description":"Startup role","systemPrompt":"You are the startup scout."}"#,
    )
    .expect("write startup role");
    std::fs::write(
        switched_dir.join(".lx/agents/switched_scout.json"),
        r#"{"baseRole":"explorer","description":"Switched role","systemPrompt":"You are the switched scout."}"#,
    )
    .expect("write switched role");
    std::fs::write(
        switched_dir.join("sub-note.txt"),
        "note inside switched dir\n",
    )
    .expect("write switched note");

    let db = Database::open_in_memory().expect("in-memory db");
    let seed = super::super::assemble_exec_turn(
        &db,
        &workspace,
        &startup_dir,
        None,
        "seed session",
        &[],
        &super::fixtures::model_target(),
    )
    .expect("assemble seed");
    let session_id = seed.session_id.clone();
    let mut seed_stdout = Vec::new();
    let mut seed_stderr = Vec::new();
    let mut seed_processor =
        HumanOutputProcessor::new(&mut seed_stdout, &mut seed_stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let seed_summary = run_exec_turn(
        &db,
        seed,
        &mut seed_processor,
        ScriptedFactory::new(vec![text_step("seeded")], Vec::new()),
        cancel_rx,
    )
    .await;
    assert_eq!(seed_summary.outcome, TurnOutcome::Complete);

    db.set_session_cwd(&workspace, &session_id, Some(&switched_dir))
        .expect("persist switched session cwd");

    let config = super::super::assemble_exec_turn(
        &db,
        &workspace,
        &startup_dir,
        Some(&session_id),
        "spawn startup and switched scouts",
        &[],
        &super::fixtures::model_target(),
    )
    .expect("assemble resumed turn");
    assert_eq!(config.startup_cwd, startup_dir);
    assert_eq!(config.cwd, switched_dir);

    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[
                (
                    "call-spawn-startup",
                    "spawn_agent",
                    r#"{"role":"startup_scout","title":"read note","task":"read sub-note.txt"}"#,
                ),
                (
                    "call-spawn-switched",
                    "spawn_agent",
                    r#"{"role":"switched_scout","title":"should fail","task":"nope"}"#,
                ),
            ]),
            tool_step(&[("call-wait", "wait_agent", r#"{"timeout_ms":10000}"#)]),
            text_step("done"),
        ],
        vec![
            tool_step(&[("child-read", "read", r#"{"path":"sub-note.txt"}"#)]),
            text_step("found switched note"),
        ],
    );
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);

    let main = factory.main_requests();
    let spawn_results = tool_result_texts(&main[1]);
    assert!(
        spawn_results
            .iter()
            .any(|text| text.contains("unknown subagent role 'switched_scout'")),
        "switched_dir role must not be discovered as project role: {spawn_results:?}"
    );

    let requests = factory.requests();
    let child_requests: Vec<&ChatRequest> = requests
        .iter()
        .filter(|request| matches!(request.purpose, RequestPurpose::Subagent(_)))
        .collect();
    assert_eq!(child_requests.len(), 2);

    let child_sys = child_requests[0].system_prompt.as_deref().unwrap_or("");
    assert!(
        child_sys.contains("You are the startup scout."),
        "startup_cwd project role prompt missing: {child_sys}"
    );
    assert!(
        child_sys.contains(&format!(
            "# AGENTS.md instructions for {}",
            startup_dir.display()
        )),
        "instructions header must reference startup_cwd: {child_sys}"
    );
    assert!(
        child_sys.contains("STARTUP_AGENTS_ONLY"),
        "startup_cwd AGENTS.md must load: {child_sys}"
    );
    assert!(
        !child_sys.contains("SWITCHED_AGENTS_NEVER_LOAD"),
        "switched_dir AGENTS.md must not load for child instructions: {child_sys}"
    );

    assert!(
        child_requests[0].items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(text) if text.contains(&format!("<cwd>{}</cwd>", switched_dir.display()))
        )),
        "child <cwd> must inherit session cwd: {:?}",
        child_requests[0].items
    );
    let child_results = tool_result_texts(child_requests[1]);
    assert!(
        child_results
            .iter()
            .any(|text| text.contains("note inside switched dir")),
        "child relative read must execute in switched session cwd: {child_results:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_subagent_turn_is_replayed_with_turn_failed_marker_after_resume() {
    let dir = TestDir::new("subagent-failed-replay");
    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_args =
        r#"{"role":"explorer","title":"flaky","task":"initial failed task","task_name":"flaky"}"#;
    let wait_args = r#"{"timeout_ms":10000}"#;
    let resume_args = r#"{"id":"/root/flaky"}"#;
    let send_args = r#"{"target":"/root/flaky","message":"continue after timeout"}"#;
    let config = assemble(&db, &dir, "spawn flaky child then resume", None);
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-spawn", "spawn_agent", spawn_args)]),
            tool_step(&[("call-wait", "wait_agent", wait_args)]),
            tool_step(&[("call-resume", "resume_agent", resume_args)]),
            tool_step(&[("call-send", "send_input", send_args)]),
            tool_step(&[("call-wait-2", "wait_agent", wait_args)]),
            text_step("parent finished"),
        ],
        vec![
            Step::Response {
                deltas: Vec::new(),
                stop: crate::chat::events::StopReason::Failed {
                    code: "timeout".to_string(),
                },
            },
            text_step("recovered after timeout"),
        ],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let requests = factory.requests();
    let child_requests: Vec<&ChatRequest> = requests
        .iter()
        .filter(|request| matches!(request.purpose, RequestPurpose::Subagent(_)))
        .collect();
    assert_eq!(
        child_requests.len(),
        2,
        "child turns: {}",
        child_requests.len()
    );
    let follow_up = child_requests[1];
    let expected_marker = crate::chat::agent::format_turn_failed_marker(Some("timeout"));
    assert!(
        follow_up
            .items
            .iter()
            .any(|item| matches!(item, ModelItem::UserText(text) if text == "initial failed task")),
        "failed turn user task must be replayed: {:?}",
        follow_up.items
    );
    assert!(
        follow_up
            .items
            .iter()
            .any(|item| matches!(item, ModelItem::UserText(text) if text == &expected_marker)),
        "failed turn must inject <turn_failed reason=\"timeout\">: {:?}",
        follow_up.items
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_subagent_turn_with_completed_tool_and_partial_text_replays_both() {
    let dir = TestDir::new("subagent-failed-tool-replay");
    std::fs::write(dir.path.join("sample.txt"), "EXEC_CHILD_SAMPLE_TOKEN").expect("write sample");
    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_args = r#"{"role":"explorer","title":"toolflaky","task":"read sample.txt","task_name":"toolflaky"}"#;
    let resume_args = r#"{"id":"/root/toolflaky"}"#;
    let send_args = r#"{"target":"/root/toolflaky","message":"continue after 504"}"#;
    let config = assemble(&db, &dir, "spawn toolflaky then resume", None);
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-spawn", "spawn_agent", spawn_args)]),
            delayed(
                150,
                tool_step(&[("call-resume", "resume_agent", resume_args)]),
            ),
            tool_step(&[("call-send", "send_input", send_args)]),
            delayed(150, text_step("parent finished")),
        ],
        vec![
            tool_step(&[("child-read-1", "read", r#"{"path":"sample.txt"}"#)]),
            Step::Response {
                deltas: vec![crate::chat::events::ChatDelta::Part(
                    crate::chat::events::PartDelta {
                        kind: crate::chat::events::PartKind::Text,
                        text: "PARTIAL_CHILD_TEXT".into(),
                        metadata: None,
                    },
                )],
                stop: crate::chat::events::StopReason::Failed {
                    code: "timeout <504>".to_string(),
                },
            },
            text_step("recovered with tool context"),
        ],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let requests = factory.requests();
    let child_requests: Vec<&ChatRequest> = requests
        .iter()
        .filter(|request| matches!(request.purpose, RequestPurpose::Subagent(_)))
        .collect();
    // 轮 1（tool call + failed 步）产生 2 次请求，恢复后轮 2 产生第 3 次请求。
    assert_eq!(child_requests.len(), 3);
    let follow_up = child_requests[2];
    assert!(
        follow_up.items.iter().any(|item| matches!(
            item,
            ModelItem::ToolResult { content, .. } if content.contains("EXEC_CHILD_SAMPLE_TOKEN")
        )),
        "completed tool result before failure must be replayed: {:?}",
        follow_up.items
    );
    assert!(
        follow_up.items.iter().any(
            |item| matches!(item, ModelItem::AssistantText(text) if text == "PARTIAL_CHILD_TEXT")
        ),
        "partial text before failure must be replayed: {:?}",
        follow_up.items
    );
    assert!(
        follow_up.items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(text) if text.contains("<turn_failed reason=\"timeout &lt;504&gt;\">")
        )),
        "XML-escaped <turn_failed> marker must be replayed: {:?}",
        follow_up.items
    );
}
#[test]
fn exec_last_text_body_merges_post_tool_text_and_skips_interstitial_reasoning() {
    use crate::chat::agent::exec::subagent::last_text_body;
    use crate::db::chat::ChatPart;

    let part = |position: i64, kind: &str, content: &str| ChatPart {
        position,
        kind: kind.into(),
        content: content.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    };

    // 1. 跨 reasoning 的无边界空白正文补 `\n\n`，同段相邻正文直连，且排除工具前过程独白。
    let parts = vec![
        part(0, "text", "preamble before tool"),
        part(2, "text", "Part A."),
        part(3, "reasoning", "interstitial thought"),
        part(4, "text", "Part B"),
        part(5, "text", " continued"),
    ];
    assert_eq!(last_text_body(&parts, &[1]), "Part A.\n\nPart B continued");

    // 2. 结尾全是工具调用时回退到工具前的文本。
    let trailing_tool_parts = vec![
        part(0, "text", "report before trailing tool"),
        part(1, "reasoning", "trailing thought"),
    ];
    assert_eq!(
        last_text_body(&trailing_tool_parts, &[2]),
        "report before trailing tool"
    );
}

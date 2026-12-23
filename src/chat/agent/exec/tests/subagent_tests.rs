//! `exec` 子 agent 协同测试：spawn / wait、并发上限、打断续跑与自动续等。
//!
//! 夹具与主轮测试共用 `fixtures`。

use tokio::sync::watch;

use super::super::{HumanOutputProcessor, run_exec_turn};
use super::fixtures::{
    ScriptedFactory, Step, TestDir, assemble, delayed, session_messages, text_step,
    tool_result_texts, tool_step,
};
use crate::chat::agent::{
    SUBAGENT_TURN_ABORTED_MARKER, SubagentReportView, format_report_envelope,
};
use crate::chat::agent_loop::TurnOutcome;
use crate::chat::events::{ChatRequest, ModelItem, RequestPurpose};
use crate::db::Database;

// ===== 1. spawn + wait =====

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explorer_subagent_reads_a_file_and_reports_back() {
    let dir = TestDir::new("subagent");
    let notes = dir.join("notes.txt");
    std::fs::write(&notes, "the answer is 42\n").expect("write notes");

    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_args = r#"{"role":"explorer","title":"scan notes","task":"read notes.txt and report what it says"}"#;
    let wait_args = r#"{"timeout_ms":10000}"#;
    let read_args = format!(r#"{{"path":"{}"}}"#, notes.display());
    let config = assemble(&db, &dir, "delegate the reading to an explorer", None);
    let session_id = config.session_id.clone();
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-spawn", "spawn_agent", spawn_args)]),
            tool_step(&[("call-wait", "wait_agent", wait_args)]),
            text_step("parent finished"),
        ],
        vec![
            tool_step(&[("child-read", "read", read_args.as_str())]),
            text_step("report from scanner: notes say the answer is 42"),
        ],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(stdout, b"parent finished\n");

    let requests = factory.requests();
    let child_requests = requests
        .iter()
        .filter(|request| matches!(request.purpose, RequestPurpose::Subagent(_)))
        .count();
    assert_eq!(child_requests, 2, "child turns: {child_requests}");
    let main = factory.main_requests();
    assert_eq!(main.len(), 3, "parent turns: {}", main.len());
    let waited = tool_result_texts(&main[2]);
    assert!(
        waited
            .iter()
            .any(|text| text.contains("report from scanner: notes say the answer is 42")),
        "wait_agent results: {waited:?}"
    );

    // 父会话完整：spawn / wait 两条工具记录都已结算。
    let messages = session_messages(&db, &dir.path, &session_id);
    let names: Vec<&str> = messages
        .iter()
        .flat_map(|message| message.tools.iter())
        .map(|tool| tool.name.as_str())
        .collect();
    assert_eq!(names, ["spawn_agent", "wait_agent"]);
}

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

// ===== 3. `send_input(interrupt = true)` 续跑 =====

/// P1-3：`send_input(interrupt = true)` 打断在途子 agent 后，队列输入必须自动续跑。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupting_a_subagent_with_send_input_runs_the_queued_turn_to_completion() {
    let dir = TestDir::new("subagent-interrupt");
    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_args = r#"{"role":"explorer","title":"interruptible","task":"wait for a follow-up"}"#;
    let wait_args = r#"{"timeout_ms":10000}"#;
    let config = assemble(&db, &dir, "spawn then interrupt", None);
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-spawn", "spawn_agent", spawn_args)]),
            Step::SendInputInterrupt {
                message: "answer the urgent follow-up".to_string(),
            },
            tool_step(&[("call-wait", "wait_agent", wait_args)]),
            text_step("parent done"),
        ],
        vec![Step::Hang, text_step("urgent answer from child")],
    );
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(stdout, b"parent done\n");
    let main = factory.main_requests();
    assert_eq!(main.len(), 4, "parent turns: {}", main.len());
    let accepted = tool_result_texts(&main[2]);
    assert!(
        accepted.iter().any(|text| text.contains("interrupt=true")),
        "send_input results: {accepted:?}"
    );
    let waited = tool_result_texts(&main[3]);
    assert!(
        waited
            .iter()
            .any(|text| text.contains("urgent answer from child")),
        "wait_agent results: {waited:?}"
    );

    // 被中断首轮保留，并在后续 send_input 轮次注入 <turn_aborted> 与 NEW_TASK 信封。
    let requests = factory.requests();
    let child_requests: Vec<&ChatRequest> = requests
        .iter()
        .filter(|request| matches!(request.purpose, RequestPurpose::Subagent(_)))
        .collect();
    let follow_up = child_requests.last().expect("follow-up child request");
    assert!(
        follow_up
            .items
            .iter()
            .any(|item| matches!(item, ModelItem::UserText(text)
            if text.contains(SUBAGENT_TURN_ABORTED_MARKER))),
        "follow-up must replay the interrupted turn marker: {:?}",
        follow_up.items
    );
    assert!(
        follow_up
            .items
            .iter()
            .any(|item| matches!(item, ModelItem::UserText(text)
            if text.starts_with("Message Type: NEW_TASK")
                && text.contains("answer the urgent follow-up"))),
        "follow-up must be wrapped in an inter-agent envelope: {:?}",
        follow_up.items
    );
}

// ===== 4. `wait_agent(all)` 真实超时与单目标失败早唤醒 =====

/// 空 `targets`（等全部）将 `timeout_ms` 作为真实截止时间：子代理跨过超时窗口仍在运行时，
/// 必须返回 `timed_out: true` 并携带运行中状态，而不是无限续等死卡。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wait_agent_all_respects_timeout_deadline_and_returns_timed_out() {
    let dir = TestDir::new("subagent-slow-wait");
    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_args = r#"{"role":"explorer","title":"slow scanner","task":"report after a pause"}"#;
    let wait_args = r#"{"timeout_ms":250}"#;
    let config = assemble(&db, &dir, "wait for the slow explorer", None);
    let session_id = config.session_id.clone();
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-spawn", "spawn_agent", spawn_args)]),
            tool_step(&[("call-wait", "wait_agent", wait_args)]),
            text_step("parent finished after timeout"),
        ],
        // 子轮 1.2s：超过 wait_agent 的 250ms 真实截止时间。
        vec![delayed(1200, text_step("slow report: the answer is 42"))],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(stdout, b"parent finished after timeout\n");

    let main = factory.main_requests();
    assert_eq!(main.len(), 3, "parent turns: {}", main.len());
    let waited = tool_result_texts(&main[2]);
    assert!(
        waited.iter().any(|text| text.contains("timed_out: true")),
        "wait_agent results: {waited:?}"
    );
    assert!(
        waited.iter().any(|text| text.contains("status=running")),
        "wait_agent results: {waited:?}"
    );

    let messages = session_messages(&db, &dir.path, &session_id);
    let names: Vec<&str> = messages
        .iter()
        .flat_map(|message| message.tools.iter())
        .map(|tool| tool.name.as_str())
        .collect();
    assert_eq!(names, ["spawn_agent", "wait_agent"]);
}

/// `exec` 下 `wait_for="all"` 等多个子代理时，其中 1 个进入 `failed` 必须立刻提前唤醒主轮，
/// 携带失败报告与仍在运行的兄弟状态，绝不空等其余目标到超时。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wait_agent_all_wakes_early_when_one_target_fails_while_sibling_runs() {
    use crate::chat::events::{ChatDelta, StopReason};

    let dir = TestDir::new("subagent-early-fail-wait");
    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_fail =
        r#"{"role":"explorer","title":"failing child","task":"fail now","task_name":"failer"}"#;
    let spawn_slow =
        r#"{"role":"explorer","title":"slow sibling","task":"keep running","task_name":"runner"}"#;
    let wait_all =
        r#"{"targets":["/root/failer","/root/runner"],"wait_for":"all","timeout_ms":30000}"#;
    let wait_runner = r#"{"targets":["/root/runner"],"wait_for":"all","timeout_ms":5000}"#;
    let config = assemble(&db, &dir, "spawn two and wait all", None);
    let fail_step = Step::Response {
        deltas: vec![ChatDelta::Finished {
            reason: StopReason::Failed {
                code: "http 429".into(),
            },
        }],
        stop: StopReason::Failed {
            code: "http 429".into(),
        },
    };
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-spawn-fail", "spawn_agent", spawn_fail)]),
            tool_step(&[("call-spawn-slow", "spawn_agent", spawn_slow)]),
            tool_step(&[("call-wait", "wait_agent", wait_all)]),
            tool_step(&[("call-wait-runner", "wait_agent", wait_runner)]),
            text_step("parent observed failure early"),
        ],
        vec![
            delayed(200, fail_step),
            delayed(1500, text_step("runner finished later")),
        ],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx),
    )
    .await
    .expect("wait_agent all must wake immediately on sibling failure");

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(stdout, b"parent observed failure early\n");
    let main = factory.main_requests();
    assert_eq!(main.len(), 5, "parent turns: {}", main.len());
    let early_wait = main[3]
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            ModelItem::ToolResult { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .expect("early wait result");
    assert!(early_wait.contains("timed_out: false"), "{early_wait}");
    assert!(early_wait.contains("status=failed"), "{early_wait}");
    assert!(early_wait.contains("status=running"), "{early_wait}");
    assert!(
        early_wait.contains(
            "Wait returned early because 1 target(s) failed while 1 target(s) are still running"
        ),
        "{early_wait}"
    );
    let runner_wait = tool_result_texts(&main[4]);
    let runner_text = runner_wait.last().expect("runner wait result");
    assert!(runner_text.contains("status=completed"), "{runner_text}");
    assert!(
        runner_text.contains("runner finished later"),
        "{runner_text}"
    );
}

// ===== 5. `task_name` 路径、`list_agents(path_prefix)` 与变更文件 =====

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawn_with_task_name_and_list_agents_prefix_and_changed_paths() {
    let dir = TestDir::new("subagent-task-name");
    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_args = r#"{"role":"executor","title":"patch the file","task":"write patched.txt","task_name":"patcher"}"#;
    let list_args = r#"{"path_prefix":"patcher"}"#;
    let wait_args = r#"{"targets":["/root/patcher"],"timeout_ms":10000}"#;
    let write_args = r#"{"path":"patched.txt","content":"patched by child\n"}"#;
    let config = assemble(&db, &dir, "delegate the file patch", None);
    let session_id = config.session_id.clone();
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-spawn", "spawn_agent", spawn_args)]),
            tool_step(&[("call-list", "list_agents", list_args)]),
            tool_step(&[("call-wait", "wait_agent", wait_args)]),
            text_step("parent finished"),
        ],
        vec![
            tool_step(&[("child-write", "write", write_args)]),
            text_step("patched ok"),
        ],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(stdout, b"parent finished\n");
    assert_eq!(
        std::fs::read_to_string(dir.join("patched.txt")).expect("child write"),
        "patched by child\n"
    );

    let main = factory.main_requests();
    assert_eq!(main.len(), 4, "parent turns: {}", main.len());
    let listed = tool_result_texts(&main[2]);
    let listing = listed.last().expect("list_agents result");
    assert!(
        listing.contains("/root/patcher"),
        "list_agents results: {listed:?}"
    );
    let waited = tool_result_texts(&main[3]);
    let waited = waited.last().expect("wait_agent result");
    assert!(
        waited.contains("status=completed") && waited.contains("patched ok"),
        "wait_agent results: {waited:?}"
    );

    // 变更路径必须同时进入报告载荷，并由父 agent 的等待结果回显。
    let report = db
        .resolve_owned_subagent(&dir.path, &session_id, "/root/patcher")
        .expect("resolve patcher")
        .expect("patcher record")
        .report_json
        .as_deref()
        .and_then(SubagentReportView::from_json)
        .expect("patcher report");
    assert_eq!(report.changed_paths, ["patched.txt"]);
    assert!(
        format_report_envelope(&report).contains("Changed files: patched.txt"),
        "report envelope: {}",
        format_report_envelope(&report)
    );
    // 父 agent 的等待结果必须直接带出变更文件，而不是只留在 DB/信封里。
    assert!(
        waited.contains("Changed files: patched.txt"),
        "wait_agent must include changed files: {waited:?}"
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

// ===== 7. `interrupt_agent` 半程汇报与 `close_agent` 抑制汇报 =====

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupt_agent_by_path_produces_partial_report_while_close_suppresses_report() {
    let dir = TestDir::new("subagent-interrupt-close");
    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_hanger = r#"{"role":"executor","title":"hanging worker","task":"wait forever","task_name":"hanger"}"#;
    let spawn_closer =
        r#"{"role":"executor","title":"closed worker","task":"wait forever","task_name":"closer"}"#;
    let interrupt_args = r#"{"target":"/root/hanger"}"#;
    let close_args = r#"{"target":"/root/closer"}"#;
    let wait_args = r#"{"timeout_ms":10000}"#;
    let wait_closer_args = r#"{"targets":["/root/closer"],"timeout_ms":10000}"#;
    let config = assemble(&db, &dir, "stop the workers", None);
    let session_id = config.session_id.clone();
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-spawn-hanger", "spawn_agent", spawn_hanger)]),
            tool_step(&[("call-interrupt", "interrupt_agent", interrupt_args)]),
            tool_step(&[("call-wait-hanger", "wait_agent", wait_args)]),
            tool_step(&[("call-spawn-closer", "spawn_agent", spawn_closer)]),
            tool_step(&[("call-close", "close_agent", close_args)]),
            tool_step(&[("call-wait-closer", "wait_agent", wait_closer_args)]),
            text_step("parent finished"),
        ],
        vec![Step::Hang, Step::Hang],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let main = factory.main_requests();
    assert_eq!(main.len(), 7, "parent turns: {}", main.len());
    let interrupted = tool_result_texts(&main[3]);
    let interrupted = interrupted.last().expect("interrupt wait_agent result");
    assert!(
        interrupted.contains("/root/hanger")
            && interrupted.contains("status=idle")
            && interrupted.contains("[Partial report (interrupted)]"),
        "interrupt wait_agent results: {interrupted:?}"
    );
    let closed = tool_result_texts(&main[6]);
    let closed = closed.last().expect("close wait_agent result");
    assert!(
        closed.contains("/root/closer") && closed.contains("status=cancelled"),
        "close wait_agent results: {closed:?}"
    );
    assert!(
        !closed.contains("Partial report"),
        "close_agent must not produce a report: {closed:?}"
    );

    let interrupted_report = db
        .resolve_owned_subagent(&dir.path, &session_id, "/root/hanger")
        .expect("resolve hanger")
        .expect("hanger record")
        .report_json
        .as_deref()
        .and_then(SubagentReportView::from_json)
        .expect("partial report");
    assert!(
        interrupted_report
            .body
            .contains("[Partial report (interrupted)]"),
        "partial body: {}",
        interrupted_report.body
    );
    let closer = db
        .resolve_owned_subagent(&dir.path, &session_id, "/root/closer")
        .expect("resolve closer")
        .expect("closer record");
    assert!(
        closer.report_json.is_none(),
        "close must suppress the report: {:?}",
        closer.report_json
    );
}

// ===== 8. 嵌套 executor：wait all 不等自己、孙 agent 队列轮可续跑 =====

/// 空 `targets` 的 `wait_agent` 只能等调用者的严格后代：depth-1 executor 不得把自己算进
/// 等待集合（否则等自己的 done 信号永久死锁），且 depth-2 孙 agent 的排队输入必须在其
/// 首轮结束后按真实父会话续跑。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_executor_wait_all_and_grandchild_queued_input_succeed() {
    let dir = TestDir::new("subagent-nested");
    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_coord = r#"{"role":"executor","title":"coordinate","task":"coordinate the leaf","task_name":"coord"}"#;
    let spawn_leaf = r#"{"role":"explorer","title":"leaf scan","task":"scan for the answer","task_name":"leaf"}"#;
    let send_leaf = r#"{"target":"leaf","message":"follow-up for leaf","trigger_turn":true}"#;
    let wait_all = r#"{"timeout_ms":10000}"#;
    let config = assemble(&db, &dir, "delegate to a coordinator", None);
    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-spawn-coord", "spawn_agent", spawn_coord)]),
            tool_step(&[("call-wait-coord", "wait_agent", wait_all)]),
            text_step("root finished"),
        ],
        vec![
            // /root/coord：派发孙 agent → 相对路径排队跟进输入 → 等全部后代。
            tool_step(&[
                ("call-spawn-leaf", "spawn_agent", spawn_leaf),
                ("call-send-leaf", "send_input", send_leaf),
                ("call-wait-leaf", "wait_agent", wait_all),
            ]),
            // 首轮故意跨过 send_input：确保排队输入落在运行中的孙 agent 上，而不是竞态下的 idle 拒绝。
            delayed(1500, text_step("leaf initial report")),
            text_step("leaf follow-up report"),
            text_step("coord report: leaf finished"),
        ],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx),
    )
    .await
    .expect("nested wait_agent must not deadlock");

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(stdout, b"root finished\n");
    let requests = factory.requests();
    let subagent_requests: Vec<&ChatRequest> = requests
        .iter()
        .filter(|request| matches!(request.purpose, RequestPurpose::Subagent(_)))
        .collect();
    assert_eq!(
        subagent_requests.len(),
        4,
        "coord turn + leaf initial + leaf queued + coord report"
    );
    assert!(
        subagent_requests.iter().any(|request| request
            .items
            .iter()
            .any(|item| matches!(item, ModelItem::UserText(text) if text.contains("follow-up for leaf")))),
        "grandchild queued input must run its own turn"
    );
    let main = factory.main_requests();
    assert_eq!(main.len(), 3, "parent turns: {}", main.len());
    let waited = tool_result_texts(&main[2]);
    let waited = waited.last().expect("root wait_agent result");
    assert!(
        waited.contains("/root/coord") && waited.contains("coord report: leaf finished"),
        "root wait_agent results: {waited:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_subagent_keeps_static_schema_forces_never_and_loads_root_db_rules() {
    use crate::db::sandbox::{SandboxRuleKind, SessionSandboxRule};

    let dir = TestDir::new("subagent-sandbox");
    let db = Database::open_in_memory().expect("in-memory db");
    let seed_config = assemble(&db, &dir, "delegate sandboxed command", None);
    let session_id = seed_config.session_id.clone();

    let mut seed_stdout = Vec::new();
    let mut seed_stderr = Vec::new();
    let mut seed_processor =
        HumanOutputProcessor::new(&mut seed_stdout, &mut seed_stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let seed_summary = run_exec_turn(
        &db,
        seed_config,
        &mut seed_processor,
        ScriptedFactory::new(vec![text_step("seeded")], Vec::new()),
        cancel_rx,
    )
    .await;
    assert_eq!(seed_summary.outcome, TurnOutcome::Complete);

    db.set_session_sandbox_mode(&dir.path, &session_id, Some("read-only"))
        .expect("set read-only");
    let allowed = dir.join("child-allowed.txt");
    db.insert_sandbox_rule(
        &dir.path,
        &session_id,
        &SessionSandboxRule {
            kind: SandboxRuleKind::Exact,
            tokens: vec!["touch".into(), allowed.display().to_string()],
        },
    )
    .expect("insert exact rule");

    let config = assemble(&db, &dir, "delegate to executor", Some(&session_id));
    let spawn_args = r#"{"role":"executor","title":"run commands","task":"run approved and escalated cmds","task_name":"worker"}"#;
    let wait_args = r#"{"timeout_ms":10000}"#;
    let approved_args = serde_json::json!({
        "cmd": format!("touch {}", allowed.display()),
        "login": false,
        "yield_time_ms": 2000
    })
    .to_string();
    let escalated_args = serde_json::json!({
        "cmd": "echo nope",
        "login": false,
        "sandbox_permissions": "require_escalated",
        "justification": "not allowed"
    })
    .to_string();

    let factory = ScriptedFactory::new(
        vec![
            tool_step(&[("call-spawn", "spawn_agent", spawn_args)]),
            tool_step(&[("call-wait", "wait_agent", wait_args)]),
            text_step("parent finished"),
        ],
        vec![
            tool_step(&[
                ("child-approved", "exec_command", approved_args.as_str()),
                ("child-escalated", "exec_command", escalated_args.as_str()),
            ]),
            text_step("worker finished"),
        ],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(
        allowed.exists(),
        "subagent must load root session DB sandbox rules"
    );

    let requests = factory.requests();
    let child_requests: Vec<&ChatRequest> = requests
        .iter()
        .filter(|request| matches!(request.purpose, RequestPurpose::Subagent(_)))
        .collect();
    assert_eq!(child_requests.len(), 2);

    let child_sys = child_requests[0].system_prompt.as_deref().unwrap_or("");
    assert!(
        !child_sys.contains("<environment_context>\n") && !child_sys.contains("<workspace_root>"),
        "subagent system prompt must stay static without environment_context: {child_sys}"
    );
    assert!(
        child_requests[0].items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(text) if text.contains(r#"escalation="never""#)
        )),
        "subagent turn_context must declare escalation=never: {:?}",
        child_requests[0].items
    );
    let exec_tool = child_requests[0]
        .tools
        .iter()
        .find(|decl| decl.name == "exec_command")
        .expect("executor exec_command tool");
    let props = exec_tool
        .parameters
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .expect("properties");
    // 工具 schema 恒定：权限收紧只影响运行期判定，不再裁剪声明。
    for kept in [
        "sandbox_permissions",
        "justification",
        "prefix_rule",
        "additional_permissions",
    ] {
        assert!(
            props.contains_key(kept),
            "subagent must keep {kept} in the static exec_command schema"
        );
    }

    let child_results = tool_result_texts(child_requests[1]);
    if crate::platform::sandbox::support().supports_process_sandbox() {
        assert!(
            child_results
                .iter()
                .any(|text| text.contains("sandbox escalation is disabled by settings")),
            "subagent escalation must fail when escalation=never: {child_results:?}"
        );
    }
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
    let wait_args = r#"{"timeout_ms":10000}"#;
    let resume_args = r#"{"id":"/root/toolflaky"}"#;
    let send_args = r#"{"target":"/root/toolflaky","message":"continue after 504"}"#;
    let config = assemble(&db, &dir, "spawn toolflaky then resume", None);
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

/// Headless `wait_agent` 空 `targets` 过滤已完成且报告已交付、或仅 `resume_agent` 停在 `idle` 的旧 agent，
/// 而在 `send_input` 启动新 turn 后立即重新纳入；显式指定 `targets` 仍可点名已完成旧 agent。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn headless_wait_all_filters_delivered_and_idle_resumed_but_reincludes_reused_agent() {
    let dir = TestDir::new("subagent-wait-filter");
    let db = Database::open_in_memory().expect("in-memory db");
    let spawn_args =
        r#"{"role":"explorer","title":"alpha","task":"first task","task_name":"alpha"}"#;
    let wait_all_args = r#"{"timeout_ms":10000}"#;
    let wait_explicit_args = r#"{"targets":["/root/alpha"],"timeout_ms":10000}"#;
    let resume_args = r#"{"id":"/root/alpha"}"#;
    let send_args = r#"{"target":"/root/alpha","message":"second task"}"#;
    let config = assemble(&db, &dir, "test wait filtering", None);
    let factory = ScriptedFactory::new(
        vec![
            // 1. spawn alpha -> wait_all（领取第 1 轮报告）
            tool_step(&[("c-spawn", "spawn_agent", spawn_args)]),
            tool_step(&[("c-wait-1", "wait_agent", wait_all_args)]),
            // 2. 再次 wait_all（应过滤 alpha，返回空）
            tool_step(&[("c-wait-empty", "wait_agent", wait_all_args)]),
            // 3. 显式点名 alpha（已完成仍照常返回）
            tool_step(&[("c-wait-explicit", "wait_agent", wait_explicit_args)]),
            // 4. 仅 resume 到 idle，再 wait_all（仍被过滤）
            tool_step(&[("c-resume", "resume_agent", resume_args)]),
            tool_step(&[("c-wait-idle", "wait_agent", wait_all_args)]),
            // 5. send_input 启动第 2 轮，再 wait_all（重新纳入并领取第 2 轮报告）
            tool_step(&[("c-send", "send_input", send_args)]),
            tool_step(&[("c-wait-2", "wait_agent", wait_all_args)]),
            text_step("done"),
        ],
        vec![
            text_step("ALPHA_REPORT_TURN_1"),
            text_step("ALPHA_REPORT_TURN_2"),
        ],
    );

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut processor = HumanOutputProcessor::new(&mut stdout, &mut stderr, false, false, None);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let summary = run_exec_turn(&db, config, &mut processor, factory.clone(), cancel_rx).await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let main = factory.main_requests();
    // 取最后一个 main 请求中的所有 tool result（按调用顺序对应上述 8 次工具调用）。
    let last_main = main.last().expect("last main request");
    let result_for = |call_id: &str| -> String {
        last_main
            .items
            .iter()
            .find_map(|item| match item {
                ModelItem::ToolResult {
                    call_id: id,
                    content,
                    ..
                } if id == call_id => Some(content.clone()),
                _ => None,
            })
            .unwrap_or_default()
    };

    assert!(
        result_for("c-wait-1").contains("ALPHA_REPORT_TURN_1"),
        "首次 wait_all 应领取第 1 轮报告: {}",
        result_for("c-wait-1")
    );
    assert!(
        !result_for("c-wait-empty").contains("/root/alpha"),
        "二次 wait_all 应过滤已完成且已交付的 alpha: {}",
        result_for("c-wait-empty")
    );
    assert!(
        result_for("c-wait-explicit").contains("/root/alpha"),
        "显式 targets 仍应返回已完成的 alpha: {}",
        result_for("c-wait-explicit")
    );
    assert!(
        !result_for("c-wait-idle").contains("/root/alpha"),
        "仅 resume 到 idle 尚未发输入时 wait_all 仍应过滤 alpha: {}",
        result_for("c-wait-idle")
    );
    assert!(
        result_for("c-wait-2").contains("ALPHA_REPORT_TURN_2"),
        "send_input 唤醒后 wait_all 必须重新纳入并交付第 2 轮报告: {}",
        result_for("c-wait-2")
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

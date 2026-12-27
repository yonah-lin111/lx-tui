use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::Connection;

use crate::db::{Database, UsageAgent, UsagePurpose, UsageQuery};

use super::{WorkspaceMatcher, antigravity, claude, codex, opencode, pricing};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("lx-tui-usage-ext-test-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn approx_eq(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn claude_scanner_dedups_streaming_chunks_handles_subagents_and_1h_cache() {
    let dir = TempDir::new().expect("tempdir");
    let proj = dir.path().join("projects").join("demo");
    let sub = proj.join("sess-1").join("subagents");
    fs::create_dir_all(&sub).expect("mkdir subagents");

    let main_log = proj.join("sess-1.jsonl");
    // 同 message.id 两条：第一条无 stop_reason，第二条带 stop_reason 与更大 output。
    let main_content = [
        r#"{"type":"assistant","sessionId":"sess-1","timestamp":"2026-12-20T10:00:00Z","message":{"id":"msg_01","model":"claude-sonnet-4-6","stop_reason":null,"usage":{"input_tokens":100,"output_tokens":20,"cache_read_input_tokens":500,"cache_creation_input_tokens":0}}}"#,
        r#"{"type":"assistant","sessionId":"sess-1","timestamp":"2026-12-20T10:00:01Z","message":{"id":"msg_01","model":"claude-sonnet-4-6","stop_reason":"end_turn","usage":{"input_tokens":100,"output_tokens":80,"cache_read_input_tokens":500,"cache_creation_input_tokens":200,"cache_creation":{"ephemeral_1h_input_tokens":100}}}}"#,
    ]
    .join("\n");
    fs::write(&main_log, main_content).expect("write main log");

    let sub_log = sub.join("agent-1.jsonl");
    let sub_content = r#"{"type":"assistant","sessionId":"sess-1","timestamp":"2026-12-20T10:00:02Z","message":{"id":"msg_sub","model":"claude-haiku-4-5-20251001","stop_reason":"end_turn","usage":{"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":1000,"cache_creation_input_tokens":0}}}"#;
    fs::write(&sub_log, sub_content).expect("write sub log");

    let out = claude::scan_from_root(dir.path(), &HashMap::new(), &WorkspaceMatcher::default());
    assert_eq!(out.rows.len(), 2, "主会话去重后 1 条 + subagent 1 条");
    assert_eq!(out.cursors.len(), 2);

    let main_row = out
        .rows
        .iter()
        .find(|r| r.insert.external_id == "ext:claude:msg_01")
        .expect("main row");
    assert_eq!(main_row.agent, UsageAgent::ClaudeCode);
    assert_eq!(main_row.insert.purpose, UsagePurpose::Chat);
    // fresh(100) + cache_read(500) + cache_write(200) = 800
    assert_eq!(main_row.insert.tokens.input, 800);
    assert_eq!(main_row.insert.tokens.output, 80);
    // claude-sonnet-4-6: in=3, out=15, cr=0.30, cw=3.75 (100*1 + 100*1.6 = 260 计费写缓存)
    let expected_cost = (100.0 * 3.0 + 80.0 * 15.0 + 500.0 * 0.30 + 260.0 * 3.75) / 1_000_000.0;
    assert!(approx_eq(
        main_row.insert.rates.total_cost_usd.expect("cost"),
        expected_cost
    ));

    let sub_row = out
        .rows
        .iter()
        .find(|r| r.insert.external_id == "ext:claude:msg_sub")
        .expect("sub row");
    assert_eq!(sub_row.insert.purpose, UsagePurpose::Subagent);
    assert_eq!(sub_row.insert.tokens.input, 1000);

    // 游标命中时跳过重复扫描。
    let cursor_map: HashMap<_, _> = out
        .cursors
        .into_iter()
        .map(|c| (c.source_path.clone(), c))
        .collect();
    let second = claude::scan_from_root(dir.path(), &cursor_map, &WorkspaceMatcher::default());
    assert!(second.rows.is_empty());
}

#[test]
fn codex_scanner_handles_last_usage_delta_dedup_and_long_context_fast_pricing() {
    let dir = TempDir::new().expect("tempdir");
    let sess_dir = dir
        .path()
        .join("sessions")
        .join("2026")
        .join("12")
        .join("20");
    fs::create_dir_all(&sess_dir).expect("mkdir");
    let log_path = sess_dir.join("rollout-abc.jsonl");

    let lines = [
        r#"{"type":"session_meta","timestamp":"2026-12-20T12:00:00Z","payload":{"id":"thread-1","cwd":"/tmp/ws"}}"#,
        r#"{"type":"turn_context","payload":{"model":"openai/gpt-6.2-sol-2026-11-01","service_tier":"fast"}}"#,
        // 第 1 次有效 token_count：300k 总输入（>272k 长上下文）+ fast(2x)
        r#"{"type":"event_msg","timestamp":"2026-12-20T12:00:05Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":300000,"cached_input_tokens":100000,"output_tokens":1000,"reasoning_output_tokens":200,"total_tokens":301000},"last_token_usage":{"input_tokens":300000,"cached_input_tokens":100000,"output_tokens":1000,"reasoning_output_tokens":200,"total_tokens":301000}}}}"#,
        // 重复 total 快照 -> 必须跳过
        r#"{"type":"event_msg","timestamp":"2026-12-20T12:00:06Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":300000,"cached_input_tokens":100000,"output_tokens":1000,"reasoning_output_tokens":200,"total_tokens":301000},"last_token_usage":{"input_tokens":300000,"cached_input_tokens":100000,"output_tokens":1000,"reasoning_output_tokens":200,"total_tokens":301000}}}}"#,
        // 第 2 次仅含 total_token_usage -> 走差值计算 (input delta=5000, cached delta=2000, output delta=500)
        r#"{"type":"event_msg","timestamp":"2026-12-20T12:00:10Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":305000,"cached_input_tokens":102000,"output_tokens":1500,"reasoning_output_tokens":200,"total_tokens":306500}}}}"#,
    ]
    .join("\n");
    fs::write(&log_path, lines).expect("write codex log");

    let out = codex::scan_from_root(dir.path(), &HashMap::new(), &WorkspaceMatcher::default());
    assert_eq!(out.rows.len(), 2, "重复 total 快照应被过滤");

    let first = &out.rows[0];
    assert_eq!(first.insert.model, "gpt-6.2-sol");
    assert_eq!(first.insert.tokens.input, 300_000);
    assert_eq!(first.insert.tokens.cache_read, 100_000);
    // gpt-6.2-sol: in=2, out=10, cr=0.10; >272k => in/cr*2, out*1.5; fast => *2
    // billable_in=200k => 200k*2*2*2/1e6 = 1.6; cr=100k => 100k*0.1*2*2/1e6 = 0.04; out=1000 => 1000*10*1.5*2/1e6 = 0.03
    let expected_first = 1.6 + 0.04 + 0.03;
    assert!(approx_eq(
        first.insert.rates.total_cost_usd.expect("first cost"),
        expected_first
    ));

    let second = &out.rows[1];
    assert_eq!(second.insert.tokens.input, 5_000);
    assert_eq!(second.insert.tokens.cache_read, 2_000);
    assert_eq!(second.insert.tokens.output, 500);
}

#[test]
fn opencode_scanner_reads_mixed_v1_v2_readonly_and_prefers_reported_cost() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("opencode.db");
    let conn = Connection::open(&db_path).expect("create opencode db");
    conn.execute_batch(
        r#"
        CREATE TABLE session (id TEXT PRIMARY KEY, directory TEXT, time_updated INTEGER);
        CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT, time_created INTEGER, time_updated INTEGER);
        CREATE TABLE session_v2 (id TEXT PRIMARY KEY, directory TEXT, time_updated INTEGER);
        CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, data TEXT, time_created INTEGER, time_updated INTEGER);

        INSERT INTO session VALUES ('s1', '/tmp/p1', 1000);
        INSERT INTO session_v2 VALUES ('s1', '/tmp/p1', 2000);

        -- 同 id 同时存在于 V1 与 V2，V2 优先
        INSERT INTO message VALUES ('m1', 's1', '{"role":"assistant","modelID":"claude-sonnet-4-6","providerID":"anthropic","cost":0.01,"tokens":{"input":10,"output":10,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1000,"completed":1500}}', 1000, 1500);
        INSERT INTO session_message VALUES ('m1', 's1', 'assistant', '{"modelID":"claude-sonnet-4-6","providerID":"anthropic","cost":0.25,"tokens":{"input":100,"output":40,"reasoning":20,"cache":{"read":300,"write":50}},"time":{"created":1000,"completed":1800}}', 1000, 1800);

        -- 仅 V1 的已完成消息（无实报 cost -> 走目录计费）
        INSERT INTO message VALUES ('m2', 's1', '{"role":"assistant","modelID":"gpt-4o","providerID":"openai","cost":0,"tokens":{"input":1000,"output":500,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":2000,"completed":2600}}', 2000, 2600);

        -- 未完成消息（缺 time.completed -> 跳过）
        INSERT INTO session_message VALUES ('m3', 's1', 'assistant', '{"modelID":"gpt-4o","tokens":{"input":100,"output":10},"time":{"created":3000}}', 3000, 3000);
        "#,
    )
    .expect("seed opencode db");
    drop(conn);

    let out = opencode::scan_from_db_path(&db_path, &HashMap::new(), &WorkspaceMatcher::default());
    assert_eq!(out.rows.len(), 2, "m1(V2优先去重) + m2(V1)，m3 未完成跳过");

    let m1 = out
        .rows
        .iter()
        .find(|r| r.insert.external_id == "ext:opencode:s1:m1")
        .expect("m1");
    // fresh(100) + cr(300) + cw(50) = 450; output(40) + reasoning(20) = 60
    assert_eq!(m1.insert.tokens.input, 450);
    assert_eq!(m1.insert.tokens.output, 60);
    assert!(approx_eq(
        m1.insert.rates.total_cost_usd.expect("cost"),
        0.25
    ));
    assert_eq!(m1.insert.duration_ms, Some(800));

    let m2 = out
        .rows
        .iter()
        .find(|r| r.insert.external_id == "ext:opencode:s1:m2")
        .expect("m2");
    // gpt-4o: 1000*2.5/1e6 + 500*10/1e6 = 0.0075
    assert!(approx_eq(
        m2.insert.rates.total_cost_usd.expect("cost"),
        0.0075
    ));
}

#[test]
fn antigravity_scanner_dedups_roots_recovers_protobuf_model_and_applies_aliases() {
    let dir = TempDir::new().expect("tempdir");
    let cli_root = dir.path().join("antigravity-cli");
    let std_root = dir.path().join("antigravity");
    let cli_log_dir = cli_root
        .join("brain")
        .join("sid-1")
        .join(".system_generated")
        .join("logs");
    let std_log_dir = std_root
        .join("brain")
        .join("sid-1")
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&cli_log_dir).expect("mkdir cli");
    fs::create_dir_all(&std_log_dir).expect("mkdir std");
    fs::create_dir_all(cli_root.join("conversations")).expect("mkdir conv");

    // 写入双目录同 session_id（优先 cli_root，std_root 被去重忽略）。
    let cli_transcript = [
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":100,"output_tokens":50,"cache_read_tokens":200,"timestamp":1700000000}"#,
        // 同 step_index=1 后写覆盖前写
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":1000,"output_tokens":200,"cache_read_tokens":400,"timestamp":1700000001}"#,
        // step_index=2 未知模型 -> unknown ($0)
        r#"{"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","model":"mystery-internal","input_tokens":500,"output_tokens":100,"timestamp":1700000002}"#,
    ]
    .join("\n");
    fs::write(cli_log_dir.join("transcript_full.jsonl"), cli_transcript).expect("write cli");
    fs::write(
        std_log_dir.join("transcript_full.jsonl"),
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-4-neon","input_tokens":9999,"output_tokens":9999,"timestamp":1700000009}"#,
    )
    .expect("write std");

    // 构造原生 conversations/sid-1.db：step 1 引用 gen_metadata idx=7，模型为 gemini-4-hydrogen-orchestrator -> 回退 gemini-4-hydrogen。
    let native_db = cli_root.join("conversations").join("sid-1.db");
    let conn = Connection::open(&native_db).expect("open native");
    conn.execute_batch(
        r#"
        CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, status INTEGER, metadata BLOB);
        CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);
        "#,
    )
    .expect("schema");
    // StepMetadata: tag 20 (len-delimited, varint [0xA2, 0x01]) -> tag 3 (varint 7)
    let step_meta: Vec<u8> = vec![0xA2, 0x01, 2, (3 << 3), 7];
    // gen_metadata: tag 1 (len-delimited) -> tag 21 (string, varint [0xAA, 0x01])
    let model_bytes = b"gemini-4-hydrogen-orchestrator";
    let mut inner = vec![0xAA, 0x01, model_bytes.len() as u8];
    inner.extend_from_slice(model_bytes);
    let mut gen_data = vec![(1u8 << 3) | 2, inner.len() as u8];
    gen_data.extend_from_slice(&inner);
    conn.execute(
        "INSERT INTO steps (idx, step_type, status, metadata) VALUES (1, 15, 3, ?1)",
        [&step_meta],
    )
    .expect("insert step");
    conn.execute(
        "INSERT INTO gen_metadata (idx, data) VALUES (7, ?1)",
        [&gen_data],
    )
    .expect("insert gen_metadata");
    drop(conn);

    let roots = vec![cli_root.join("brain"), std_root.join("brain")];
    let out = antigravity::scan_from_roots(&roots, &HashMap::new());
    assert_eq!(
        out.rows.len(),
        2,
        "同 session_id 不双计，step 1 与 step 2 共 2 条"
    );

    let s1 = out
        .rows
        .iter()
        .find(|r| r.insert.external_id == "ext:agy:sid-1:1")
        .expect("step 1");
    assert_eq!(s1.insert.model, "gemini-4-hydrogen");
    // fresh(1000) + cr(400) = 1400
    assert_eq!(s1.insert.tokens.input, 1400);
    assert_eq!(s1.insert.tokens.output, 200);
    // gemini-4-hydrogen: in=1.50, out=7.50, cr=0.075
    let expected = (1000.0 * 1.50 + 200.0 * 7.50 + 400.0 * 0.075) / 1_000_000.0;
    assert!(approx_eq(
        s1.insert.rates.total_cost_usd.expect("cost"),
        expected
    ));

    let s2 = out
        .rows
        .iter()
        .find(|r| r.insert.external_id == "ext:agy:sid-1:2")
        .expect("step 2");
    assert!(approx_eq(
        s2.insert.rates.total_cost_usd.expect("unknown=0"),
        0.0
    ));

    // 验证写入主库与按 agent 查询端到端打通。
    let db = Database::open_in_memory().expect("db");
    db.upsert_external_usage_batch(&out.rows, &out.cursors)
        .expect("upsert");
    let stats = db.usage_agent_stats(&UsageQuery::default()).expect("stats");
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].agent, "antigravity");
    assert_eq!(stats[0].request_count, 2);
}

#[test]
fn antigravity_model_aliases_and_effort_stripping() {
    assert_eq!(
        pricing::resolve_antigravity_model("gemini-4-hydrogen-orchestrator"),
        "gemini-4-hydrogen"
    );
    assert_eq!(
        pricing::resolve_antigravity_model("gemini-flash-worker-agy"),
        "gemini-4-hydrogen"
    );
    assert_eq!(
        pricing::resolve_antigravity_model("gemini-3.5-flash-tiered-high"),
        "gemini-3.5-flash"
    );
    let _ = PathBuf::new();
}

#[test]
fn claude_scanner_resumes_from_byte_offset_on_file_append() {
    use std::io::Write;

    let dir = TempDir::new().expect("tempdir");
    let proj = dir.path().join("projects").join("append-demo");
    fs::create_dir_all(&proj).expect("mkdir");
    let log = proj.join("s1.jsonl");
    let first_line = "{\"type\":\"assistant\",\"sessionId\":\"s1\",\"timestamp\":\"2026-12-20T10:00:00Z\",\"message\":{\"id\":\"m1\",\"model\":\"claude-sonnet-4-6\",\"stop_reason\":\"end_turn\",\"usage\":{\"input_tokens\":10,\"output_tokens\":20,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0}}}\n";
    fs::write(&log, first_line).expect("write first");

    let out1 = claude::scan_from_root(dir.path(), &HashMap::new(), &WorkspaceMatcher::default());
    assert_eq!(out1.rows.len(), 1);
    assert!(out1.cursors[0].cursor_text.starts_with("offset:"));

    // 追加第 2 行：仅应解析新增的第 2 条，不重扫第 1 行。
    let mut f = fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .expect("open append");
    writeln!(
        f,
        "{{\"type\":\"assistant\",\"sessionId\":\"s1\",\"timestamp\":\"2026-12-20T10:01:00Z\",\"message\":{{\"id\":\"m2\",\"model\":\"claude-sonnet-4-6\",\"stop_reason\":\"end_turn\",\"usage\":{{\"input_tokens\":30,\"output_tokens\":40,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0}}}}}}"
    )
    .expect("append second");
    drop(f);

    let cursor_map: HashMap<_, _> = out1
        .cursors
        .into_iter()
        .map(|c| (c.source_path.clone(), c))
        .collect();
    let out2 = claude::scan_from_root(dir.path(), &cursor_map, &WorkspaceMatcher::default());
    assert_eq!(out2.rows.len(), 1, "增量续读只产出新追加的 m2");
    assert_eq!(out2.rows[0].insert.external_id, "ext:claude:m2");
}

#[test]
fn opencode_scanner_uses_watermark_for_incremental_updates() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("opencode.db");
    let conn = Connection::open(&db_path).expect("open");
    conn.execute_batch(
        r#"
        CREATE TABLE session_v2 (id TEXT PRIMARY KEY, directory TEXT, time_updated INTEGER);
        CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, data TEXT, time_created INTEGER, time_updated INTEGER);
        INSERT INTO session_v2 VALUES ('s1', '/tmp/p1', 1000);
        INSERT INTO session_message VALUES ('m1', 's1', 'assistant', '{"modelID":"gpt-4o","providerID":"openai","cost":0.01,"tokens":{"input":10,"output":20,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1000,"completed":1100}}', 1000, 1100);
        "#,
    )
    .expect("seed");
    drop(conn);

    let out1 = opencode::scan_from_db_path(&db_path, &HashMap::new(), &WorkspaceMatcher::default());
    assert_eq!(out1.rows.len(), 1);
    assert_eq!(out1.cursors[0].cursor_text, "watermark:1100");

    // 写入一条 time_updated 更大的新消息。
    let conn = Connection::open(&db_path).expect("reopen");
    conn.execute(
        "INSERT INTO session_message VALUES ('m2', 's1', 'assistant', '{\"modelID\":\"gpt-4o\",\"providerID\":\"openai\",\"cost\":0.02,\"tokens\":{\"input\":50,\"output\":60,\"reasoning\":0,\"cache\":{\"read\":0,\"write\":0}},\"time\":{\"created\":2000,\"completed\":2200}}', 2000, 2200)",
        [],
    )
    .expect("insert m2");
    drop(conn);

    let cursor_map: HashMap<_, _> = out1
        .cursors
        .into_iter()
        .map(|c| (c.source_path.clone(), c))
        .collect();
    let out2 = opencode::scan_from_db_path(&db_path, &cursor_map, &WorkspaceMatcher::default());
    assert!(
        out2.rows
            .iter()
            .any(|r| r.insert.external_id == "ext:opencode:s1:m2"),
        "水位过滤后必须包含新增的 m2"
    );
    assert_eq!(out2.cursors[0].cursor_text, "watermark:2200");
}

#[test]
fn opencode_watermark_does_not_skip_incomplete_message_that_finishes_later() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("opencode.db");
    let conn = Connection::open(&db_path).expect("open");
    conn.execute_batch(
        r#"
        CREATE TABLE session_v2 (id TEXT PRIMARY KEY, directory TEXT, time_updated INTEGER);
        CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, data TEXT, time_created INTEGER, time_updated INTEGER);
        INSERT INTO session_v2 VALUES ('s1', '/tmp/p1', 2000);
        -- m_inc 未完成（time_updated=1500），m_done 已完成（time_updated=2000）
        INSERT INTO session_message VALUES ('m_inc', 's1', 'assistant', '{"modelID":"gpt-4o","providerID":"openai","cost":0.01,"tokens":{"input":10,"output":20,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1400}}', 1400, 1500);
        INSERT INTO session_message VALUES ('m_done', 's1', 'assistant', '{"modelID":"gpt-4o","providerID":"openai","cost":0.02,"tokens":{"input":30,"output":40,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1800,"completed":2000}}', 1800, 2000);
        "#,
    )
    .expect("seed");
    drop(conn);

    let out1 = opencode::scan_from_db_path(&db_path, &HashMap::new(), &WorkspaceMatcher::default());
    assert_eq!(out1.rows.len(), 1);
    assert_eq!(out1.rows[0].insert.external_id, "ext:opencode:s1:m_done");
    // 水位被钳制在未完成消息之前（1499），绝不越过 1500。
    assert_eq!(out1.cursors[0].cursor_text, "watermark:1499");

    // 随后 m_inc 变为完成态（即便 time_updated 仍 <= 2000）也能被下次扫描捕获。
    let conn = Connection::open(&db_path).expect("reopen");
    conn.execute(
        "UPDATE session_message SET data = '{\"modelID\":\"gpt-4o\",\"providerID\":\"openai\",\"cost\":0.01,\"tokens\":{\"input\":10,\"output\":20,\"reasoning\":0,\"cache\":{\"read\":0,\"write\":0}},\"time\":{\"created\":1400,\"completed\":1600}}', time_updated = 1600 WHERE id = 'm_inc'",
        [],
    )
    .expect("complete m_inc");
    drop(conn);

    let cursor_map: HashMap<_, _> = out1
        .cursors
        .into_iter()
        .map(|c| (c.source_path.clone(), c))
        .collect();
    let out2 = opencode::scan_from_db_path(&db_path, &cursor_map, &WorkspaceMatcher::default());
    assert!(
        out2.rows
            .iter()
            .any(|r| r.insert.external_id == "ext:opencode:s1:m_inc"),
        "延迟完成的 m_inc 不得被水位跳过"
    );
    assert_eq!(out2.cursors[0].cursor_text, "watermark:2000");
}

#[test]
fn claude_partial_json_line_ending_in_nested_brace_does_not_drop_record() {
    use std::io::Write;

    let dir = TempDir::new().expect("tempdir");
    let proj = dir.path().join("projects").join("partial-demo");
    fs::create_dir_all(&proj).expect("mkdir");
    let log = proj.join("s1.jsonl");
    // 半截行恰好以嵌套对象的 `}` 结尾但无换行且不是完整 JSON。
    let partial = "{\"type\":\"assistant\",\"sessionId\":\"s1\",\"timestamp\":\"2026-12-20T10:00:00Z\",\"message\":{\"id\":\"m_part\",\"model\":\"claude-sonnet-4-6\",\"stop_reason\":\"end_turn\",\"usage\":{\"input_tokens\":10,\"output_tokens\":25}";
    fs::write(&log, partial).expect("write partial");

    let out1 = claude::scan_from_root(dir.path(), &HashMap::new(), &WorkspaceMatcher::default());
    assert!(out1.rows.is_empty());
    assert_eq!(out1.cursors[0].cursor_text, "offset:0");

    // 补全该行剩余字节并换行。
    let mut f = fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .expect("open append");
    writeln!(f, "}}}}").expect("finish line");
    drop(f);

    let cursor_map: HashMap<_, _> = out1
        .cursors
        .into_iter()
        .map(|c| (c.source_path.clone(), c))
        .collect();
    let out2 = claude::scan_from_root(dir.path(), &cursor_map, &WorkspaceMatcher::default());
    assert_eq!(out2.rows.len(), 1);
    assert_eq!(out2.rows[0].insert.external_id, "ext:claude:m_part");
}

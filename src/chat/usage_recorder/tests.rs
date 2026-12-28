//! `usage_recorder` 单元测试：验证增量 Usage 合并、5 类用途推导、3 类终态映射、单价成本计算与流式自动落库。

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use crate::chat::agent::AgentRole;
use crate::chat::client::{run_stream_with_log, uncancellable};
use crate::chat::events::{ChatTurn, PartDelta, PartKind};
use crate::db::Database;
use crate::db::chat::ModelSnapshot;
use crate::db::usage::UsageQuery;

fn sample_request(purpose: RequestPurpose) -> ChatRequest {
    ChatRequest {
        turns: vec![ChatTurn {
            role: "user".to_string(),
            text: "hello".to_string(),
            reasoning_metadata: None,
        }],
        items: Vec::new(),
        model: ModelSnapshot {
            provider: "anthropic".to_string(),
            model: "claude-sonnet-4-5".to_string(),
            variant: None,
        },
        variant_params: None,
        purpose,
        system_prompt: None,
        tools: Arc::new(Vec::new()),
        cache: Default::default(),
    }
}

fn approx_eq(actual: Option<f64>, expected: f64) {
    let val = actual.expect("expected Some(f64)");
    assert!(
        (val - expected).abs() < 1e-9,
        "expected {expected}, got {val}"
    );
}

#[test]
fn extract_step_usage_merges_split_frames_and_overwrites_non_none_fields() {
    assert_eq!(extract_step_usage(&[]), Usage::default());

    let deltas = vec![
        ChatDelta::Part(PartDelta {
            kind: PartKind::Text,
            text: "hello".to_string(),
            metadata: None,
        }),
        ChatDelta::Usage(Usage {
            input: Some(1_200),
            output: None,
            cache_read: Some(800),
            cache_write: Some(100),
            reasoning: None,
            reported_cost_nano_usd: None,
        }),
        ChatDelta::Usage(Usage {
            input: None,
            output: Some(350),
            cache_read: None,
            cache_write: None,
            reasoning: None,
            reported_cost_nano_usd: None,
        }),
        ChatDelta::Usage(Usage {
            input: None,
            output: Some(420),
            cache_read: Some(850),
            cache_write: None,
            reasoning: None,
            reported_cost_nano_usd: None,
        }),
    ];

    assert_eq!(
        extract_step_usage(&deltas),
        Usage {
            input: Some(1_200),
            output: Some(420),
            cache_read: Some(850),
            cache_write: Some(100),
            reasoning: None,
            reported_cost_nano_usd: None,
        }
    );
}

#[test]
fn resolve_purpose_covers_all_five_categories_and_prioritizes_compaction() {
    let chat_req = sample_request(RequestPurpose::Chat);
    let exec_req = sample_request(RequestPurpose::ExecTurn);
    let subagent_req = sample_request(RequestPurpose::Subagent(AgentRole::Explorer));
    let compact_req = sample_request(RequestPurpose::CompactSummary);

    // 1. Chat：主会话与 CLI exec 均归入 Chat。
    assert_eq!(
        resolve_purpose(
            &StreamLog {
                kind: "chat",
                ..StreamLog::default()
            },
            &chat_req
        ),
        UsagePurpose::Chat
    );
    assert_eq!(
        resolve_purpose(
            &StreamLog {
                kind: "exec",
                ..StreamLog::default()
            },
            &exec_req
        ),
        UsagePurpose::Chat
    );

    // 2. Subagent：通过 log.kind == "subagent" 或 RequestPurpose::Subagent 识别。
    assert_eq!(
        resolve_purpose(
            &StreamLog {
                kind: "subagent",
                ..StreamLog::default()
            },
            &chat_req
        ),
        UsagePurpose::Subagent
    );
    assert_eq!(
        resolve_purpose(
            &StreamLog {
                kind: "chat",
                ..StreamLog::default()
            },
            &subagent_req
        ),
        UsagePurpose::Subagent
    );

    // 3. Compaction：手动压缩（log.kind == "compact"）与子代理自动压缩（log.kind == "subagent" + RequestPurpose::CompactSummary）。
    assert_eq!(
        resolve_purpose(
            &StreamLog {
                kind: "compact",
                ..StreamLog::default()
            },
            &chat_req
        ),
        UsagePurpose::Compaction
    );
    assert_eq!(
        resolve_purpose(
            &StreamLog {
                kind: "subagent",
                ..StreamLog::default()
            },
            &compact_req
        ),
        UsagePurpose::Compaction
    );

    // 4. Title：会话标题与提示词模板块标题生成（真实调用链中 request.purpose 为 CompactSummary）。
    assert_eq!(
        resolve_purpose(
            &StreamLog {
                kind: "title",
                ..StreamLog::default()
            },
            &compact_req
        ),
        UsagePurpose::Title
    );
    assert_eq!(
        resolve_purpose(
            &StreamLog {
                kind: "title_block",
                ..StreamLog::default()
            },
            &compact_req
        ),
        UsagePurpose::Title
    );

    // 5. Recap：轮次摘要生成（真实调用链中 request.purpose 为 CompactSummary）。
    assert_eq!(
        resolve_purpose(
            &StreamLog {
                kind: "recap",
                ..StreamLog::default()
            },
            &compact_req
        ),
        UsagePurpose::Recap
    );
}

#[test]
fn resolve_status_maps_complete_cancelled_and_failed() {
    assert_eq!(
        resolve_status(&StopReason::Complete),
        (UsageStatus::Success, None)
    );
    assert_eq!(
        resolve_status(&StopReason::Cancelled),
        (UsageStatus::Aborted, None)
    );
    assert_eq!(
        resolve_status(&StopReason::Failed {
            code: "http 429 · rate limit".to_string()
        }),
        (
            UsageStatus::Error,
            Some("http 429 · rate limit".to_string())
        )
    );
}

#[test]
fn record_stream_to_db_resolves_workspace_and_computes_pricing_or_null_costs() {
    let db = Database::open_in_memory().expect("in-memory db");
    let workspace = PathBuf::from("/tmp/lx-usage-recorder-ws");
    db.trust_workspace(&workspace, "Recorder Workspace")
        .expect("trust workspace");
    let model = ModelSnapshot {
        provider: "anthropic".to_string(),
        model: "claude-sonnet-4-5".to_string(),
        variant: None,
    };
    let turn = db
        .begin_turn(&workspace, None, "build dashboard", &model)
        .expect("begin turn");

    let log = StreamLog {
        kind: "chat",
        session_id: Some(turn.session_id.clone()),
        turn_index: Some(turn.turn_index),
        ..StreamLog::default()
    };
    let request = sample_request(RequestPurpose::Chat);
    let deltas = vec![
        ChatDelta::Usage(Usage {
            input: Some(10_000),
            output: None,
            cache_read: Some(6_000),
            cache_write: Some(1_000),
            reasoning: None,
            reported_cost_nano_usd: None,
        }),
        ChatDelta::Usage(Usage {
            input: None,
            output: Some(2_000),
            cache_read: None,
            cache_write: None,
            reasoning: None,
            reported_cost_nano_usd: None,
        }),
    ];
    let pricing = ModelPricing {
        input: Some(3.0),
        output: Some(15.0),
        cache_read: Some(0.3),
        cache_write: Some(3.75),
        tiers: Vec::new(),
    };

    record_stream_to_db(
        &db,
        &log,
        &request,
        &deltas,
        &StopReason::Complete,
        1_850,
        Some(pricing),
    )
    .expect("record priced stream");

    // 第二条请求：无单价 + 失败状态。
    let failed_log = StreamLog {
        kind: "title",
        session_id: Some(turn.session_id.clone()),
        ..StreamLog::default()
    };
    record_stream_to_db(
        &db,
        &failed_log,
        &request,
        &[],
        &StopReason::Failed {
            code: "http 503".to_string(),
        },
        420,
        None,
    )
    .expect("record unpriced failed stream");

    let page = db
        .usage_logs(&UsageQuery::default(), 1, 10)
        .expect("query usage logs");
    assert_eq!(page.total, 2);

    let priced_row = page
        .rows
        .iter()
        .find(|row| row.purpose == UsagePurpose::Chat)
        .expect("chat row");
    assert_eq!(
        priced_row.session_id.as_deref(),
        Some(turn.session_id.as_str())
    );
    assert!(
        priced_row.workspace_id.is_some(),
        "workspace_id 应自动从 agent_session 反查补齐"
    );
    assert_eq!(
        priced_row.tokens,
        UsageTokens {
            input: 10_000,
            output: 2_000,
            cache_read: 6_000,
            cache_write: 1_000,
        }
    );
    // fresh_input = 10_000 - 6_000 - 1_000 = 3_000 -> $0.009
    approx_eq(priced_row.rates.input_cost_usd, 0.009);
    // output = 2_000 -> $0.030
    approx_eq(priced_row.rates.output_cost_usd, 0.030);
    // cache_read = 6_000 -> $0.0018
    approx_eq(priced_row.rates.cache_read_cost_usd, 0.0018);
    // cache_write = 1_000 -> $0.00375
    approx_eq(priced_row.rates.cache_write_cost_usd, 0.00375);
    approx_eq(priced_row.rates.total_cost_usd, 0.04455);
    assert_eq!(priced_row.duration_ms, Some(1_850));
    assert_eq!(priced_row.status, UsageStatus::Success);
    assert_eq!(priced_row.error_message, None);

    let unpriced_row = page
        .rows
        .iter()
        .find(|row| row.purpose == UsagePurpose::Title)
        .expect("title row");
    assert_eq!(unpriced_row.rates, UsageRates::default());
    assert_eq!(unpriced_row.status, UsageStatus::Error);
    assert_eq!(unpriced_row.error_message.as_deref(), Some("http 503"));
}

#[test]
fn run_stream_with_log_automatically_persists_usage_log_when_test_db_is_set() {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_dir = std::env::temp_dir().join(format!(
        "lx-usage-stream-test-{nanos:x}-{}",
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let db_path = temp_dir.join("lx.db");

    // 启动本地一次性 SSE 服务模拟 Anthropic 流式返回。
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock sse server");
    let addr = listener.local_addr().expect("local addr");
    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let sse_body = concat!(
                "event: message_start\n",
                "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":50,\"cache_read_input_tokens\":7,\"cache_creation_input_tokens\":3}}}\n\n",
                "event: message_delta\n",
                "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}\n\n",
                "event: message_stop\n",
                "data: {\"type\":\"message_stop\"}\n\n"
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse_body.len(),
                sse_body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });

    let base_url = format!("http://{addr}/v1");
    let log = StreamLog {
        kind: "chat",
        session_id: Some("ses-live-stream".to_string()),
        ..StreamLog::default()
    };
    let request = sample_request(RequestPurpose::Chat);

    with_test_db_path(&db_path, || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        rt.block_on(async {
            let (_tx, cancel) = uncancellable();
            let outcome = run_stream_with_log(
                "anthropic",
                &base_url,
                Some("sk-test"),
                Duration::from_secs(5),
                request,
                &log,
                cancel,
                |_| {},
            )
            .await;
            assert_eq!(outcome.stop, StopReason::Complete);
        });
    });

    let _ = server.join();

    let db = Database::open(&db_path).expect("open test db");
    let page = db
        .usage_logs(&UsageQuery::default(), 1, 10)
        .expect("query usage logs");
    assert_eq!(page.total, 1);
    let row = &page.rows[0];
    assert_eq!(row.session_id.as_deref(), Some("ses-live-stream"));
    assert_eq!(row.purpose, UsagePurpose::Chat);
    assert_eq!(row.provider, "anthropic");
    assert_eq!(row.model, "claude-sonnet-4-5");
    assert_eq!(
        row.tokens,
        UsageTokens {
            input: 60,
            output: 9,
            cache_read: 7,
            cache_write: 3,
        }
    );
    assert_eq!(row.status, UsageStatus::Success);
    assert!(row.duration_ms.is_some_and(|d| d >= 0));

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn opencode_go_uses_allowance_when_cost_is_zero_and_falls_back_to_catalog_pricing_for_paid_models()
{
    use crate::chat::transport::StreamDecoder;

    // 1. OpenCode Go 返回 cost: 0 + opencode.allowance: 0.0042 -> 优先提取 allowance。
    let mut dec = crate::chat::transport::openai::Decoder::default();
    let deltas = dec
        .decode_frame(
            r#"{"choices":[],"usage":{"prompt_tokens":18371,"completion_tokens":62,"prompt_tokens_details":{"cached_tokens":10240},"cost":0,"opencode":{"allowance":0.0042}}}"#,
        )
        .expect("decode opencode-go usage");
    let usage = extract_step_usage(&deltas);
    assert_eq!(usage.reported_cost_nano_usd, Some(4_200_000));

    // 2. OpenCode Go 仅返回 cost: 0（无 allowance）且模型有正数目录单价 -> 回退按目录单价计算。
    let mut req = sample_request(RequestPurpose::Chat);
    req.model.provider = "opencode-go".into();
    req.model.model = "deepseek-v4.1-flash".into();
    let pricing = ModelPricing {
        input: Some(0.15),
        output: Some(0.60),
        cache_read: Some(0.003),
        cache_write: None,
        tiers: Vec::new(),
    };
    let deltas_zero = vec![ChatDelta::Usage(Usage {
        input: Some(18_371),
        output: Some(62),
        cache_read: Some(10_240),
        cache_write: Some(0),
        reasoning: None,
        reported_cost_nano_usd: Some(0),
    })];
    let log = StreamLog::default();
    let insert = build_usage_log_insert(
        &log,
        &req,
        &deltas_zero,
        &StopReason::Complete,
        1_000,
        Some(pricing),
    );
    // fresh=8131 * 0.15 + cached=10240 * 0.003 + out=62 * 0.60 = 1287.57 / 1e6 = $0.00128757
    approx_eq(insert.rates.total_cost_usd, 0.001_287_57);

    // 3. OpenCode Go 免费模型（ModelPricing::zero()）仍保持 $0.00。
    let insert_free = build_usage_log_insert(
        &log,
        &req,
        &deltas_zero,
        &StopReason::Complete,
        1_000,
        Some(ModelPricing::zero()),
    );
    approx_eq(insert_free.rates.total_cost_usd, 0.0);

    // 4. 自定义 provider 指向 opencode.ai/zen/go 同样被识别为 Go 目标；
    // 但若模型不在 opencode-go 精确目录中（例如新上线免费模型只命中跨供应商兜底价），不允许回退为付费。
    assert!(is_opencode_go_target(
        "provider-custom",
        Some("https://opencode.ai/zen/go/v1")
    ));
    assert!(!is_opencode_go_target(
        "provider-custom",
        Some("https://opencode.ai/zen/v1")
    ));
    assert!(has_exact_opencode_go_positive_pricing(
        None,
        "opencode-go",
        "deepseek-v4.1-flash"
    ));
    assert!(!has_exact_opencode_go_positive_pricing(
        None,
        "opencode-go",
        "hypothetical-new-free-model-999"
    ));
    let insert_uncatalogued_free = build_usage_log_insert_inner(
        &log,
        &req,
        &deltas_zero,
        &StopReason::Complete,
        1_000,
        Some(ModelPricing {
            input: Some(1.0),
            output: Some(2.0),
            cache_read: Some(0.1),
            cache_write: None,
            tiers: Vec::new(),
        }),
        false,
    );
    approx_eq(insert_uncatalogued_free.rates.total_cost_usd, 0.0);
}

#[test]
fn record_stream_finish_invokes_on_usage_committed_after_db_write() {
    let dir = std::env::temp_dir().join(format!(
        "lx-usage-notify-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let db_path = dir.join("lx.db");
    let _db = crate::db::Database::open(&db_path).expect("open db");

    let notified = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let notified_cb = notified.clone();
    let db_path_cb = db_path.clone();
    let notifier = crate::chat::client::UsageCommittedNotifier::new(move |sid: &str| {
        // 回调触发时该条账目必须已落库可读（验证提交后通知顺序）。
        let db = crate::db::Database::open(&db_path_cb).expect("open in cb");
        let breakdown = db.session_family_cost_breakdown(sid).expect("breakdown");
        assert_eq!(breakdown.main.total_requests, 1);
        notified_cb.lock().expect("lock").push(sid.to_string());
    });

    let log = StreamLog {
        kind: "chat",
        session_id: Some("sess-notify-1".into()),
        on_usage_committed: Some(notifier),
        ..StreamLog::default()
    };
    let req = sample_request(RequestPurpose::Chat);
    let deltas = vec![ChatDelta::Usage(Usage {
        input: Some(1_000),
        output: Some(200),
        reported_cost_nano_usd: Some(50_000_000),
        ..Usage::default()
    })];

    let cost = with_test_db_path(db_path.clone(), || {
        record_stream_finish(&log, &req, None, &deltas, &StopReason::Complete, 500)
    });
    assert!(cost.is_some());
    assert_eq!(
        *notified.lock().expect("lock"),
        vec!["sess-notify-1".to_string()]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// B2：每个逻辑摘要请求（含单次摘要、多块摘要与失败的第 N 块）各自独立记为 `Compaction` 账目，
/// 不合并多次请求，也不丢失前 N-1 块已发生的真实用量。
#[test]
fn b2_each_logical_compact_summary_request_is_recorded_independently() {
    let db = Database::open_in_memory().expect("in-memory db");
    let workspace = PathBuf::from("/tmp/lx-usage-b2-ws");
    db.trust_workspace(&workspace, "B2 Workspace")
        .expect("trust workspace");
    let model = ModelSnapshot {
        provider: "google".to_string(),
        model: "gemini-4-neon".to_string(),
        variant: Some("medium".to_string()),
    };
    let turn = db
        .begin_turn(&workspace, None, "compact test", &model)
        .expect("begin turn");
    let log = StreamLog {
        kind: "chat",
        session_id: Some(turn.session_id.clone()),
        turn_index: Some(turn.turn_index),
        ..StreamLog::default()
    };
    let req = sample_request(RequestPurpose::CompactSummary);

    // 第 1 块成功、第 2 块失败（如超限），两条必须分别落库、互不覆盖。
    let chunk1_deltas = vec![ChatDelta::Usage(Usage {
        input: Some(45_421),
        output: Some(2_366),
        ..Usage::default()
    })];
    record_stream_to_db(
        &db,
        &log,
        &req,
        &chunk1_deltas,
        &StopReason::Complete,
        1_200,
        None,
    )
    .expect("record chunk 1");
    record_stream_to_db(
        &db,
        &log,
        &req,
        &[],
        &StopReason::Failed {
            code: "http 400 · context_length_exceeded".to_string(),
        },
        300,
        None,
    )
    .expect("record chunk 2 failure");

    let page = db
        .usage_logs(&UsageQuery::default(), 1, 10)
        .expect("query logs");
    assert_eq!(page.total, 2);
    assert!(
        page.rows
            .iter()
            .all(|row| row.purpose == UsagePurpose::Compaction)
    );
    assert!(page.rows.iter().any(|row| {
        row.status == UsageStatus::Success
            && row.tokens.input == 45_421
            && row.tokens.output == 2_366
    }));
    assert!(page.rows.iter().any(|row| {
        row.status == UsageStatus::Error
            && row
                .error_message
                .as_deref()
                .is_some_and(|m| m.contains("context_length_exceeded"))
    }));
}

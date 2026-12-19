//! Daemon HTTP + SSE 端到端集成测试：鉴权、双客户端实时扇出、原子审批仲裁、收藏同步与空闲/降载退出。

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;

use super::{DaemonServerConfig, start_server};
use crate::daemon::bus::decode_sse_data;
use crate::daemon::discovery::{base_url, health_check, read_service_info, request_drain};
use crate::daemon::protocol::{
    ActiveSessionsResponse, AttentionPrompt, AttentionReply, ClientTurnEnv, DaemonEvent,
    FavoriteRequest, FavoriteResponse, SessionSnapshotResponse,
};
use crate::db::Database;
use crate::db::chat::ModelSnapshot;

fn test_config(tag: &str, idle_timeout: Duration) -> (DaemonServerConfig, PathBuf) {
    let root = std::env::temp_dir().join(format!("lx-daemon-srv-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("mkdir");
    let cfg = DaemonServerConfig {
        db_path: root.join("lx.db"),
        daemon_dir: root.join("daemon"),
        idle_timeout,
        heartbeat_interval: Duration::from_secs(15),
        supervisor_tick: Duration::from_millis(30),
        attach_engine: false,
    };
    (cfg, root)
}

#[tokio::test]
async fn auth_rejects_missing_or_wrong_bearer_token() {
    let (cfg, root) = test_config("auth", Duration::from_secs(60));
    let running = start_server(cfg).await.expect("start").expect("locked");
    let http = reqwest::Client::builder().no_proxy().build().expect("http");

    let unauth = http
        .get(format!("{}/health", base_url(&running.info)))
        .send()
        .await
        .expect("send");
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    let wrong = http
        .get(format!("{}/health", base_url(&running.info)))
        .bearer_auth("wrong-token")
        .send()
        .await
        .expect("send");
    assert_eq!(wrong.status(), reqwest::StatusCode::UNAUTHORIZED);

    let ok = health_check(&http, &running.info).await.expect("health");
    assert!(ok.ok);

    let _ = running.shutdown_tx.send(true);
    let _ = running.task.await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn dual_sse_clients_receive_live_deltas_snapshot_and_atomic_attention_reply() {
    let (cfg, root) = test_config("sse", Duration::from_secs(60));
    let ws = Path::new("/tmp/ws-sse");
    let sid = {
        let db = Database::open(&cfg.db_path).expect("db");
        db.ensure_workspace(ws).expect("ws");
        db.begin_turn(
            ws,
            None,
            "seed",
            &ModelSnapshot {
                provider: "p".into(),
                model: "m".into(),
                variant: None,
            },
        )
        .expect("seed")
        .session_id
    };

    let running = start_server(cfg).await.expect("start").expect("locked");
    let http = reqwest::Client::builder().no_proxy().build().expect("http");
    let events_url = format!("{}/api/events", base_url(&running.info));

    // 双终端同时订阅 SSE。
    let mut s1 = http
        .get(&events_url)
        .bearer_auth(&running.info.token)
        .send()
        .await
        .expect("sse1")
        .bytes_stream();
    let mut s2 = http
        .get(&events_url)
        .bearer_auth(&running.info.token)
        .send()
        .await
        .expect("sse2")
        .bytes_stream();

    // 首帧均为 ServerConnected。
    let c1 = String::from_utf8_lossy(&s1.next().await.expect("c1").expect("b1")).to_string();
    let c2 = String::from_utf8_lossy(&s2.next().await.expect("c2").expect("b2")).to_string();
    assert!(matches!(
        decode_sse_data(c1.trim()).expect("d1").event,
        DaemonEvent::ServerConnected { .. }
    ));
    assert!(matches!(
        decode_sse_data(c2.trim()).expect("d2").event,
        DaemonEvent::ServerConnected { .. }
    ));

    // 启动运行态并推流增量。
    let (_start, _cancel, _steer) = running
        .coordinator
        .begin_run(
            sid.clone(),
            ws.to_string_lossy().into_owned(),
            "Shared task".into(),
            "u1".into(),
            "go".into(),
            "a1".into(),
            1,
            None,
            1_000,
            ClientTurnEnv::default(),
            false,
        )
        .expect("begin");
    running
        .coordinator
        .apply_part_delta(&sid, 0, "text", "hello multi-term".into(), None);

    // 验证 active 与 snapshot 接口均包含完整运行中投影。
    let active: ActiveSessionsResponse = http
        .get(format!("{}/api/sessions/active", base_url(&running.info)))
        .bearer_auth(&running.info.token)
        .send()
        .await
        .expect("active")
        .json()
        .await
        .expect("json");
    assert_eq!(active.sessions.len(), 1);
    assert_eq!(active.sessions[0].session_id, sid);

    let snap: SessionSnapshotResponse = http
        .get(format!(
            "{}/api/sessions/{sid}/snapshot",
            base_url(&running.info)
        ))
        .bearer_auth(&running.info.token)
        .send()
        .await
        .expect("snap")
        .json()
        .await
        .expect("json");
    assert_eq!(
        snap.live.expect("live").parts[0].content,
        "hello multi-term"
    );

    // 挂起审批并由两个客户端先后通过 HTTP 提交：第一个 applied=true，第二个 already_resolved=true。
    let rx = running
        .coordinator
        .raise_attention(
            &sid,
            "apr-1".into(),
            AttentionPrompt::SandboxApproval {
                command_preview: "cargo check".into(),
                reason: "write".into(),
                cwd: "/tmp".into(),
            },
        )
        .expect("rx");
    let reply_url = format!(
        "{}/api/sessions/{sid}/approval/apr-1/reply",
        base_url(&running.info)
    );
    let r1: serde_json::Value = http
        .post(&reply_url)
        .bearer_auth(&running.info.token)
        .json(&AttentionReply::SandboxApproval {
            decision: "allow_once".into(),
        })
        .send()
        .await
        .expect("r1")
        .json()
        .await
        .expect("json");
    let r2: serde_json::Value = http
        .post(&reply_url)
        .bearer_auth(&running.info.token)
        .json(&AttentionReply::SandboxApproval {
            decision: "deny".into(),
        })
        .send()
        .await
        .expect("r2")
        .json()
        .await
        .expect("json");
    assert_eq!(r1["applied"], true);
    assert_eq!(r2["already_resolved"], true);
    assert_eq!(
        rx.await.expect("rx"),
        AttentionReply::SandboxApproval {
            decision: "allow_once".into(),
        }
    );

    // 通过 HTTP 切换收藏并校验返回。
    let fav: FavoriteResponse = http
        .post(format!(
            "{}/api/sessions/{sid}/favorite",
            base_url(&running.info)
        ))
        .bearer_auth(&running.info.token)
        .json(&FavoriteRequest {
            workspace: ws.to_string_lossy().into_owned(),
            is_favorite: Some(true),
        })
        .send()
        .await
        .expect("fav")
        .json()
        .await
        .expect("json");
    assert!(fav.is_favorite);

    let _ = running.shutdown_tx.send(true);
    let _ = running.task.await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn drain_and_idle_timeout_exit_cleanly_removing_service_file() {
    // 1) 空闲超时自动退出 + 清理 service.json。
    let (cfg, root) = test_config("idle", Duration::from_millis(80));
    let daemon_dir = cfg.daemon_dir.clone();
    let running = start_server(cfg).await.expect("start").expect("locked");
    assert!(read_service_info(&daemon_dir).is_some());
    tokio::time::timeout(Duration::from_secs(2), running.task)
        .await
        .expect("idle exit within 2s")
        .expect("join");
    assert!(read_service_info(&daemon_dir).is_none());
    let _ = std::fs::remove_dir_all(&root);

    // 2) 版本漂移 drain：有活跃任务时不退出，任务结算后立即退出。
    let (cfg2, root2) = test_config("drain", Duration::from_secs(60));
    let running2 = start_server(cfg2).await.expect("start").expect("locked");
    let http = reqwest::Client::builder().no_proxy().build().expect("http");
    let (_start, _c, _s) = running2
        .coordinator
        .begin_run(
            "s-drain".into(),
            "/ws".into(),
            "Busy".into(),
            "u".into(),
            "hi".into(),
            "a".into(),
            1,
            None,
            1000,
            ClientTurnEnv::default(),
            false,
        )
        .expect("begin");
    request_drain(&http, &running2.info).await.expect("drain");
    assert!(running2.coordinator.is_draining());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!running2.task.is_finished(), "活跃轮次未结束前不得退出");

    running2.coordinator.settle_run(
        "s-drain",
        "complete".into(),
        Some("complete".into()),
        None,
        None,
        None,
        None,
        1,
    );
    tokio::time::timeout(Duration::from_secs(2), running2.task)
        .await
        .expect("drain exit after settle")
        .expect("join");
    let _ = std::fs::remove_dir_all(&root2);
}

#[tokio::test]
async fn discover_all_daemons_and_fetch_session_content() {
    let (cfg, root) = test_config("cli-inspect", Duration::from_secs(60));
    let parent_dir = cfg
        .daemon_dir
        .parent()
        .expect("daemon_dir parent")
        .to_path_buf();
    let running = start_server(cfg).await.expect("start").expect("locked");
    let http = reqwest::Client::builder().no_proxy().build().expect("http");

    let (_start, _c, _s) = running
        .coordinator
        .begin_run(
            "sess-inspect-1".into(),
            "/tmp/ws-inspect".into(),
            "Inspect Title".into(),
            "u-1".into(),
            "hello".into(),
            "a-1".into(),
            1,
            None,
            1000,
            ClientTurnEnv::default(),
            false,
        )
        .expect("begin");

    let all = crate::daemon::discover_all_daemons_in(&http, &parent_dir).await;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].0.port, running.info.port);

    let active = crate::daemon::fetch_active_sessions(&http, &running.info)
        .await
        .expect("active");
    assert_eq!(active.sessions.len(), 1);
    assert_eq!(active.sessions[0].session_id, "sess-inspect-1");

    let snap = crate::daemon::fetch_session_snapshot(&http, &running.info, "sess-inspect-1")
        .await
        .expect("snapshot");
    let live = snap.live.expect("live turn");
    assert_eq!(live.title, "Inspect Title");
    assert_eq!(live.workspace, "/tmp/ws-inspect");

    let _ = running.shutdown_tx.send(true);
    let _ = running.task.await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn start_server_retries_lock_when_predecessor_is_finishing_shutdown() {
    let (cfg, root) = test_config("lock-retry", Duration::from_secs(60));
    std::fs::create_dir_all(&cfg.daemon_dir).expect("mkdir");
    let lock_path = cfg.daemon_dir.join(super::DAEMON_LOCK_FILE_NAME);
    // 模拟前任 Daemon 已摘除 service.json 但正在收尾释放 daemon.lock。
    let guard = crate::platform::try_lock_at_path(&lock_path)
        .expect("lock open")
        .expect("lock acquired");
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        drop(guard);
    });

    let running = start_server(cfg.clone())
        .await
        .expect("start after retry")
        .expect("should acquire lock once predecessor exits");
    assert!(read_service_info(&cfg.daemon_dir).is_some());

    let _ = release.await;
    let _ = running.shutdown_tx.send(true);
    let _ = running.task.await;
    assert!(read_service_info(&cfg.daemon_dir).is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn legacy_preview_reply_route_returns_410_gone() {
    let (cfg, root) = test_config("legacy-preview-gone", Duration::from_secs(60));
    let running = start_server(cfg).await.expect("start").expect("locked");
    let http = reqwest::Client::builder().no_proxy().build().expect("http");

    let resp = http
        .post(format!(
            "{}/api/sessions/sess-legacy/preview/call-1/reply",
            base_url(&running.info)
        ))
        .bearer_auth(&running.info.token)
        .json(&serde_json::json!({ "kind": "preview", "cancelled": true }))
        .send()
        .await
        .expect("send legacy preview reply");
    assert_eq!(resp.status(), reqwest::StatusCode::GONE);

    let _ = running.shutdown_tx.send(true);
    let _ = running.task.await;
    let _ = std::fs::remove_dir_all(&root);
}

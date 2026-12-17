//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn daemon_dir_isolates_distinct_db_paths_and_env() {
    let home = Path::new("/tmp/lx-home");
    let a_dev = daemon_dir_for_db_in(home, true, Path::new("/tmp/ws1/lx.db"));
    let b_dev = daemon_dir_for_db_in(home, true, Path::new("/tmp/ws2/lx.db"));
    let a_prod = daemon_dir_for_db_in(home, false, Path::new("/tmp/ws1/lx.db"));
    assert_ne!(a_dev, b_dev);
    assert_ne!(a_dev, a_prod);
    assert!(a_dev.to_string_lossy().contains(".lx-t-dev"));
    assert!(a_prod.to_string_lossy().contains(".lx-t/daemon"));
}

#[test]
fn service_info_round_trips_atomically_and_filters_dead_pid() {
    let dir = std::env::temp_dir().join(format!("lx-daemon-disc-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let token = generate_bearer_token().expect("token");
    assert_eq!(token.len(), 64);

    let alive = ServiceInfo {
        pid: std::process::id(),
        port: 43210,
        token: token.clone(),
        db_path: "/tmp/test.db".into(),
        binary_fingerprint: binary_fingerprint(),
        protocol_version: DAEMON_PROTOCOL_VERSION,
        started_at_ms: 1_700_000_000_000,
    };
    write_service_info_atomic(&dir, &alive).expect("write");
    assert_eq!(read_service_info(&dir), Some(alive.clone()));

    // PID 为 0（非存活）应被 read_service_info 过滤。
    let dead = ServiceInfo { pid: 0, ..alive };
    write_service_info_atomic(&dir, &dead).expect("write dead");
    assert_eq!(read_service_info(&dir), None);

    remove_service_info(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn negotiate_falls_back_to_drain_when_idle_shutdown_conflicts() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let drained = Arc::new(AtomicBool::new(false));
    let drained_srv = Arc::clone(&drained);

    let srv = tokio::spawn(async move {
        // 预期依次处理：POST /api/daemon/shutdown (409) -> GET /health (200 busy) -> POST /api/daemon/drain (200)
        for _ in 0..3 {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let (status, body) = if req.starts_with("POST /api/daemon/shutdown ") {
                ("409 Conflict", r#"{"error":"busy"}"#.to_string())
            } else if req.starts_with("GET /health ") {
                let h = HealthResponse {
                    ok: true,
                    pid: std::process::id(),
                    protocol_version: DAEMON_PROTOCOL_VERSION,
                    binary_fingerprint: "old-fp".into(),
                    db_path: "/tmp/test.db".into(),
                    active_turns: 1,
                    active_processes: 0,
                    active_subagents: 0,
                    connected_clients: 0,
                    draining: false,
                    current_seq: 1,
                };
                ("200 OK", serde_json::to_string(&h).expect("json"))
            } else if req.starts_with("POST /api/daemon/drain ") {
                drained_srv.store(true, Ordering::SeqCst);
                ("200 OK", r#"{"draining":true}"#.to_string())
            } else {
                ("404 Not Found", "{}".to_string())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let http = reqwest::Client::builder().no_proxy().build().expect("http");
    let info = ServiceInfo {
        pid: std::process::id(),
        port,
        token: "test-token".into(),
        db_path: "/tmp/test.db".into(),
        binary_fingerprint: "old-fp".into(),
        protocol_version: DAEMON_PROTOCOL_VERSION,
        started_at_ms: 1_700_000_000_000,
    };
    let initial_idle_health = HealthResponse {
        ok: true,
        pid: info.pid,
        protocol_version: DAEMON_PROTOCOL_VERSION,
        binary_fingerprint: "old-fp".into(),
        db_path: "/tmp/test.db".into(),
        active_turns: 0,
        active_processes: 0,
        active_subagents: 0,
        connected_clients: 0,
        draining: false,
        current_seq: 0,
    };

    let outcome = negotiate_existing_daemon(&http, info, initial_idle_health, "new-fp")
        .await
        .expect("negotiate")
        .expect("should reuse busy daemon with drain");

    assert!(outcome.version_drift);
    assert!(!outcome.spawned);
    assert_eq!(outcome.health.active_turns, 1);
    assert!(drained.load(Ordering::SeqCst));
    let _ = srv.await;
}

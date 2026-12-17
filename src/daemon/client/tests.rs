//! 单元测试；仅测试构建编译。
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn rpc_invalidates_cached_service_on_401_and_connection_error() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let srv = tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            let resp =
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let info = ServiceInfo {
        pid: std::process::id(),
        port,
        token: "stale-token".into(),
        db_path: "/tmp/test.db".into(),
        binary_fingerprint: "fp".into(),
        protocol_version: super::super::protocol::DAEMON_PROTOCOL_VERSION,
        started_at_ms: 1,
    };
    let client =
        DaemonClient::with_service(PathBuf::from("/tmp/test.db"), info.clone()).expect("client");
    assert!(client.current_service().is_some());

    let err = client.session_snapshot("s1").await.expect_err("401 err");
    assert!(err.contains("401"), "unexpected err: {err}");
    assert!(
        client.current_service().is_none(),
        "401 must invalidate cached ServiceInfo"
    );
    let _ = srv.await;

    // 端口已关闭：网络错误也必须清空缓存的 ServiceInfo。
    client.set_service(info);
    assert!(client.current_service().is_some());
    let err = client
        .rename_session(Path::new("/ws"), "s1", "new-title".into())
        .await
        .expect_err("connect err");
    assert!(
        err.contains("rename_session failed"),
        "unexpected err: {err}"
    );
    assert!(
        client.current_service().is_none(),
        "connection error must invalidate cached ServiceInfo"
    );
}

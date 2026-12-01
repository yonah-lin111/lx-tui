use super::super::tests_helpers::{body, get, request, status, write};
use super::{SettingsEvent, start};

#[tokio::test]
async fn get_and_put_remote_redacts_password_validates_and_broadcasts_event() {
    let (service, mut rx, dir) = start("remote-api").await;
    let port = service.port();
    let token = service.token().to_string();

    // 1. 初始 GET 返回空列表
    let res = request(port, &get(&format!("/api/remote?token={token}"))).await;
    assert_eq!(status(&res), 200);
    let parsed: serde_json::Value = serde_json::from_str(body(&res)).expect("json");
    assert_eq!(parsed["hosts"].as_array().map(Vec::len), Some(0));

    // 2. 缺失 token / 跨源写入被 403 拒绝
    let no_tok = request(port, &get("/api/remote")).await;
    assert_eq!(status(&no_tok), 403);
    let bad_origin = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            "{}",
            Some("https://evil.example"),
        ),
    )
    .await;
    assert_eq!(status(&bad_origin), 403);

    // 3. 非法域名 / 空密码被 400 拒绝
    let bad_ip = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            r#"{"hosts":[{"ip":"example.com","username":"root","password":"pw"}]}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&bad_ip), 400);

    let missing_pw = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            r#"{"hosts":[{"ip":"192.168.1.20","username":"root","password":""}]}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&missing_pw), 400);

    // 4. 合法 PUT 落盘 0600、广播 RemoteChanged，且响应绝不含明文密码
    let put_res = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            r#"{"hosts":[{"ip":"192.168.1.20","username":"ubuntu","password":"TopSecretPassword!"}]}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&put_res), 200, "{put_res}");
    assert!(
        !put_res.contains("TopSecretPassword!"),
        "PUT response must never leak password"
    );
    let put_json: serde_json::Value = serde_json::from_str(body(&put_res)).expect("json");
    let host_id = put_json["hosts"][0]["id"].as_str().expect("id").to_string();
    assert_eq!(put_json["hosts"][0]["port"], 22);
    assert_eq!(put_json["hosts"][0]["has_password"], true);

    let event = rx.try_recv().expect("RemoteChanged event");
    assert!(matches!(
        event,
        SettingsEvent::RemoteChanged(ref cfg)
            if cfg.hosts.len() == 1 && cfg.hosts[0].password == "TopSecretPassword!"
    ));

    // 模拟 TOFU 学习到主机指纹写入磁盘
    let remote_path = dir.join("root").join("config").join("remote.json");
    let addr = crate::config::remote::parse_remote_ip("192.168.1.20").expect("addr");
    crate::config::remote::save_learned_host_key_at(
        &remote_path,
        &host_id,
        addr,
        "SHA256:learnedfp123",
    )
    .expect("save tofu");

    // 5. 同 IP 编辑留空密码：保留旧密码与指纹；reset_host_key=true 时清空指纹
    let keep_body = serde_json::json!({
        "hosts": [{
            "id": host_id,
            "ip": "192.168.1.20",
            "username": "ubuntu",
            "password": "",
            "reset_host_key": false
        }]
    })
    .to_string();
    let keep_res = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            &keep_body,
            None,
        ),
    )
    .await;
    assert_eq!(status(&keep_res), 200);
    let keep_json: serde_json::Value = serde_json::from_str(body(&keep_res)).expect("json");
    assert_eq!(
        keep_json["hosts"][0]["host_key_fingerprint"].as_str(),
        Some("SHA256:learnedfp123")
    );
    let _ = rx.try_recv();

    let reset_body = serde_json::json!({
        "hosts": [{
            "id": host_id,
            "ip": "192.168.1.20",
            "username": "ubuntu",
            "password": "",
            "reset_host_key": true
        }]
    })
    .to_string();
    let reset_res = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            &reset_body,
            None,
        ),
    )
    .await;
    assert_eq!(status(&reset_res), 200);
    let reset_json: serde_json::Value = serde_json::from_str(body(&reset_res)).expect("json");
    assert!(reset_json["hosts"][0].get("host_key_fingerprint").is_none());
    let _ = rx.try_recv();

    // 6. 变更 IP 时留空密码必须被 400 拒绝（防旧密码发往新主机）
    let change_ip_no_pw = serde_json::json!({
        "hosts": [{
            "id": host_id,
            "ip": "192.168.1.99:2222",
            "username": "ubuntu",
            "password": ""
        }]
    })
    .to_string();
    let rejected = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            &change_ip_no_pw,
            None,
        ),
    )
    .await;
    assert_eq!(status(&rejected), 400);

    // 7. GET 始终脱敏不含密码
    let final_get = request(port, &get(&format!("/api/remote?token={token}"))).await;
    assert_eq!(status(&final_get), 200);
    assert!(!final_get.contains("TopSecretPassword!"));

    service.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

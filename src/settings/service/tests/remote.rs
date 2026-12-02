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

    // 5. 同 IP 编辑 name / os 且留空密码：保留旧密码与指纹；reset_host_key=true 时清空指纹
    let keep_body = serde_json::json!({
        "hosts": [{
            "id": host_id,
            "name": "ubuntu-prod",
            "os": "Linux",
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
    assert_eq!(keep_json["hosts"][0]["name"], "ubuntu-prod");
    assert_eq!(keep_json["hosts"][0]["os"], "linux");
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

#[tokio::test]
async fn put_remote_delete_and_readd_same_ip_never_reuses_id_password_or_tofu() {
    let (service, mut rx, dir) = start("remote-api-readd").await;
    let port = service.port();
    let token = service.token().to_string();

    let create_res = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            r#"{"hosts":[{"ip":"192.168.1.20","username":"ubuntu","password":"OldSecretPassword!"}]}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&create_res), 200, "{create_res}");
    let create_json: serde_json::Value = serde_json::from_str(body(&create_res)).expect("json");
    assert_eq!(create_json["hosts"][0]["id"], "remote-1");
    let _ = rx.try_recv();

    // 写入旧主机 TOFU 指纹
    let remote_path = dir.join("root").join("config").join("remote.json");
    let addr = crate::config::remote::parse_remote_ip("192.168.1.20").expect("addr");
    crate::config::remote::save_learned_host_key_at(
        &remote_path,
        "remote-1",
        addr,
        "SHA256:oldtofu123",
    )
    .expect("save tofu");

    // 1. 同一次 PUT 删除 remote-1 并新增同 IP 主机但留空密码：严禁复活旧密码，必须 400 拒绝
    let readd_empty_pw = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            r#"{"hosts":[{"id":"","ip":"192.168.1.20","username":"ubuntu","password":""}]}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&readd_empty_pw), 400, "{readd_empty_pw}");

    // 2. 提供新密码后：必须分配新 ID（remote-2），不得复用 remote-1，且旧 TOFU 指纹必须清空
    let readd_ok = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            r#"{"hosts":[{"id":"","ip":"192.168.1.20","username":"ubuntu","password":"BrandNewPassword!"}]}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&readd_ok), 200, "{readd_ok}");
    assert!(!readd_ok.contains("BrandNewPassword!"));
    let readd_json: serde_json::Value = serde_json::from_str(body(&readd_ok)).expect("json");
    assert_eq!(readd_json["hosts"].as_array().map(Vec::len), Some(1));
    assert_eq!(readd_json["hosts"][0]["id"], "remote-2");
    assert!(
        readd_json["hosts"][0].get("host_key_fingerprint").is_none(),
        "new host must not inherit old TOFU fingerprint: {readd_json}"
    );
    let event = rx.try_recv().expect("RemoteChanged event");
    assert!(matches!(
        event,
        SettingsEvent::RemoteChanged(ref cfg)
            if cfg.hosts.len() == 1
                && cfg.hosts[0].id == "remote-2"
                && cfg.hosts[0].password == "BrandNewPassword!"
                && cfg.hosts[0].host_key_fingerprint.is_none()
    ));

    service.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn put_remote_missing_hosts_field_returns_400_without_wiping_existing() {
    let (service, mut rx, dir) = start("remote-api-missing-hosts").await;
    let port = service.port();
    let token = service.token().to_string();

    let create_res = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            r#"{"hosts":[{"ip":"10.0.0.5","username":"root","password":"secret"}]}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&create_res), 200, "{create_res}");
    let _ = rx.try_recv();

    // 缺少 hosts 字段的空对象必须返回 400，不得静默清空已保存主机
    let empty_obj = request(
        port,
        &write("PUT", &format!("/api/remote?token={token}"), "{}", None),
    )
    .await;
    assert_eq!(status(&empty_obj), 400, "{empty_obj}");

    let after_get = request(port, &get(&format!("/api/remote?token={token}"))).await;
    assert_eq!(status(&after_get), 200);
    let after_json: serde_json::Value = serde_json::from_str(body(&after_get)).expect("json");
    assert_eq!(after_json["hosts"].as_array().map(Vec::len), Some(1));
    assert_eq!(after_json["hosts"][0]["ip"], "10.0.0.5");

    // 写入 TOFU 指纹后仅更新 name 与大小写混合的 os：必须保留 host_key_fingerprint。
    let remote_path = dir.join("root").join("config").join("remote.json");
    let addr = crate::config::remote::parse_remote_ip("10.0.0.5").expect("addr");
    crate::config::remote::save_learned_host_key_at(
        &remote_path,
        "remote-1",
        addr,
        "SHA256:preservefp456",
    )
    .expect("save tofu");

    // 支持设置自定义 name 与大小写不敏感的 os，以及拒绝非法 os 值
    let named_res = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            r#"{"hosts":[{"id":"remote-1","name":"win-box","os":"Windows","ip":"10.0.0.5","username":"root"}]}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&named_res), 200, "{named_res}");
    let named_json: serde_json::Value = serde_json::from_str(body(&named_res)).expect("json");
    assert_eq!(named_json["hosts"][0]["name"], "win-box");
    assert_eq!(named_json["hosts"][0]["os"], "windows");
    assert_eq!(
        named_json["hosts"][0]["host_key_fingerprint"].as_str(),
        Some("SHA256:preservefp456")
    );

    let bad_os = request(
        port,
        &write(
            "PUT",
            &format!("/api/remote?token={token}"),
            r#"{"hosts":[{"id":"remote-1","name":"win-box","os":"plan9","ip":"10.0.0.5","username":"root"}]}"#,
            None,
        ),
    )
    .await;
    assert_eq!(status(&bad_os), 400, "{bad_os}");

    service.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

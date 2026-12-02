//! Web 设置页 Docs `/` 自定义纯 Markdown 命令 HTTP API 集成测试。

use super::super::SettingsEvent;
use super::super::tests_helpers::{body, get, request, status, write};
use super::start;

#[tokio::test]
async fn docs_commands_http_crud_rename_and_validation_work() {
    let (service, mut events, dir) = start("docs-commands").await;
    let port = service.port();
    let token = service.token().to_string();
    let origin = format!("http://127.0.0.1:{port}");

    // 1. `/api/state` 包含 docs_commands 且初始为空；`/api/docs-commands` 亦为空。
    let state_body =
        body(&request(port, &get(&format!("/api/state?token={token}"))).await).to_string();
    assert!(state_body.contains("\"docs_commands\":[]"), "{state_body}");
    let list_res = request(port, &get(&format!("/api/docs-commands?token={token}"))).await;
    assert_eq!(status(&list_res), 200);
    assert_eq!(body(&list_res), "[]");

    // 2. 保留名 `note` 与空正文均被拒绝。
    let reserved = request(
        port,
        &write(
            "PUT",
            &format!("/api/docs-commands/note?token={token}"),
            r#"{"description":"x","body":"hello"}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&reserved), 400, "{reserved}");
    assert!(
        body(&reserved).contains("reserved"),
        "reserved error explains why: {reserved}"
    );

    let bad_method = request(
        port,
        &write(
            "POST",
            &format!("/api/docs-commands?token={token}"),
            "{}",
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&bad_method), 405, "{bad_method}");

    let multiline_desc = request(
        port,
        &write(
            "PUT",
            &format!("/api/docs-commands/standup?token={token}"),
            "{\"description\":\"line1\\nline2\",\"body\":\"hello\"}",
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&multiline_desc), 422, "{multiline_desc}");

    let empty_body = request(
        port,
        &write(
            "PUT",
            &format!("/api/docs-commands/standup?token={token}"),
            r#"{"description":"x","body":"   "}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&empty_body), 422, "{empty_body}");

    // 3. PUT 创建命令并触发 `SettingsEvent::DocsCommandsChanged`。
    let put_res = request(
        port,
        &write(
            "PUT",
            &format!("/api/docs-commands/standup?token={token}"),
            "{\"description\":\"Daily template\",\"body\":\"## Standup\\n- \"}",
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&put_res), 200, "{put_res}");
    assert!(matches!(
        events.try_recv(),
        Ok(SettingsEvent::DocsCommandsChanged)
    ));
    assert!(
        dir.join("root")
            .join("command")
            .join("docsMD")
            .join("standup.md")
            .is_file()
    );

    // 4. GET 快照与重命名、删除全链路正常。
    let list_after =
        body(&request(port, &get(&format!("/api/docs-commands?token={token}"))).await).to_string();
    assert!(list_after.contains("\"name\":\"standup\""), "{list_after}");

    let rename_res = request(
        port,
        &write(
            "POST",
            &format!("/api/docs-commands/standup/rename?token={token}"),
            r#"{"to":"daily"}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&rename_res), 200, "{rename_res}");
    assert!(matches!(
        events.try_recv(),
        Ok(SettingsEvent::DocsCommandsChanged)
    ));

    let del_res = request(
        port,
        &write(
            "DELETE",
            &format!("/api/docs-commands/daily?token={token}"),
            "",
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&del_res), 200, "{del_res}");
    assert!(matches!(
        events.try_recv(),
        Ok(SettingsEvent::DocsCommandsChanged)
    ));
    let list_final =
        body(&request(port, &get(&format!("/api/docs-commands?token={token}"))).await).to_string();
    assert_eq!(list_final, "[]");

    // 5. 合法命令名 `"rename"` 可正常创建、重命名与删除，不会被当作 `/rename` 动作后缀剥离。
    let put_rename_cmd = request(
        port,
        &write(
            "PUT",
            &format!("/api/docs-commands/rename?token={token}"),
            r###"{"description":"Rename checklist","body":"## Rename"}"###,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&put_rename_cmd), 200, "{put_rename_cmd}");
    let _ = events.try_recv();
    let list_with_rename =
        body(&request(port, &get(&format!("/api/docs-commands?token={token}"))).await).to_string();
    assert!(
        list_with_rename.contains("\"name\":\"rename\""),
        "{list_with_rename}"
    );
    let rename_of_rename = request(
        port,
        &write(
            "POST",
            &format!("/api/docs-commands/rename/rename?token={token}"),
            r#"{"to":"renamed-cmd"}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&rename_of_rename), 200, "{rename_of_rename}");
    let _ = events.try_recv();
    let put_rename_again = request(
        port,
        &write(
            "PUT",
            &format!("/api/docs-commands/rename?token={token}"),
            r###"{"description":"Second","body":"## Second"}"###,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&put_rename_again), 200, "{put_rename_again}");
    let _ = events.try_recv();
    let del_rename_cmd = request(
        port,
        &write(
            "DELETE",
            &format!("/api/docs-commands/rename?token={token}"),
            "",
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&del_rename_cmd), 200, "{del_rename_cmd}");
    let _ = events.try_recv();
    let del_missing = request(
        port,
        &write(
            "DELETE",
            &format!("/api/docs-commands/rename?token={token}"),
            "",
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&del_missing), 404, "{del_missing}");

    // 6. 外部直接写入磁盘文件时，无需推送快照，`/api/state` 与 `/api/docs-commands` 均实时读盘可见。
    let disk_dir = dir.join("root").join("command").join("docsMD");
    std::fs::create_dir_all(&disk_dir).expect("create docsMD dir");
    std::fs::write(
        disk_dir.join("external.md"),
        "---\ndescription: \"\\\"Quoted\\\" note\"\n---\n## External\n",
    )
    .expect("write external.md");
    let state_from_disk =
        body(&request(port, &get(&format!("/api/state?token={token}"))).await).to_string();
    assert!(
        state_from_disk.contains("\"name\":\"external\"")
            && state_from_disk.contains("\\\"Quoted\\\" note"),
        "{state_from_disk}"
    );
    let list_from_disk =
        body(&request(port, &get(&format!("/api/docs-commands?token={token}"))).await).to_string();
    assert!(
        list_from_disk.contains("\"name\":\"external\""),
        "{list_from_disk}"
    );

    service.shutdown();
}

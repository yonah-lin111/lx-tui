use crate::config::plan_mode::PlanMcpRule;

use super::super::SettingsEvent;
use super::super::tests_helpers::{body, get, request, status, write};
use super::start;

#[tokio::test]
async fn get_and_put_plan_mode_round_trips_validates_and_broadcasts_event() {
    let (service, mut events, _dir) = start("plan-mode-api").await;
    let port = service.port();
    let token = service.token().to_string();

    // 1. 缺省文件返回默认配置与完整目录。
    let initial = request(port, &get(&format!("/api/plan-mode?token={token}"))).await;
    assert_eq!(status(&initial), 200);
    let json: serde_json::Value = serde_json::from_str(body(&initial)).expect("json");
    assert!(json["warning"].is_null());
    assert!(
        json["catalog"]["requiredBuiltin"]
            .as_array()
            .expect("required")
            .iter()
            .any(|v| v == "read")
    );
    assert!(
        json["catalog"]["inspectPrograms"]
            .as_array()
            .expect("progs")
            .iter()
            .any(|v| v == "find")
    );

    // 2. 鉴权与同源校验。
    let unauth = request(port, &get("/api/plan-mode")).await;
    assert_eq!(status(&unauth), 403);

    // 3. 试图放开硬禁工具 exec_command 必须被 400 拒绝。
    let bad_body = serde_json::json!({
        "enabledBuiltinTools": ["web_search", "exec_command"],
        "inspectPrograms": ["rg", "git"],
        "mcpServerRules": {},
        "mcpToolRules": {}
    })
    .to_string();
    let bad = request(
        port,
        &write(
            "PUT",
            &format!("/api/plan-mode?token={token}"),
            &bad_body,
            None,
        ),
    )
    .await;
    assert_eq!(status(&bad), 400);

    // 4. 合法 PUT 落盘、归一化并广播 SettingsEvent::PlanModeConfigChanged。
    let good_body = serde_json::json!({
        "enabledBuiltinTools": ["web_search", "inspect_command", "change_directory"],
        "inspectPrograms": ["rg", "git", "ls"],
        "mcpServerRules": { "github": "allow", "unused": "default" },
        "mcpToolRules": { "github/delete_repo": "deny" }
    })
    .to_string();
    let saved = request(
        port,
        &write(
            "PUT",
            &format!("/api/plan-mode?token={token}"),
            &good_body,
            None,
        ),
    )
    .await;
    assert_eq!(status(&saved), 200);
    let saved_json: serde_json::Value = serde_json::from_str(body(&saved)).expect("saved json");
    assert_eq!(saved_json["config"]["mcpServerRules"]["github"], "allow");
    assert!(saved_json["config"]["mcpServerRules"]["unused"].is_null());
    assert_eq!(
        saved_json["config"]["mcpToolRules"]["github/delete_repo"],
        "deny"
    );

    match events.try_recv() {
        Ok(SettingsEvent::PlanModeConfigChanged(cfg)) => {
            assert!(cfg.is_builtin_enabled("change_directory"));
            assert!(!cfg.is_builtin_enabled("ask"));
            assert!(!cfg.is_inspect_program_allowed("find"));
            assert_eq!(
                cfg.mcp_rule_for("github", "list_issues"),
                PlanMcpRule::Allow
            );
            assert_eq!(cfg.mcp_rule_for("github", "delete_repo"), PlanMcpRule::Deny);
        }
        other => panic!("expected PlanModeConfigChanged, got {other:?}"),
    }
}

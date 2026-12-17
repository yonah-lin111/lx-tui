//! 单元测试；仅测试构建编译。
use super::*;
use crate::db::chat::{ModelSnapshot, ToolCallRecord};

#[test]
fn append_and_reload_context_injection_respects_step_position_space() {
    let dir = std::env::temp_dir().join(format!(
        "lx-ctxinj-test-{}-{}",
        std::process::id(),
        now_ms()
    ));
    let db_path = dir.join("lx.db");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&ws).expect("ws dir");
    let db = Database::open(&db_path).expect("open db");
    db.ensure_workspace(&ws).expect("ensure ws");

    let model = ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    let committed = db
        .begin_turn(&ws, None, "run tools", &model)
        .expect("begin turn");
    let _ticket = db
        .begin_tool_call(
            &ws,
            &committed.session_id,
            &committed.assistant_message_id,
            "call-1",
            "read",
            r#"{"path":"a.rs"}"#,
        )
        .expect("begin tool");

    let xml = "<turn_context>\n<runtime_context>\n<subagents>\n- path=/root/a1 id=a1 nickname=a1 role=explorer status=stopped stopped_by_user=true\n</subagents>\n</runtime_context>\n</turn_context>";
    let rec = db
        .append_context_injection(
            &ws,
            &committed.session_id,
            &committed.assistant_message_id,
            xml,
        )
        .expect("append context injection");
    assert_eq!(
        rec.position, 1,
        "position 0 被 call-1 占用，注入应落在 position 1"
    );
    assert!(rec.id.starts_with("ctxinj-"));

    let messages = db
        .load_chat_session(&ws, &committed.session_id)
        .expect("load")
        .expect("session");
    let asst = messages
        .iter()
        .find(|m| m.external_id == committed.assistant_message_id)
        .expect("assistant");
    let tool_positions: Vec<i64> = asst
        .tools
        .iter()
        .map(|t: &ToolCallRecord| t.position)
        .collect();
    assert_eq!(tool_positions, vec![0]);
    assert_eq!(asst.context_injections.len(), 1);
    assert_eq!(asst.context_injections[0].id, rec.id);
    assert_eq!(asst.context_injections[0].position, 1);
    assert_eq!(asst.context_injections[0].content, xml);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn consecutive_idle_standalone_injections_merge_into_one_card_until_next_message() {
    let dir = std::env::temp_dir().join(format!(
        "lx-ctxinj-idle-{}-{}",
        std::process::id(),
        now_ms()
    ));
    let db_path = dir.join("lx.db");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&ws).expect("ws dir");
    let db = Database::open(&db_path).expect("open db");
    db.ensure_workspace(&ws).expect("ensure ws");

    let model = ModelSnapshot {
        provider: "openai".into(),
        model: "gpt-5".into(),
        variant: None,
    };
    let t1 = db.begin_turn(&ws, None, "turn 1", &model).expect("turn 1");

    let preview_xml = "<turn_context>\n<runtime_context>\n<previews>\n- round=1 format=grill_me status=cancelled note=\"cancelled; do not wait for submission\"\n</previews>\n</runtime_context>\n</turn_context>";
    let sub_xml = "<turn_context>\n<runtime_context>\n<subagents>\n- path=/root/a1 id=a1 nickname=a1 role=explorer status=stopped stopped_by_user=true\n</subagents>\n</runtime_context>\n</turn_context>";

    let first = db
        .upsert_standalone_context_injection(&ws, &t1.session_id, preview_xml)
        .expect("first idle injection");
    let second = db
        .upsert_standalone_context_injection(&ws, &t1.session_id, sub_xml)
        .expect("merged idle injection");
    assert_eq!(
        first.id, second.id,
        "未发新消息前的连续空闲注入应合并到同一条记录"
    );
    assert_eq!(first.sequence, second.sequence);
    assert!(second.content.contains("<previews>"));
    assert!(second.content.contains("<subagents>"));

    let loaded = db
        .load_standalone_context_injections(&ws, &t1.session_id)
        .expect("load standalone");
    assert_eq!(loaded.len(), 1);

    // 验证 `/fork` 复制轮中内联注入与独立时间线注入
    let inline_xml = "<turn_context>\n<runtime_context>\n<external_agents>\n- id=ext-1 provider=opencode status=stopped stopped_by_user=true\n</external_agents>\n</runtime_context>\n</turn_context>";
    db.append_context_injection(&ws, &t1.session_id, &t1.assistant_message_id, inline_xml)
        .expect("inline injection");
    db.finish(
        &ws,
        &t1.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish turn 1");
    let t2 = db
        .begin_turn(&ws, Some(&t1.session_id), "turn 2", &model)
        .expect("turn 2");
    db.finish(
        &ws,
        &t2.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish turn 2");
    let forked = db
        .fork_chat_session(&ws, &t1.session_id, Some(&t2.user_message_id))
        .expect("fork session");
    let forked_msgs = db
        .load_chat_session(&ws, &forked.session_id)
        .expect("load forked")
        .expect("forked exists");
    assert_eq!(
        forked_msgs
            .iter()
            .flat_map(|m| &m.context_injections)
            .count(),
        1,
        "fork 必须复制边界内的轮中内联上下文注入"
    );
    let forked_standalone = db
        .load_standalone_context_injections(&ws, &forked.session_id)
        .expect("forked standalone");
    assert_eq!(
        forked_standalone.len(),
        1,
        "fork 必须复制边界内的独立时间线上下文注入"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

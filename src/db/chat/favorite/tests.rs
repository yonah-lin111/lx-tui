//! 单元测试；仅测试构建编译。
use std::path::Path;

use super::*;
use crate::db::chat::ModelSnapshot;

fn model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    }
}

#[test]
fn toggle_favorite_preserves_updated_at_ms_and_sorts_favorites_first() {
    let db = Database::open_in_memory().expect("db");
    let ws = Path::new("/tmp/ws-fav");
    db.ensure_workspace(ws).expect("ws");

    let s1 = db
        .begin_turn(ws, None, "first session", &model())
        .expect("s1")
        .session_id;
    let s2 = db
        .begin_turn(ws, None, "second session", &model())
        .expect("s2")
        .session_id;
    // 显式拉大时间戳，保证未收藏时 s2 排在 s1 之前。
    db.conn
        .execute(
            "UPDATE agent_session SET updated_at_ms = 1000 WHERE external_id = ?1",
            params![s1],
        )
        .expect("ts1");
    db.conn
        .execute(
            "UPDATE agent_session SET updated_at_ms = 2000 WHERE external_id = ?1",
            params![s2],
        )
        .expect("ts2");

    let before = db.list_chat_sessions(ws, 0, 10).expect("list before");
    assert_eq!(before[0].external_id, s2);
    assert_eq!(before[1].external_id, s1);
    assert!(!before[1].is_favorite);

    // 收藏旧会话 s1：s1 应置顶且 updated_at_ms 保持 1000 不变。
    let toggled = db
        .set_session_favorite(ws, &s1, None)
        .expect("toggle on")
        .expect("found");
    assert!(toggled.is_favorite);
    assert!(toggled.favorited_at_ms.is_some());

    let after = db.list_chat_sessions(ws, 0, 10).expect("list after");
    assert_eq!(after[0].external_id, s1);
    assert!(after[0].is_favorite);
    assert_eq!(after[0].updated_at_ms, 1000, "收藏不得刷新 updated_at_ms");
    assert_eq!(after[1].external_id, s2);
    assert!(!after[1].is_favorite);

    // 再次切换取消收藏：恢复按 updated_at_ms 倒序。
    let untoggled = db
        .set_session_favorite(ws, &s1, None)
        .expect("toggle off")
        .expect("found");
    assert!(!untoggled.is_favorite);
    assert!(untoggled.favorited_at_ms.is_none());

    let restored = db.list_chat_sessions(ws, 0, 10).expect("list restored");
    assert_eq!(restored[0].external_id, s2);
    assert_eq!(restored[1].external_id, s1);
}

#[test]
fn list_chat_sessions_returns_favorites_before_recent_within_page_limit() {
    let db = Database::open_in_memory().expect("db");
    let ws = Path::new("/tmp/ws-page");
    db.ensure_workspace(ws).expect("ws");

    let oldest = db
        .begin_turn(ws, None, "oldest fav", &model())
        .expect("oldest")
        .session_id;
    db.conn
        .execute(
            "UPDATE agent_session SET updated_at_ms = 100 WHERE external_id = ?1",
            params![oldest],
        )
        .expect("ts");
    for i in 1..=5 {
        let sid = db
            .begin_turn(ws, None, &format!("recent {i}"), &model())
            .expect("recent")
            .session_id;
        db.conn
            .execute(
                "UPDATE agent_session SET updated_at_ms = ?1 WHERE external_id = ?2",
                params![1000 + i * 10, sid],
            )
            .expect("ts");
    }
    db.set_session_favorite(ws, &oldest, Some(true))
        .expect("fav");

    // 即使分页大小只有 2，最老的收藏会话仍排在第一页首位。
    let page = db.list_chat_sessions(ws, 0, 2).expect("page");
    assert_eq!(page.len(), 2);
    assert_eq!(page[0].external_id, oldest);
    assert!(page[0].is_favorite);
}

#[test]
fn set_session_favorite_rejects_other_workspace_and_missing_session() {
    let db = Database::open_in_memory().expect("db");
    let ws_a = Path::new("/tmp/ws-a");
    let ws_b = Path::new("/tmp/ws-b");
    db.ensure_workspace(ws_a).expect("ws_a");
    db.ensure_workspace(ws_b).expect("ws_b");

    let sid = db
        .begin_turn(ws_a, None, "ws-a chat", &model())
        .expect("s")
        .session_id;
    assert_eq!(
        db.set_session_favorite(ws_b, &sid, Some(true))
            .expect("cross ws"),
        None
    );
    assert_eq!(
        db.set_session_favorite(ws_a, "missing-id", Some(true))
            .expect("missing"),
        None
    );
}

use super::*;
use crate::db::Database;
use crate::db::chat::ModelSnapshot;

#[test]
fn handle_session_title_generated_updates_db_and_respects_manual_rename() {
    let db = Database::open_in_memory().expect("in memory db");
    let workspace = std::path::PathBuf::from("/tmp/lx-title-test-ws");
    let model = ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let committed = db
        .begin_turn(&workspace, None, "First long message from user", &model)
        .expect("begin turn");
    let persistence = Persistence::with_database(db);
    let mut state = AppState::demo();
    state
        .pending_session_titles
        .insert(committed.session_id.clone());

    // 自动标题正常返回：更新数据库标题
    handle_session_title_generated(
        &mut state,
        &persistence,
        &workspace,
        &committed.session_id,
        "First long message from user",
        Some("Concise Generated Title"),
    );
    let sessions = persistence
        .database()
        .expect("db")
        .list_chat_sessions(&workspace, 0, 10)
        .expect("list");
    assert_eq!(sessions[0].title, "Concise Generated Title");

    // 若已被消费或被手动重命名，再次回投不得覆盖
    persistence
        .database()
        .expect("db")
        .rename_chat_session(&workspace, &committed.session_id, "User Manual Title")
        .expect("manual rename");
    state
        .pending_session_titles
        .insert(committed.session_id.clone());
    handle_session_title_generated(
        &mut state,
        &persistence,
        &workspace,
        &committed.session_id,
        "First long message from user",
        Some("Stale Auto Title"),
    );
    let sessions = persistence
        .database()
        .expect("db")
        .list_chat_sessions(&workspace, 0, 10)
        .expect("list");
    assert_eq!(sessions[0].title, "User Manual Title");
}

#[test]
fn handle_session_title_generated_persisted_reports_db_update_and_skips_fallback_and_manual_rename()
{
    let db = Database::open_in_memory().expect("in memory db");
    let workspace = std::path::PathBuf::from("/tmp/lx-title-persisted-ws");
    let model = ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let committed = db
        .begin_turn(&workspace, None, "Initial prompt for daemon title", &model)
        .expect("begin turn");
    let persistence = Persistence::with_database(db);
    let mut state = AppState::demo();

    // 1. 正常生成落库：即使本地无绑定该会话的窗格（changed == false），第二项仍返回 Some(new_title)
    state
        .pending_session_titles
        .insert(committed.session_id.clone());
    let (changed, persisted) = handle_session_title_generated_persisted(
        &mut state,
        &persistence,
        &workspace,
        &committed.session_id,
        "Initial prompt for daemon title",
        Some("Daemon Auto Title"),
    );
    assert!(!changed, "测试态无绑定窗格时本地 UI 变更应为 false");
    assert_eq!(persisted.as_deref(), Some("Daemon Auto Title"));

    // 2. title == None 走 initial_title fallback：不落库且第二项返回 None（绝不广播）
    let committed2 = persistence
        .database()
        .expect("db")
        .begin_turn(&workspace, None, "Fallback session prompt", &model)
        .expect("begin turn 2");
    state
        .pending_session_titles
        .insert(committed2.session_id.clone());
    let (_changed2, persisted2) = handle_session_title_generated_persisted(
        &mut state,
        &persistence,
        &workspace,
        &committed2.session_id,
        "Fallback session prompt",
        None,
    );
    assert!(
        persisted2.is_none(),
        "生成失败走 fallback 不得返回 persisted_title"
    );

    // 3. DB 已被手动 /rename：返回 None 且不覆盖 DB
    persistence
        .database()
        .expect("db")
        .rename_chat_session(&workspace, &committed2.session_id, "Manual Title")
        .expect("manual rename");
    state
        .pending_session_titles
        .insert(committed2.session_id.clone());
    let (changed3, persisted3) = handle_session_title_generated_persisted(
        &mut state,
        &persistence,
        &workspace,
        &committed2.session_id,
        "Fallback session prompt",
        Some("Late Auto Title"),
    );
    assert!(!changed3);
    assert!(
        persisted3.is_none(),
        "DB 已被手动改名时不得返回 persisted_title"
    );
    let sessions = persistence
        .database()
        .expect("db")
        .list_chat_sessions(&workspace, 0, 10)
        .expect("list");
    let target = sessions
        .iter()
        .find(|s| s.external_id == committed2.session_id)
        .expect("session2");
    assert_eq!(target.title, "Manual Title");
}

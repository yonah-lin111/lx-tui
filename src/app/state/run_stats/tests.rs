use std::path::PathBuf;
use std::time::Duration;

use super::*;
use crate::app::docs::DocsEffect;
use crate::app::effects::{Effect, PromptPageDraft};
use crate::app::state::{AppState, Direction, RequestKey, RequestState, RightTab, TodoEditTarget};
use crate::app::update::{
    self, apply_prompt_tree, apply_todo_key, apply_todo_list, begin_todo_edit,
    begin_todo_row_press, click_todo_status, commit_todo_edit, create_tab,
    create_terminal_in_workspace, cycle_page_template_status, cycle_todo_status, drag_todo_to,
    finish_todo_drag, group_todo_by_id_with_next, group_todo_with_next,
    set_current_page_todo_binding,
};
use crate::chat::agent_loop::TurnThroughput;
use crate::chat::events::StopReason;
use crate::db::chat::Usage;
use crate::db::service::Persistence;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::db::{Database, PromptPageRecord, PromptRecord, PromptTodoBinding};
use crate::input::TodoKey;

fn finish_streaming_turn(
    service: &mut Persistence,
    state: &mut AppState,
    pane: crate::tiling::PaneId,
) {
    let key: RequestKey = match state
        .pane_anywhere(pane)
        .map(|target| &target.lx.chat.request)
    {
        Some(RequestState::Streaming { key, .. }) => key.clone(),
        other => panic!("expected streaming state, got {other:?}"),
    };
    assert!(update::on_stream_finished(
        state,
        &key,
        &StopReason::Complete,
        Usage::default(),
        Usage::default(),
        TurnThroughput::default(),
    ));
    service.pump(state);
    assert!(matches!(
        state.pane_anywhere(pane).map(|p| &p.lx.chat.request),
        Some(RequestState::Idle)
    ));
}

fn model_snapshot() -> crate::db::chat::ModelSnapshot {
    crate::db::chat::ModelSnapshot {
        provider: "openai".to_string(),
        model: "gpt-5".to_string(),
        variant: None,
    }
}

fn todo_state(records: Vec<TodoRecord>) -> AppState {
    let mut state = AppState::demo();
    assert!(update::select_right_tab(&mut state, RightTab::Todo));
    let ws_key = update::desired_workspace_scope(&state).to_db_key();
    let scoped = records
        .into_iter()
        .map(|record| record.with_workspace_key(&ws_key))
        .collect();
    apply_todo_list(&mut state, scoped);
    state
}

#[test]
fn run_stats_default_and_activity_summary() {
    let mut stats = RunStats::default();
    assert!(stats.started_at_ms > 0);
    assert!(stats.elapsed() < Duration::from_secs(60));
    assert!(stats.touched_sessions.is_empty());
    assert!(stats.last_session_id.is_none());
    assert!(stats.to_activity_summary().is_empty());

    type CounterCheck = (
        &'static str,
        fn(&mut RunStats),
        fn(&RunActivitySummary) -> usize,
    );
    let checks: [CounterCheck; 9] = [
        (
            "prompts_created",
            |s| s.prompts_created = 2,
            |a| a.prompts_created,
        ),
        (
            "prompt_pages_created",
            |s| s.prompt_pages_created = 3,
            |a| a.prompt_pages_created,
        ),
        (
            "prompt_folders_created",
            |s| s.prompt_folders_created = 1,
            |a| a.prompt_folders_created,
        ),
        ("docs_created", |s| s.docs_created = 4, |a| a.docs_created),
        (
            "doc_folders_created",
            |s| s.doc_folders_created = 2,
            |a| a.doc_folders_created,
        ),
        (
            "todos_created",
            |s| s.todos_created = 5,
            |a| a.todos_created,
        ),
        (
            "todos_completed",
            |s| s.todos_completed = 3,
            |a| a.todos_completed,
        ),
        ("tabs_created", |s| s.tabs_created = 2, |a| a.tabs_created),
        ("panes_split", |s| s.panes_split = 1, |a| a.panes_split),
    ];

    for (name, mutate, read) in checks {
        let mut s = RunStats::default();
        mutate(&mut s);
        let summary = s.to_activity_summary();
        assert!(
            !summary.is_empty(),
            "{name} non-zero should make summary non-empty"
        );
        assert!(read(&summary) > 0, "{name} should propagate to summary");
    }

    stats.prompts_created = 1;
    stats.prompt_pages_created = 2;
    stats.prompt_folders_created = 3;
    stats.docs_created = 4;
    stats.doc_folders_created = 5;
    stats.todos_created = 6;
    stats.todos_completed = 7;
    stats.tabs_created = 8;
    stats.panes_split = 9;
    assert_eq!(
        stats.to_activity_summary(),
        RunActivitySummary {
            prompts_created: 1,
            prompt_pages_created: 2,
            prompt_folders_created: 3,
            docs_created: 4,
            doc_folders_created: 5,
            todos_created: 6,
            todos_completed: 7,
            tabs_created: 8,
            panes_split: 9,
        }
    );
}

#[test]
fn record_touched_session_dedupes_ignores_whitespace_and_tracks_last() {
    let mut stats = RunStats::default();
    stats.record_touched_session("");
    stats.record_touched_session("   \t\n ");
    assert!(stats.touched_sessions.is_empty());
    assert!(stats.touched_session_list().is_empty());
    assert!(stats.last_session_id.is_none());

    stats.record_touched_session("sess-b");
    assert_eq!(stats.last_session_id.as_deref(), Some("sess-b"));
    stats.record_touched_session("  sess-a  ");
    assert_eq!(stats.last_session_id.as_deref(), Some("sess-a"));
    // 再次触达已登记会话时去重集合保持不变，但最近活跃会话必须更新为该会话。
    stats.record_touched_session("sess-b");
    assert_eq!(stats.last_session_id.as_deref(), Some("sess-b"));
    assert_eq!(
        stats.touched_session_list(),
        vec!["sess-a".to_string(), "sess-b".to_string()]
    );
}

#[test]
fn run_usage_snapshot_is_empty_and_total_tokens() {
    let empty = RunUsageSnapshot::default();
    assert!(empty.is_empty());
    assert_eq!(empty.total_tokens(), 0);

    let snapshot = RunUsageSnapshot {
        sessions: 1,
        turns: 2,
        tool_calls: 3,
        requests: 4,
        input_tokens: 10_000,
        output_tokens: 2_500,
        cache_read_tokens: 6_000,
        cache_write_tokens: 1_000,
        total_cost_usd: Some(0.184),
        top_models: vec![RunModelUsage {
            model: "gpt-5".to_string(),
            requests: 4,
            total_cost_usd: Some(0.184),
        }],
    };
    assert!(!snapshot.is_empty());
    assert_eq!(snapshot.total_tokens(), 12_500);

    let saturated = RunUsageSnapshot {
        input_tokens: u64::MAX,
        output_tokens: 10,
        ..RunUsageSnapshot::default()
    };
    assert_eq!(saturated.total_tokens(), u64::MAX);
    assert!(!saturated.is_empty());
}

#[test]
fn tab_creation_and_pane_split_increment_counters_only_on_success() {
    let mut state = AppState::demo();
    assert_eq!(state.run_stats.tabs_created, 0);
    assert_eq!(state.run_stats.panes_split, 0);

    create_tab(&mut state);
    assert_eq!(state.run_stats.tabs_created, 1);

    create_terminal_in_workspace(&mut state, 0);
    assert_eq!(state.run_stats.tabs_created, 2);

    // 越界工作区不会推入新标签，不得计数。
    create_terminal_in_workspace(&mut state, 99);
    assert_eq!(state.run_stats.tabs_created, 2);

    let focus = state.active_tab().layout.focus();
    assert!(update::split_pane(
        &mut state,
        0,
        2,
        focus,
        Direction::Horizontal
    ));
    assert_eq!(state.run_stats.panes_split, 1);

    // 无效工作区/标签/窗格不计数。
    assert!(!update::split_pane(
        &mut state,
        99,
        0,
        focus,
        Direction::Vertical
    ));
    assert!(!update::split_pane(
        &mut state,
        0,
        99,
        focus,
        Direction::Vertical
    ));
    assert!(!update::split_pane(
        &mut state,
        0,
        0,
        crate::tiling::PaneId::alloc(),
        Direction::Vertical
    ));
    assert_eq!(state.run_stats.panes_split, 1);
}

#[test]
fn todo_create_and_completion_counters_avoid_double_counting_non_done_transitions() {
    let mut state = todo_state(Vec::new());

    // 空输入提交不计数。
    assert!(begin_todo_edit(&mut state, TodoEditTarget::New));
    assert!(commit_todo_edit(&mut state));
    assert_eq!(state.run_stats.todos_created, 0);

    // 真正新建 Todo 计 1 次。
    assert!(begin_todo_edit(&mut state, TodoEditTarget::New));
    for ch in "first todo".chars() {
        assert!(apply_todo_key(&mut state, TodoKey::Char(ch)));
    }
    assert!(commit_todo_edit(&mut state));
    assert_eq!(state.run_stats.todos_created, 1);
    assert_eq!(state.run_stats.todos_completed, 0);

    // 编辑既有 Todo 文本不增加 todos_created。
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));
    assert!(apply_todo_key(&mut state, TodoKey::Char('!')));
    assert!(commit_todo_edit(&mut state));
    assert_eq!(state.run_stats.todos_created, 1);

    // Todo -> InProgress 不增加 todos_completed。
    assert!(cycle_todo_status(&mut state));
    assert_eq!(state.todo.items()[0].status, TodoStatus::InProgress);
    assert_eq!(state.run_stats.todos_completed, 0);

    // InProgress -> Done 增加 1。
    assert!(cycle_todo_status(&mut state));
    assert_eq!(state.todo.items()[0].status, TodoStatus::Done);
    assert_eq!(state.run_stats.todos_completed, 1);

    // Done -> Todo 不增加。
    assert!(cycle_todo_status(&mut state));
    assert_eq!(state.todo.items()[0].status, TodoStatus::Todo);
    assert_eq!(state.run_stats.todos_completed, 1);

    // 编辑态 Tab 切换：Todo -> InProgress (+0) -> Done (+1)。
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));
    assert!(apply_todo_key(&mut state, TodoKey::Tab));
    assert_eq!(state.todo.items()[0].status, TodoStatus::InProgress);
    assert_eq!(state.run_stats.todos_completed, 1);
    assert!(apply_todo_key(&mut state, TodoKey::Tab));
    assert_eq!(state.todo.items()[0].status, TodoStatus::Done);
    assert_eq!(state.run_stats.todos_completed, 2);
    assert!(commit_todo_edit(&mut state));

    // 聚合组通过 click_todo_status 切换：2 条一并从 InProgress -> Done 计 2。
    let g1 = TodoRecord::new("group a", TodoStatus::Todo, 1).with_group_id(Some("grp-1".into()));
    let g2 = TodoRecord::new("group b", TodoStatus::Todo, 2).with_group_id(Some("grp-1".into()));
    let mut grouped = todo_state(vec![g1, g2]);
    assert!(click_todo_status(&mut grouped, 0));
    assert_eq!(grouped.todo.items()[0].status, TodoStatus::InProgress);
    assert_eq!(grouped.run_stats.todos_completed, 0);
    assert!(click_todo_status(&mut grouped, 0));
    assert_eq!(grouped.todo.items()[0].status, TodoStatus::Done);
    assert_eq!(grouped.todo.items()[1].status, TodoStatus::Done);
    assert_eq!(grouped.run_stats.todos_completed, 2);
    assert!(click_todo_status(&mut grouped, 0));
    assert_eq!(grouped.todo.items()[0].status, TodoStatus::Todo);
    assert_eq!(grouped.run_stats.todos_completed, 2);
}

#[test]
fn prompt_template_status_cycle_increments_todos_completed_only_on_done() {
    let mut state = AppState::demo();
    let ws = PathBuf::from("/tmp/run-stats-prompt-bind");
    state.workspaces[0].cwd = Some(ws.clone());
    state.prompt.resize(40, 12);

    let prompts = vec![PromptRecord {
        id: 10,
        folder_id: None,
        name: "Alpha".into(),
        content: "&&& add --start\nbody\n&&& add --end\n".into(),
        active_page_id: Some(100),
        pages: vec![PromptPageRecord {
            id: 100,
            position: 0,
            name: "Page 1".into(),
            content: "&&& add --start\nbody\n&&& add --end\n".into(),
            updated_at: 0,
            todo_binding: None,
        }],
    }];
    apply_prompt_tree(&mut state, 0, &ws, Vec::new(), prompts);
    assert!(update::edit_prompt_item(&mut state, 0, 10));

    let mut t1 = TodoRecord::new_on(
        "2026-11-18",
        "bound item",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    t1.id = "todo-bound-1".into();
    state.todo.set_today_date("2026-11-18");
    let _ = state.todo.select_date("2026-11-18");
    state.todo.replace(vec![t1]);
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-bound-1".into()))
    ));

    // Todo -> InProgress (+0)
    assert!(cycle_page_template_status(&mut state));
    assert_eq!(state.todo.items()[0].status, TodoStatus::InProgress);
    assert_eq!(state.run_stats.todos_completed, 0);

    // InProgress -> Done (+1)
    assert!(cycle_page_template_status(&mut state));
    assert_eq!(state.todo.items()[0].status, TodoStatus::Done);
    assert_eq!(state.run_stats.todos_completed, 1);

    // Done -> Todo (+0)
    assert!(cycle_page_template_status(&mut state));
    assert_eq!(state.todo.items()[0].status, TodoStatus::Todo);
    assert_eq!(state.run_stats.todos_completed, 1);
}

#[test]
fn persistence_prompt_page_folder_and_doc_effects_increment_only_on_success() {
    let ws = PathBuf::from("/tmp/run-stats-persistence-ws");

    // 无数据库失败路径：所有创建计数保持 0。
    let mut no_db = Persistence::without_database();
    let mut fail_state = AppState::demo();
    fail_state.active_workspace_mut().cwd = Some(ws.clone());
    fail_state.docs_panel.loaded = true;
    fail_state.effects.push(Effect::CreateFolder {
        workspace: ws.clone(),
        parent_id: None,
        name: "f".into(),
    });
    fail_state.effects.push(Effect::CreatePrompt {
        workspace: ws.clone(),
        folder_id: None,
        name: "p".into(),
    });
    fail_state
        .effects
        .push(Effect::Docs(DocsEffect::CreateFolder {
            parent_id: None,
            name: "df".into(),
        }));
    fail_state.effects.push(Effect::Docs(DocsEffect::CreateDoc {
        folder_id: None,
        name: "d".into(),
        open: false,
    }));
    no_db.pump(&mut fail_state);
    assert!(fail_state.run_stats.to_activity_summary().is_empty());

    // 内存数据库成功路径。
    let db = Database::open_in_memory().expect("in-memory db");
    db.trust_workspace(&ws, "ws").expect("trust workspace");
    let mut service = Persistence::with_database(db);
    let mut state = AppState::demo();
    state.active_workspace_mut().cwd = Some(ws.clone());
    service.pump(&mut state);

    // 1. Prompt 文件夹（两层成功，第三层被 DB 拒绝）。
    state.effects.push(Effect::CreateFolder {
        workspace: ws.clone(),
        parent_id: None,
        name: "root".into(),
    });
    service.pump(&mut state);
    let root_id = state.workspaces[0].prompt_panel.tree.folders()[0].id;
    state.effects.push(Effect::CreateFolder {
        workspace: ws.clone(),
        parent_id: Some(root_id),
        name: "sub".into(),
    });
    service.pump(&mut state);
    let sub_id = state.workspaces[0].prompt_panel.tree.folders()[1].id;
    state.effects.push(Effect::CreateFolder {
        workspace: ws.clone(),
        parent_id: Some(sub_id),
        name: "too-deep".into(),
    });
    service.pump(&mut state);
    assert_eq!(state.run_stats.prompt_folders_created, 2);

    // 2. 新建 Prompt（1 prompt, 0 extra pages）+ 追加 Page（+1 page）。
    state.effects.push(Effect::CreatePrompt {
        workspace: ws.clone(),
        folder_id: None,
        name: "P1".into(),
    });
    service.pump(&mut state);
    let prompt_id = state.workspaces[0].prompt_panel.tree.items()[0].id;
    assert_eq!(state.run_stats.prompts_created, 1);
    assert_eq!(state.run_stats.prompt_pages_created, 0);

    state.effects.push(Effect::CreatePage {
        workspace: ws.clone(),
        id: prompt_id,
        name: "Page 2".into(),
        content: "extra".into(),
        todo_binding: None,
    });
    service.pump(&mut state);
    assert_eq!(state.run_stats.prompt_pages_created, 1);

    // 3. SaveDraft（3 页计 +1 prompt、+2 extra pages；1 页计 +1 prompt、+0 extra pages）。
    state.effects.push(Effect::SaveDraft {
        workspace: ws.clone(),
        folder_id: None,
        name: "Draft3".into(),
        pages: vec![
            PromptPageDraft {
                name: "Page 1".into(),
                content: "a".into(),
                todo_binding: None,
            },
            PromptPageDraft {
                name: "Page 2".into(),
                content: "b".into(),
                todo_binding: None,
            },
            PromptPageDraft {
                name: "Page 3".into(),
                content: "c".into(),
                todo_binding: None,
            },
        ],
        active: 0,
    });
    state.effects.push(Effect::SaveDraft {
        workspace: ws.clone(),
        folder_id: None,
        name: "Draft1".into(),
        pages: vec![PromptPageDraft {
            name: "Page 1".into(),
            content: "solo".into(),
            todo_binding: None,
        }],
        active: 0,
    });
    service.pump(&mut state);
    assert_eq!(state.run_stats.prompts_created, 3);
    assert_eq!(state.run_stats.prompt_pages_created, 3);

    // 4. Docs 文件夹与文档创建。
    state.effects.push(Effect::Docs(DocsEffect::CreateFolder {
        parent_id: None,
        name: "DocFolder".into(),
    }));
    state.effects.push(Effect::Docs(DocsEffect::CreateDoc {
        folder_id: None,
        name: "DocNote".into(),
        open: false,
    }));
    service.pump(&mut state);
    assert_eq!(state.run_stats.doc_folders_created, 1);
    assert_eq!(state.run_stats.docs_created, 1);
}

#[test]
fn chat_turn_load_fork_and_standalone_resume_record_touched_sessions() {
    let ws = PathBuf::from("/tmp/run-stats-chat-ws");
    let db = Database::open_in_memory().expect("in-memory db");
    db.trust_workspace(&ws, "ws").expect("trust workspace");
    let mut service = Persistence::with_database(db);

    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(ws.clone());
    let pane = state.active_tab().layout.focus();

    // 0. 无数据库时 BeginChatTurn 失败，不得登记 touched_sessions。
    let mut no_db = Persistence::without_database();
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request = RequestState::Committing {
        generation: 1,
        draft: "fail first".into(),
        record_history: true,
    };
    state.effects.push(Effect::BeginChatTurn {
        pane,
        generation: 1,
        workspace: ws.clone(),
        session_id: None,
        draft: "fail first".into(),
        attachments: Vec::new(),
        model: model_snapshot(),
        is_prompt_turn: true,
    });
    no_db.pump(&mut state);
    assert!(state.run_stats.touched_sessions.is_empty());
    assert!(state.run_stats.last_session_id.is_none());

    // 1. BeginChatTurn 成功落库新建会话 s1。
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request = RequestState::Committing {
        generation: 1,
        draft: "hello first".into(),
        record_history: true,
    };
    state.effects.push(Effect::BeginChatTurn {
        pane,
        generation: 1,
        workspace: ws.clone(),
        session_id: None,
        draft: "hello first".into(),
        attachments: Vec::new(),
        model: model_snapshot(),
        is_prompt_turn: true,
    });
    service.pump(&mut state);
    let s1 = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.chat.session_id.clone())
        .expect("s1 created");
    assert_eq!(state.run_stats.touched_session_list(), vec![s1.clone()]);
    assert_eq!(
        state.run_stats.last_session_id.as_deref(),
        Some(s1.as_str())
    );

    // 结算当前轮回 Idle，以便后续新建会话 / 切会话 / Fork 测试。
    finish_streaming_turn(&mut service, &mut state, pane);

    // 2. BeginChatTurn 新建第二个会话 s2（先解绑当前窗格会话）。
    assert!(update::new_session(&mut state, pane));
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request = RequestState::Committing {
        generation: 2,
        draft: "hello second".into(),
        record_history: true,
    };
    state.effects.push(Effect::BeginChatTurn {
        pane,
        generation: 2,
        workspace: ws.clone(),
        session_id: None,
        draft: "hello second".into(),
        attachments: Vec::new(),
        model: model_snapshot(),
        is_prompt_turn: true,
    });
    service.pump(&mut state);
    let s2 = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.chat.session_id.clone())
        .expect("s2 created");
    assert_ne!(s1, s2);
    assert_eq!(
        state.run_stats.last_session_id.as_deref(),
        Some(s2.as_str())
    );
    assert_eq!(state.run_stats.touched_sessions.len(), 2);

    finish_streaming_turn(&mut service, &mut state, pane);

    // 3. LoadChatSession 切回 s1：last_session_id 更新为 s1，不重复增加集合大小。
    state.effects.push(Effect::LoadChatSession {
        pane,
        session_id: s1.clone(),
        intent: crate::app::effects::LoadChatIntent::Open,
    });
    service.pump(&mut state);
    assert_eq!(
        state.run_stats.last_session_id.as_deref(),
        Some(s1.as_str())
    );
    assert_eq!(state.run_stats.touched_sessions.len(), 2);

    // 加载不存在的会话不得写入 touched_sessions。
    state.effects.push(Effect::LoadChatSession {
        pane,
        session_id: "sess-does-not-exist".into(),
        intent: crate::app::effects::LoadChatIntent::Open,
    });
    service.pump(&mut state);
    assert!(
        !state
            .run_stats
            .touched_sessions
            .contains("sess-does-not-exist")
    );
    assert_eq!(
        state.run_stats.last_session_id.as_deref(),
        Some(s1.as_str())
    );

    // 4. ForkChatSession 派生 s3 并加载到窗格。
    state.effects.push(Effect::ForkChatSession {
        pane,
        workspace: ws.clone(),
        session_id: s1.clone(),
        before: None,
    });
    service.pump(&mut state);
    let s3 = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.chat.session_id.clone())
        .expect("s3 forked");
    assert_ne!(s3, s1);
    assert_ne!(s3, s2);
    assert!(state.run_stats.touched_sessions.contains(&s3));
    assert_eq!(
        state.run_stats.last_session_id.as_deref(),
        Some(s3.as_str())
    );

    // 5. 独立模式 `--session` 启动恢复（`resume_chat_session_into_pane`）。
    let mut standalone = AppState::standalone_lx();
    standalone.active_workspace_mut().cwd = Some(ws.clone());
    let standalone_pane = standalone.standalone_pane_id().expect("standalone pane");
    assert!(!service.resume_chat_session_into_pane(
        &mut standalone,
        standalone_pane,
        &ws,
        "missing-standalone-session",
    ));
    assert!(standalone.run_stats.touched_sessions.is_empty());

    assert!(service.resume_chat_session_into_pane(&mut standalone, standalone_pane, &ws, &s1,));
    assert_eq!(
        standalone.run_stats.touched_session_list(),
        vec![s1.clone()]
    );
    assert_eq!(
        standalone.run_stats.last_session_id.as_deref(),
        Some(s1.as_str())
    );
}

#[test]
fn delete_chat_session_clears_last_session_id_but_keeps_touched_sessions() {
    struct HomeGuard(PathBuf);
    impl Drop for HomeGuard {
        fn drop(&mut self) {
            crate::platform::set_test_env(None, None);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let home = std::env::temp_dir().join(format!("lx-run-stats-del-{nanos:x}"));
    std::fs::create_dir_all(&home).expect("create temp home");
    crate::platform::set_test_env(Some(home.clone()), None);
    let _guard = HomeGuard(home);

    let ws = PathBuf::from("/tmp/run-stats-delete-ws");
    let db = Database::open_in_memory().expect("in-memory db");
    db.trust_workspace(&ws, "ws").expect("trust workspace");
    let mut service = Persistence::with_database(db);

    let mut state = AppState::standalone_lx();
    state.active_workspace_mut().cwd = Some(ws.clone());
    let pane = state.standalone_pane_id().expect("standalone pane");

    // 依次创建 s1、s2，使 last_session_id 指向 s2。
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request = RequestState::Committing {
        generation: 1,
        draft: "first".into(),
        record_history: true,
    };
    state.effects.push(Effect::BeginChatTurn {
        pane,
        generation: 1,
        workspace: ws.clone(),
        session_id: None,
        draft: "first".into(),
        attachments: Vec::new(),
        model: model_snapshot(),
        is_prompt_turn: true,
    });
    service.pump(&mut state);
    let s1 = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.chat.session_id.clone())
        .expect("s1");
    finish_streaming_turn(&mut service, &mut state, pane);

    assert!(update::new_session(&mut state, pane));
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request = RequestState::Committing {
        generation: 2,
        draft: "second".into(),
        record_history: true,
    };
    state.effects.push(Effect::BeginChatTurn {
        pane,
        generation: 2,
        workspace: ws.clone(),
        session_id: None,
        draft: "second".into(),
        attachments: Vec::new(),
        model: model_snapshot(),
        is_prompt_turn: true,
    });
    service.pump(&mut state);
    let s2 = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.chat.session_id.clone())
        .expect("s2");
    finish_streaming_turn(&mut service, &mut state, pane);
    assert_eq!(
        state.run_stats.last_session_id.as_deref(),
        Some(s2.as_str())
    );

    // 删除非最近会话 s1：last_session_id 仍保留 s2，touched_sessions 也不移除 s1。
    state.effects.push(Effect::DeleteChatSession {
        workspace: ws.clone(),
        session_id: s1.clone(),
    });
    service.pump(&mut state);
    assert_eq!(
        state.run_stats.last_session_id.as_deref(),
        Some(s2.as_str())
    );
    assert!(state.run_stats.touched_sessions.contains(&s1));
    assert!(state.run_stats.touched_sessions.contains(&s2));

    // 删除不存在会话：不得误清 last_session_id。
    state.effects.push(Effect::DeleteChatSession {
        workspace: ws.clone(),
        session_id: "sess-missing".into(),
    });
    service.pump(&mut state);
    assert_eq!(
        state.run_stats.last_session_id.as_deref(),
        Some(s2.as_str())
    );

    // 删除最近会话 s2：last_session_id 必须清空为 None，但 touched_sessions 必须保留以便计费汇总。
    state.effects.push(Effect::DeleteChatSession {
        workspace: ws.clone(),
        session_id: s2.clone(),
    });
    service.pump(&mut state);
    assert_eq!(state.run_stats.last_session_id, None);
    assert!(state.run_stats.touched_sessions.contains(&s1));
    assert!(state.run_stats.touched_sessions.contains(&s2));
}

#[test]
fn user_shell_session_creation_records_touched_session() {
    let ws = PathBuf::from("/tmp/run-stats-user-shell-ws");
    let db = Database::open_in_memory().expect("in-memory db");
    db.trust_workspace(&ws, "ws").expect("trust workspace");
    let persistence = Persistence::with_database(db);

    let mut state = AppState::standalone_lx();
    state.active_workspace_mut().cwd = Some(ws);
    let pane = state.standalone_pane_id().expect("standalone pane");
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .import_full_text("!echo hello");
    assert!(update::try_send(&mut state, pane));

    let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
    let mut streams = crate::event::chat::ChatStreams::default();
    assert!(crate::event::chat::user_shell::pump_user_shells(
        &mut state,
        &mut streams,
        &sender,
        &persistence,
    ));

    let sid = state
        .pane_anywhere(pane)
        .and_then(|p| p.lx.chat.session_id.clone())
        .expect("user shell session created");
    assert!(state.run_stats.touched_sessions.contains(&sid));
    assert_eq!(
        state.run_stats.last_session_id.as_deref(),
        Some(sid.as_str())
    );
}

#[test]
fn merging_non_done_todos_into_done_item_increments_todos_completed() {
    // 1. group_todo_with_next：Done(0) 向下吞并 Todo(1) -> +1
    let d1 = TodoRecord::new("done-1", TodoStatus::Done, 0);
    let t1 = TodoRecord::new("todo-1", TodoStatus::Todo, 1);
    let t2 = TodoRecord::new("todo-2", TodoStatus::InProgress, 2);
    let mut state = todo_state(vec![d1, t1, t2]);
    assert_eq!(state.todo.selected(), Some(0));
    assert!(group_todo_with_next(&mut state));
    assert_eq!(state.todo.items()[1].status, TodoStatus::Done);
    assert_eq!(state.run_stats.todos_completed, 1);

    // 2. group_todo_by_id_with_next：已含 2 条 Done 的聚合组吞并 InProgress(2) -> 再 +1
    let done_id = state.todo.items()[0].id.clone();
    assert!(group_todo_by_id_with_next(&mut state, &done_id));
    assert_eq!(state.todo.items()[2].status, TodoStatus::Done);
    assert_eq!(state.run_stats.todos_completed, 2);

    // 3. group_todo_with_next：Todo 锚点向下吞并 Done 项时变为 Todo，不得增加 todos_completed
    let t_anchor = TodoRecord::new("todo-anchor", TodoStatus::Todo, 0);
    let d_next = TodoRecord::new("done-next", TodoStatus::Done, 1);
    let mut rev_state = todo_state(vec![t_anchor, d_next]);
    assert_eq!(rev_state.todo.selected(), Some(0));
    assert!(group_todo_with_next(&mut rev_state));
    assert_eq!(rev_state.todo.items()[1].status, TodoStatus::Todo);
    assert_eq!(rev_state.run_stats.todos_completed, 0);

    // 4. finish_todo_drag：把 Todo(0) 拖入 Done(1) -> +1；再把 Done(2) 拖入 Done 组 -> +0
    let drag_todo = TodoRecord::new("drag-todo", TodoStatus::Todo, 0);
    let drag_done_target = TodoRecord::new("drag-done-target", TodoStatus::Done, 1);
    let drag_done_extra = TodoRecord::new("drag-done-extra", TodoStatus::Done, 2);
    let mut drag_state = todo_state(vec![drag_todo, drag_done_target, drag_done_extra]);
    let now = std::time::Instant::now();
    begin_todo_row_press(&mut drag_state, 0, now);
    assert!(drag_state.todo_drag.is_some());
    assert!(drag_todo_to(&mut drag_state, Some(1)));
    assert!(finish_todo_drag(&mut drag_state));
    assert_eq!(drag_state.todo.items()[1].status, TodoStatus::Done);
    assert_eq!(drag_state.run_stats.todos_completed, 1);

    assert!(begin_todo_row_press(
        &mut drag_state,
        2,
        now + Duration::from_secs(1)
    ));
    assert!(drag_todo_to(&mut drag_state, Some(0)));
    assert!(finish_todo_drag(&mut drag_state));
    assert_eq!(drag_state.run_stats.todos_completed, 1);
}

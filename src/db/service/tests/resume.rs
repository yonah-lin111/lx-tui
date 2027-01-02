//! `/resume` 端到端：列表回投 → 回车 → 会话真的装回窗格。
//!
//! 走生产路径（`open_history` → `Effect::ListChatSessions` → `apply_slash_enter`
//! → `Effect::LoadChatSession`），断言窗格的历史视图与绑定会话都被重建，
//! 而不只是"面板关掉了"。

use super::tests::{state_with_cwd, temp_db_path, trusted_service, workspace_path};
use super::*;
use crate::app::effects::Effect;
use crate::app::state::lx::slash::{SlashCommand, SlashPanel};
use crate::tiling::PaneId;

/// 在 `cwd` 落一轮完整会话，返回 session id。
fn seed_session(database: &Database, cwd: &std::path::Path, text: &str) -> String {
    let committed = database
        .begin_turn(
            cwd,
            None,
            text,
            &crate::db::chat::ModelSnapshot {
                provider: "example".into(),
                model: "example-chat".into(),
                variant: Some("high".into()),
            },
        )
        .expect("begin turn");
    database
        .finish(
            cwd,
            &committed.assistant_message_id,
            &[crate::db::chat::ChatPart {
                position: 0,
                kind: "text".into(),
                content: format!("re: {text}"),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            }],
            &crate::db::chat::TurnOutcome::Complete {
                stop_reason: Some("end_turn".into()),
            },
            crate::db::chat::Usage::default(),
        )
        .expect("finish turn");
    committed.session_id
}

/// 焦点窗格标识（`/resume` 的发起窗格）。
fn focused_pane(state: &AppState) -> PaneId {
    state.active_tab().layout.focus()
}

/// 打开 `/resume` 并跑完列表回投，返回条目数。
fn open_history_list(service: &mut Persistence, state: &mut AppState) -> usize {
    let pane = focused_pane(state);
    assert!(
        crate::app::update::open_history(state, pane),
        "打开历史面板"
    );
    service.pump(state);
    match state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.slash.clone())
    {
        Some(SlashPanel::History(panel)) => panel.entries.len(),
        other => panic!("历史面板未填充: {other:?}"),
    }
}

#[test]
fn resume_selected_session_loads_history_into_pane() {
    let (mut service, mut state, cwd, _) = trusted_service("resume-enter");
    let session_id = seed_session(service.db.as_ref().expect("db"), &cwd, "first question");

    let count = open_history_list(&mut service, &mut state);
    assert_eq!(count, 1, "列表应含刚播种的会话");

    // 高亮唯一条目后回车（等价于 `/resume` 面板上按 Enter）。
    let pane = focused_pane(&state);
    assert!(crate::app::update::apply_slash_enter(&mut state, pane));
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::LoadChatSession { .. })),
        "回车须入队 LoadChatSession: {:?}",
        state.effects
    );
    service.pump(&mut state);

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.chat.session_id.as_deref(),
        Some(session_id.as_str()),
        "会话必须真的绑定回窗格（不只是关掉面板）"
    );
    assert!(
        !target.lx.chat.messages.is_empty(),
        "历史消息必须真的装回窗格，而不是空视图"
    );
    assert!(
        target.lx.chat.session_title.is_some(),
        "恢复会话后应将数据库中的会话标题同步回填至窗格顶边框标题槽"
    );
    assert!(target.lx.slash.is_none(), "面板关闭");
}

#[test]
fn resume_enter_binds_model_selection_from_snapshot() {
    let (mut service, mut state, cwd, _) = trusted_service("resume-model");
    seed_session(service.db.as_ref().expect("db"), &cwd, "hello");
    open_history_list(&mut service, &mut state);

    let pane = focused_pane(&state);
    crate::app::update::apply_slash_enter(&mut state, pane);
    service.pump(&mut state);

    let selection = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.chat.selection.clone())
        .expect("会话模型快照恢复为窗格选择");
    assert_eq!(selection.provider, "example");
    assert_eq!(selection.model, "example-chat");
}

#[test]
fn resume_command_opens_history_panel_from_slash_command() {
    let (mut service, mut state, cwd, _) = trusted_service("resume-command");
    seed_session(service.db.as_ref().expect("db"), &cwd, "hello");
    let pane = focused_pane(&state);
    assert!(crate::app::update::apply_slash_command(
        &mut state,
        pane,
        SlashCommand::Resume
    ));
    service.pump(&mut state);
    assert!(
        matches!(
            state.pane_anywhere(pane).and_then(|t| t.lx.slash.as_ref()),
            Some(SlashPanel::History(panel)) if panel.entries.len() == 1
        ),
        "`/resume` 命令打开并填充历史列表"
    );
}

#[test]
fn resume_enter_through_key_route_binds_session() {
    // 真实按键路径：`/resume` → ↑/↓ 高亮 → Enter。按键路由是 `Routed::Lx`，
    // 这里直接复用 `input::route` 产出的 `LxInput`，断言它落到同一套 update。
    let (mut service, mut state, cwd, _) = trusted_service("resume-keys");
    let session_id = seed_session(service.db.as_ref().expect("db"), &cwd, "via keys");
    open_history_list(&mut service, &mut state);
    let pane = focused_pane(&state);

    let enter = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    let routed = crate::input::route(
        enter,
        alacritty_terminal::term::TermMode::empty(),
        crate::app::state::FocusedContainer::Panes,
        None,
        true,
    );
    let Some(crate::input::Routed::Lx(command)) = routed else {
        panic!("Enter 在 lx 页应路由为 LxInput");
    };
    crate::app::update::apply_lx_input(&mut state, command);
    service.pump(&mut state);

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.chat.session_id.as_deref(),
        Some(session_id.as_str()),
        "按键路径同样必须真的绑定会话"
    );
    assert!(!target.lx.chat.messages.is_empty(), "历史必须装回");
}

#[test]
fn rename_does_not_reorder_sessions_by_updated_time() {
    // 改备注名不该把会话顶到"最近活动"最前：改名只改 title。
    let (mut service, mut state, cwd, _) = trusted_service("resume-rename-order");
    let older = seed_session(service.db.as_ref().expect("db"), &cwd, "older");
    let newer = seed_session(service.db.as_ref().expect("db"), &cwd, "newer");
    let db = service.db.as_ref().expect("db");
    // 让 older 的 updated_at_ms 明显更早（模拟"很久没聊"）。
    db.conn
        .execute(
            "UPDATE agent_session SET updated_at_ms = 1, last_message_at_ms = 1 WHERE external_id = ?1",
            rusqlite::params![older],
        )
        .expect("backdate older");
    let order_before: Vec<String> = service
        .db
        .as_ref()
        .expect("db")
        .list_chat_sessions(&cwd, 0, 50)
        .expect("list")
        .into_iter()
        .map(|summary| summary.external_id)
        .collect();
    assert_eq!(order_before, vec![newer.clone(), older.clone()]);

    // 通过编辑模态改名 older 并跑完落库。
    let pane = focused_pane(&state);
    assert!(crate::app::update::open_history(&mut state, pane));
    service.pump(&mut state);
    let index = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone()) {
        Some(SlashPanel::History(panel)) => panel
            .entries
            .iter()
            .position(|entry| entry.session_id == older)
            .expect("older listed"),
        other => panic!("history panel: {other:?}"),
    };
    assert!(crate::app::update::hover_lx_slash(&mut state, pane, index));
    assert!(crate::app::update::open_resume_session_edit(
        &mut state, pane
    ));
    if let Some(crate::app::overlay::Overlay::ResumeSessionEdit(edit)) = state.overlay.as_mut() {
        edit.input.clear();
        edit.input.insert_str("renamed older");
    }
    assert!(crate::app::update::apply_resume_session_edit_key(
        &mut state,
        crate::app::actions::OverlayKey::Enter
    ));
    service.pump(&mut state);

    let order_after: Vec<String> = service
        .db
        .as_ref()
        .expect("db")
        .list_chat_sessions(&cwd, 0, 50)
        .expect("list")
        .into_iter()
        .map(|summary| summary.external_id)
        .collect();
    assert_eq!(order_after, order_before, "改名不改变排序");
    let titles: Vec<String> = service
        .db
        .as_ref()
        .expect("db")
        .list_chat_sessions(&cwd, 0, 50)
        .expect("list")
        .into_iter()
        .map(|summary| summary.title)
        .collect();
    assert!(
        titles.iter().any(|title| title == "renamed older"),
        "{titles:?}"
    );
}

#[test]
fn delete_through_modal_removes_session_and_updates_panel() {
    let (mut service, mut state, cwd, _) = trusted_service("resume-delete-e2e");
    let doomed = seed_session(service.db.as_ref().expect("db"), &cwd, "doomed");
    let keep = seed_session(service.db.as_ref().expect("db"), &cwd, "keep");
    let pane = focused_pane(&state);
    assert!(crate::app::update::open_history(&mut state, pane));
    service.pump(&mut state);
    let index = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone()) {
        Some(SlashPanel::History(panel)) => panel
            .entries
            .iter()
            .position(|entry| entry.session_id == doomed)
            .expect("doomed listed"),
        other => panic!("history panel: {other:?}"),
    };
    assert!(crate::app::update::hover_lx_slash(&mut state, pane, index));
    assert!(crate::app::update::open_resume_session_edit(
        &mut state, pane
    ));
    // 两次 ^D：进入确认、确认删除。
    crate::app::update::apply_resume_session_edit_key(
        &mut state,
        crate::app::actions::OverlayKey::Remove,
    );
    crate::app::update::apply_resume_session_edit_key(
        &mut state,
        crate::app::actions::OverlayKey::Remove,
    );
    service.pump(&mut state);

    let remaining: Vec<String> = service
        .db
        .as_ref()
        .expect("db")
        .list_chat_sessions(&cwd, 0, 50)
        .expect("list")
        .into_iter()
        .map(|summary| summary.external_id)
        .collect();
    assert_eq!(remaining, vec![keep], "库中只剩未被删的会话");
    let target = state.pane_anywhere(pane).expect("pane");
    let Some(SlashPanel::History(panel)) = target.lx.slash.as_ref() else {
        panic!("/resume 面板保持打开");
    };
    assert!(
        panel.entries.iter().all(|entry| entry.session_id != doomed),
        "列表就地移除该行"
    );
}

/// `/resume` 跨工作区共用：同一仓库的主 checkout 与 linked worktree 看到同一份列表，
/// 且主 checkout 未登记时也能列出（`ensure_workspace` 兜底），而不是静默变空。
#[test]
fn resume_lists_shared_sessions_across_worktrees() {
    let (mut service, mut state, main_cwd, _) = trusted_service("resume-shared");
    let worktree_cwd = workspace_path("resume-shared-wt");
    // 主 checkout 落一条会话。
    let session_id = seed_session(
        service.db.as_ref().expect("db"),
        &main_cwd,
        "shared question",
    );

    let workspace = state.active_workspace_mut();
    workspace.cwd = Some(worktree_cwd.clone());
    workspace.git = Some(crate::app::state::WorkspaceGit {
        repo_root: main_cwd.clone(),
        checkout_path: worktree_cwd,
        is_linked: true,
        branch: Some("feat/x".into()),
        main_branch: Some("dev".into()),
    });

    let count = open_history_list(&mut service, &mut state);
    assert_eq!(count, 1, "worktree 应看到主 checkout 的会话");
    let pane = focused_pane(&state);
    let entry_id = match state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.slash.clone())
    {
        Some(SlashPanel::History(panel)) => panel.entries[0].session_id.clone(),
        other => panic!("历史面板未填充: {other:?}"),
    };
    assert_eq!(entry_id, session_id);
}

/// 只开过 worktree（主 checkout 从未被登记）时，`/resume` 仍能列出并加载共享会话。
#[test]
fn resume_ensures_unregistered_repo_root_before_listing() {
    let db_path = temp_db_path("resume-unregistered");
    let database = Database::open(&db_path).expect("db opens");
    let repo_root = workspace_path("resume-unregistered-root");
    // 会话写在仓库根下，但 workspace 行尚未登记（模拟只打开过 worktree）。
    database
        .begin_turn(
            &repo_root,
            None,
            "hidden",
            &crate::db::chat::ModelSnapshot {
                provider: "example".into(),
                model: "example-chat".into(),
                variant: None,
            },
        )
        .expect("begin turn");
    let mut state = state_with_cwd(&workspace_path("resume-unregistered-wt"));
    state.active_workspace_mut().git = Some(crate::app::state::WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: workspace_path("resume-unregistered-wt"),
        is_linked: true,
        branch: Some("feat/x".into()),
        main_branch: Some("dev".into()),
    });
    let mut service = Persistence::with_database(database);

    let count = open_history_list(&mut service, &mut state);
    assert_eq!(count, 1, "未登记主 checkout 也要能列出共享会话");
}

#[test]
fn resume_restores_persisted_model_switches() {
    let (mut service, mut state, cwd, _) = trusted_service("resume-model-switches");
    let session_id = seed_session(service.db.as_ref().expect("db"), &cwd, "initial turn");
    let pane = focused_pane(&state);

    // 先加载会话到窗格
    open_history_list(&mut service, &mut state);
    crate::app::update::apply_slash_enter(&mut state, pane);
    service.pump(&mut state);

    // D6/D7：仅切换模型选择（未发送新提示词）只持久化会话选择，不立即写 agent_model_switch。
    crate::app::update::finish_model_selection(
        &mut state,
        pane,
        crate::config::ai::ModelSelection {
            provider: "9router".into(),
            model: "deepseek-v4.1-flash".into(),
            variant: Some("max".into()),
        },
    );
    service.pump(&mut state);

    // 未发送前 /resume：恢复已持久化选择，但时间线无模型更新卡。
    crate::app::update::new_session(&mut state, pane);
    open_history_list(&mut service, &mut state);
    crate::app::update::apply_slash_enter(&mut state, pane);
    service.pump(&mut state);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .model_switch
            .is_empty(),
        "未发送新提示词前 /resume 不应出现伪造的模型更新卡"
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .selection
            .as_ref()
            .map(|s| (s.provider.as_str(), s.model.as_str(), s.variant.as_deref())),
        Some(("9router", "deepseek-v4.1-flash", Some("max")))
    );

    // 以新模型提交下一条真人提示词，原子写入锚定 agent_model_switch 记录。
    let db = service.db.as_ref().expect("db");
    let to_model = crate::db::chat::ModelSnapshot {
        provider: "9router".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("max".into()),
    };
    let to_identity = crate::chat::agent::ModelIdentity {
        display_name: "DeepSeek V4.1 Flash".into(),
        provider_id: "9router".into(),
        model_id: "deepseek-v4.1-flash".into(),
        variant: Some("max".into()),
        supports_image_input: false,
    };
    let names = std::collections::HashMap::new();
    let committed = db
        .begin_turn_with_context(
            &cwd,
            Some(&session_id),
            "second turn after model switch",
            &[],
            &to_model,
            "native",
            &crate::db::chat::BeginTurnContext {
                is_prompt_turn: true,
                cd_project_cwd: None,
                to_identity: Some(&to_identity),
                instruction_sources: &[],
                model_display_names: &names,
            },
        )
        .expect("begin turn with anchored model switch");
    assert!(committed.model_switch.is_some());
    db.finish(
        &cwd,
        &committed.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("end_turn".into()),
        },
        crate::db::chat::Usage::default(),
    )
    .expect("finish second turn");

    // 开启新会话清空窗格内存，再通过 /resume 重新加载原会话，验证持久化的切换记录被完整恢复。
    crate::app::update::new_session(&mut state, pane);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .model_switch
            .is_empty()
    );
    open_history_list(&mut service, &mut state);
    crate::app::update::apply_slash_enter(&mut state, pane);
    service.pump(&mut state);

    let switches = &state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .model_switch
        .switches;
    assert_eq!(
        switches.len(),
        1,
        "/resume 后必须从数据库恢复模型切换时间线"
    );
    assert_eq!(switches[0].to_provider, "9router");
    assert_eq!(switches[0].to_model, "deepseek-v4.1-flash");
    assert_eq!(switches[0].to_variant.as_deref(), Some("max"));
    assert_eq!(
        switches[0].after_user_sequence,
        Some(committed.user_sequence)
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .session_id
            .as_deref(),
        Some(session_id.as_str())
    );
}

#[test]
fn resume_missing_session_clears_loading_flag_without_sidebar_entry() {
    let (mut service, mut state, _, _) = trusted_service("resume-missing-clears-loading");
    let pane = focused_pane(&state);

    assert!(crate::app::update::resume_session(
        &mut state,
        pane,
        "missing-session-id"
    ));
    assert_eq!(
        state.agent_entry_count(),
        0,
        "lx 侧栏条目只来自终端 Agent 探测，加载会话不再凭空产生条目"
    );

    service.pump(&mut state);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        !target.lx.chat.loading_session,
        "failed load must clear loading_session"
    );
    assert!(
        state.agent_entries().is_empty(),
        "failed load must not leave a phantom lx entry in sidebar"
    );
}

#[test]
fn resume_distinguishes_native_and_hybrid_and_switches_entry_mode() {
    let (mut service, mut state, cwd, _) = trusted_service("resume-entry-mode");
    let db = service.db.as_ref().expect("db");
    let native_id = seed_session(db, &cwd, "native question");
    let hybrid_turn = db
        .begin_turn_with_attachments_and_mode(
            &cwd,
            None,
            "hybrid question",
            &[],
            &crate::db::chat::ModelSnapshot {
                provider: "example".into(),
                model: "example-chat".into(),
                variant: None,
            },
            "hybrid",
        )
        .expect("begin hybrid turn");
    let hybrid_id = hybrid_turn.session_id;

    let count = open_history_list(&mut service, &mut state);
    assert_eq!(count, 2);
    let pane = focused_pane(&state);
    let entries = match state.pane_anywhere(pane).unwrap().lx.slash.as_ref() {
        Some(SlashPanel::History(panel)) => panel.entries.clone(),
        other => panic!("unexpected slash panel: {other:?}"),
    };
    let native_entry = entries
        .iter()
        .find(|e| e.session_id == native_id)
        .expect("native entry");
    let hybrid_entry = entries
        .iter()
        .find(|e| e.session_id == hybrid_id)
        .expect("hybrid entry");
    assert_eq!(native_entry.entry_mode.as_deref(), Some("native"));
    assert_eq!(hybrid_entry.entry_mode.as_deref(), Some("hybrid"));
    assert!(
        native_entry
            .tag_label(native_entry.updated_at_ms)
            .starts_with("[Native] [")
    );
    assert!(
        hybrid_entry
            .tag_label(hybrid_entry.updated_at_ms)
            .starts_with("[Hybrid] [")
    );

    // 在 Native 窗格打开 Hybrid 会话：自动切换到 Hybrid 并请求加载外部实例。
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.entry,
        crate::app::state::LxEntry::Native
    );
    assert!(crate::app::update::resume_session(
        &mut state, pane, &hybrid_id
    ));
    service.pump(&mut state);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.entry,
        crate::app::state::LxEntry::Hybrid
    );
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::LoadExternalAgents { session_id, .. } if session_id == &hybrid_id
    )));

    // 再从 Hybrid 窗格打开 Native 会话：自动切回 Native 并触发清理旧 Hybrid 外部实例。
    state.effects.clear();
    assert!(crate::app::update::resume_session(
        &mut state, pane, &native_id
    ));
    service.pump(&mut state);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.entry,
        crate::app::state::LxEntry::Native
    );
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::CancelExternalAgents { session_id, .. } if session_id == &hybrid_id
    )));
}

/// 切换模型时持久化层必须用窗格真实 cwd 探测 `AGENTS.md`，补齐 `core/agents_md` 后
/// 重新渲染权威 `injected_prompt`，并把时间线与模型选择同步到共享同一会话的所有窗格。
#[test]
fn set_chat_session_model_injects_agents_md_sources_into_prompt_and_syncs_panes() {
    let (mut service, mut state, cwd, _) = trusted_service("model-switch-agents-md");
    std::fs::create_dir_all(&cwd).expect("cwd");
    std::fs::write(cwd.join("AGENTS.md"), "Project rules from the pane cwd.\n").expect("agents");
    let session_id = seed_session(service.db.as_ref().expect("db"), &cwd, "hello");

    let pane_a = focused_pane(&state);
    open_history_list(&mut service, &mut state);
    assert!(crate::app::update::apply_slash_enter(&mut state, pane_a));
    service.pump(&mut state);

    // 第二个窗格绑定同一会话：切换模型后两边的选择与时间线都必须同步。
    let pane_b = state
        .active_tab_mut()
        .split_pane(pane_a, ratatui::layout::Direction::Vertical)
        .expect("split");
    {
        let target = state.pane_mut_anywhere(pane_b).expect("pane b");
        target.lx.chat.session_id = Some(session_id.clone());
        target.lx.chat.selection = Some(crate::config::ai::ModelSelection {
            provider: "example".into(),
            model: "example-chat".into(),
            variant: Some("high".into()),
        });
    }

    let selection = crate::config::ai::ModelSelection {
        provider: "9router".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("max".into()),
    };
    crate::app::update::finish_model_selection(&mut state, pane_a, selection.clone());
    service.pump(&mut state);

    let switches = service
        .db
        .as_ref()
        .expect("db")
        .model_switches(&cwd, &session_id)
        .expect("switches");
    assert_eq!(switches.len(), 1, "切换必须落库");
    let switch = &switches[0];
    assert!(
        switch
            .updated_sources
            .iter()
            .any(|source| source == crate::chat::agent::SOURCE_CORE_AGENTS_MD),
        "updated_sources 必须补齐 core/agents_md: {:?}",
        switch.updated_sources
    );
    assert!(
        switch.injected_prompt.contains("Active instruction files:"),
        "落库提示词必须包含指令文件来源: {}",
        switch.injected_prompt
    );
    assert!(
        switch
            .injected_prompt
            .contains(&cwd.join("AGENTS.md").display().to_string()),
        "落库提示词必须包含窗格 cwd 下的 AGENTS.md: {}",
        switch.injected_prompt
    );

    for pane in [pane_a, pane_b] {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(
            target.lx.chat.selection.as_ref(),
            Some(&selection),
            "所有同会话窗格都必须同步模型选择"
        );
        assert_eq!(
            target.lx.model_switch.switches.len(),
            1,
            "所有同会话窗格都必须拿到真实切换记录"
        );
        assert_eq!(target.lx.model_switch.switches[0].id, switch.id);
    }
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn models_for_draft_turn() -> crate::app::state::ModelsSnapshot {
    use crate::config::ai::{
        AiSettings, ModelConfig, ModelLimit, ModelSelection, ProviderConfig, ProviderOptions,
        ProviderTransport,
    };
    let mut settings = AiSettings::empty();
    settings.enabled_providers = vec!["p".into()];
    settings.providers.insert(
        "p".into(),
        ProviderConfig {
            id: "p".into(),
            kind: ProviderTransport::OpenaiCompatible,
            name: "P".into(),
            options: ProviderOptions {
                api_key: Some("test-key".into()),
                base_url: "http://127.0.0.1:1/v1".into(),
            },
            models: std::iter::once((
                "m".into(),
                ModelConfig {
                    id: "m".into(),
                    name: "M".into(),
                    transport: None,
                    limit: Some(ModelLimit {
                        context: 100_000,
                        output: 4_096,
                    }),
                    modalities: None,
                    variants: std::collections::BTreeMap::new(),
                    variant: None,
                    pricing: None,
                    extra: serde_json::Map::new(),
                },
            ))
            .collect(),
            extra: serde_json::Map::new(),
        },
    );
    settings.default_model = Some(ModelSelection {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    });
    crate::app::state::ModelsSnapshot { settings }
}

#[test]
fn draft_cd_persists_session_cwd_on_first_begin_chat_turn() {
    let (mut service, mut state, cwd, _) = trusted_service("draft-cd-persist");
    std::fs::create_dir_all(&cwd).expect("cwd");
    let target_dir = workspace_path("draft-cd-persist-target");
    std::fs::create_dir_all(&target_dir).expect("target_dir");
    let _guards = (TempDirGuard(cwd.clone()), TempDirGuard(target_dir.clone()));
    let canonical_target = crate::chat::tools::cwd::canonical_or_self(&target_dir);

    state.models = models_for_draft_turn();
    let pane = focused_pane(&state);
    assert!(crate::app::update::apply_session_cwd_switched(
        &mut state,
        pane,
        None,
        &canonical_target,
        None,
        true,
        true,
    ));
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.replace_input("first prompt after draft cd");
    }
    assert!(crate::app::update::try_send(&mut state, pane));
    service.pump(&mut state);

    let target = state.pane_anywhere(pane).expect("pane");
    let session_id = target
        .lx
        .chat
        .session_id
        .clone()
        .expect("session created on first turn");
    assert_eq!(
        service.session_cwd(&cwd, &session_id),
        Some(canonical_target.clone()),
        "草稿态 /cd 必须在首轮 BeginChatTurn 成功落库时持久化到 agent_session.cwd"
    );
    assert_eq!(
        target.lx.cwd_switch.active_cwd,
        Some(canonical_target),
        "首轮提交后窗格内存 active_cwd 保持生效"
    );
}

#[test]
fn resume_validates_and_hydrates_persisted_cwd_and_switches() {
    let (mut service, mut state, cwd, _) = trusted_service("resume-cwd-hydrate");
    std::fs::create_dir_all(&cwd).expect("cwd");
    let ext_dir = workspace_path("resume-cwd-hydrate-ext");
    std::fs::create_dir_all(&ext_dir).expect("ext_dir");
    let _guards = (TempDirGuard(cwd.clone()), TempDirGuard(ext_dir.clone()));
    let canonical_ws = crate::chat::tools::cwd::canonical_or_self(&cwd);
    let canonical_ext = crate::chat::tools::cwd::canonical_or_self(&ext_dir);

    let (sess_ext, sess_startup) = {
        let db = service.db.as_ref().expect("db");
        let s1 = seed_session(db, &cwd, "ext session");
        db.record_cwd_switch(
            &cwd,
            &crate::db::chat::CwdSwitchCommit {
                session_id: s1.clone(),
                from_cwd: canonical_ws.to_string_lossy().into_owned(),
                to_cwd: canonical_ext.to_string_lossy().into_owned(),
                source: crate::db::chat::CwdSwitchSource::User,
                injected_prompt: "Working directory switched".into(),
            },
        )
        .expect("record switch");
        let s2 = seed_session(db, &cwd, "startup session");
        db.set_session_cwd(&cwd, &s2, Some(&canonical_ws))
            .expect("set startup cwd");
        (s1, s2)
    };

    let pane = focused_pane(&state);
    assert!(crate::app::update::resume_session(
        &mut state, pane, &sess_ext
    ));
    service.pump(&mut state);

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.cwd_switch.active_cwd,
        Some(canonical_ext.clone()),
        "/resume 必须恢复仍存在于磁盘上的持久工作目录"
    );
    assert_eq!(
        target.lx.cwd_switch.approved_external_dirs,
        vec![canonical_ext.clone()],
        "/resume 恢复的持久化目录必须登记到本次会话已批准外部目录"
    );
    assert_eq!(target.lx.cwd_switch.switches.len(), 1);
    assert_eq!(target.lx.chat.project_root, Some(canonical_ext.clone()));
    assert_eq!(
        crate::app::update::lx_mention_root_for_pane(&state, pane),
        Some(canonical_ext)
    );
    assert!(target.lx.toast.is_none(), "目录存在时不弹缺失警告");

    // 持久化 cwd 恰好等于启动工作区目录时，active_cwd 必须归一为 None 且不登记外部批准。
    assert!(crate::app::update::resume_session(
        &mut state,
        pane,
        &sess_startup
    ));
    service.pump(&mut state);

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, None);
    assert!(target.lx.cwd_switch.approved_external_dirs.is_empty());
    assert!(target.lx.cwd_switch.switches.is_empty());
    assert_eq!(
        crate::app::update::lx_mention_root_for_pane(&state, pane),
        Some(cwd)
    );
}

#[test]
fn resume_with_missing_saved_directory_reverts_clears_db_and_warns_in_pane() {
    let (mut service, mut state, cwd, _) = trusted_service("resume-cwd-missing");
    std::fs::create_dir_all(&cwd).expect("cwd");
    let missing_dir = workspace_path("resume-cwd-missing-gone");
    std::fs::create_dir_all(&missing_dir).expect("missing_dir");
    let _ws_guard = TempDirGuard(cwd.clone());

    let session_id = {
        let db = service.db.as_ref().expect("db");
        let sid = seed_session(db, &cwd, "missing dir session");
        db.set_session_cwd(&cwd, &sid, Some(&missing_dir))
            .expect("persist missing_dir");
        sid
    };
    std::fs::remove_dir_all(&missing_dir).expect("remove saved dir");

    let pane = focused_pane(&state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target
            .lx
            .cwd_switch
            .approve_external_dir(PathBuf::from("/stale-approved"));
    }
    assert!(crate::app::update::resume_session(
        &mut state,
        pane,
        &session_id
    ));
    service.pump(&mut state);

    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.cwd_switch.active_cwd, None,
        "目录缺失必须回退为启动工作区（None）"
    );
    assert!(
        target.lx.cwd_switch.approved_external_dirs.is_empty(),
        "目录缺失回退时必须清空已批准外部目录"
    );
    assert_eq!(
        service.session_cwd(&cwd, &session_id),
        None,
        "缺失目录的失效 DB 覆盖必须被清理为 NULL"
    );
    assert_eq!(
        crate::app::update::lx_mention_root_for_pane(&state, pane),
        Some(cwd.clone())
    );
    assert_eq!(
        target
            .lx
            .toast
            .as_ref()
            .map(|t| (t.kind, t.message.as_str())),
        Some((
            crate::app::toast::ToastKind::Warning,
            text::cwd_missing_reverted_toast(
                &crate::chat::tools::cwd::abbreviate_home(&missing_dir),
                &crate::chat::tools::cwd::abbreviate_home(&cwd),
            )
            .as_str(),
        )),
        "必须在窗格内弹出 Warning Toast 提示回退"
    );
}

#[test]
fn resume_restores_active_cwd_and_latest_user_mention_cwd_separately() {
    let (mut service, mut state, cwd, _) = trusted_service("resume-mixed-cwd");
    std::fs::create_dir_all(&cwd).expect("cwd");
    let dir_b = workspace_path("resume-mixed-cwd-b");
    let dir_c = workspace_path("resume-mixed-cwd-c");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    std::fs::create_dir_all(&dir_c).expect("dir_c");
    let _guards = (
        TempDirGuard(cwd.clone()),
        TempDirGuard(dir_b.clone()),
        TempDirGuard(dir_c.clone()),
    );
    let canonical_ws = crate::chat::tools::cwd::canonical_or_self(&cwd);
    let canonical_b = crate::chat::tools::cwd::canonical_or_self(&dir_b);
    let canonical_c = crate::chat::tools::cwd::canonical_or_self(&dir_c);

    let (sess_mixed, sess_tool_only) = {
        let db = service.db.as_ref().expect("db");
        let s1 = seed_session(db, &cwd, "mixed session");
        db.record_cwd_switch(
            &cwd,
            &crate::db::chat::CwdSwitchCommit {
                session_id: s1.clone(),
                from_cwd: canonical_ws.to_string_lossy().into_owned(),
                to_cwd: canonical_b.to_string_lossy().into_owned(),
                source: crate::db::chat::CwdSwitchSource::User,
                injected_prompt: "Working directory switched to B".into(),
            },
        )
        .expect("record user switch");
        db.record_cwd_switch(
            &cwd,
            &crate::db::chat::CwdSwitchCommit {
                session_id: s1.clone(),
                from_cwd: canonical_b.to_string_lossy().into_owned(),
                to_cwd: canonical_c.to_string_lossy().into_owned(),
                source: crate::db::chat::CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("record tool switch");

        let s2 = seed_session(db, &cwd, "tool only session");
        db.record_cwd_switch(
            &cwd,
            &crate::db::chat::CwdSwitchCommit {
                session_id: s2.clone(),
                from_cwd: canonical_ws.to_string_lossy().into_owned(),
                to_cwd: canonical_c.to_string_lossy().into_owned(),
                source: crate::db::chat::CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("record tool only");
        (s1, s2)
    };

    let pane = focused_pane(&state);

    // 1. 混合 [User(/B), Tool(/C)]：active_cwd 恢复 /C，mention_cwd 恢复 /B。
    assert!(crate::app::update::resume_session(
        &mut state,
        pane,
        &sess_mixed
    ));
    service.pump(&mut state);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, Some(canonical_c.clone()));
    assert_eq!(target.lx.cwd_switch.mention_cwd, Some(canonical_b.clone()));
    assert_eq!(
        crate::app::update::lx_mention_root_for_pane(&state, pane),
        Some(canonical_b)
    );

    // 2. 仅 Tool(/C)：active_cwd 恢复 /C，mention_cwd 为 None（@ 面板保持启动目录）。
    assert!(crate::app::update::resume_session(
        &mut state,
        pane,
        &sess_tool_only
    ));
    service.pump(&mut state);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, Some(canonical_c.clone()));
    assert_eq!(target.lx.cwd_switch.mention_cwd, None);
    assert_eq!(
        crate::app::update::lx_mention_root_for_pane(&state, pane),
        Some(cwd.clone())
    );

    // 3. 混合会话中 User 目录 (/B) 已被删除而 Tool 目录 (/C) 仍在：active_cwd 保持 /C，mention_cwd 回退 None。
    std::fs::remove_dir_all(&dir_b).expect("remove dir_b");
    assert!(crate::app::update::resume_session(
        &mut state,
        pane,
        &sess_mixed
    ));
    service.pump(&mut state);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, Some(canonical_c));
    assert_eq!(target.lx.cwd_switch.mention_cwd, None);
    assert_eq!(
        crate::app::update::lx_mention_root_for_pane(&state, pane),
        Some(cwd)
    );
}

#[test]
fn resume_restores_draft_cd_mention_cwd_with_zero_switches_and_after_tool_switch() {
    let (mut service, mut state, cwd, _) = trusted_service("resume-draft-cd-mention");
    std::fs::create_dir_all(&cwd).expect("cwd");
    let dir_b = workspace_path("resume-draft-cd-b");
    let dir_c = workspace_path("resume-draft-cd-c");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    std::fs::create_dir_all(&dir_c).expect("dir_c");
    let _guards = (
        TempDirGuard(cwd.clone()),
        TempDirGuard(dir_b.clone()),
        TempDirGuard(dir_c.clone()),
    );
    let canonical_b = crate::chat::tools::cwd::canonical_or_self(&dir_b);
    let canonical_c = crate::chat::tools::cwd::canonical_or_self(&dir_c);

    let (sess_draft_only, sess_draft_then_tool) = {
        let db = service.db.as_ref().expect("db");
        // (a) 草稿态 `/cd /B` → 首轮发送：仅 `agent_session.cwd = /B`，`agent_cwd_switch` 为空。
        let s1 = seed_session(db, &cwd, "draft cd only");
        db.set_session_cwd(&cwd, &s1, Some(&canonical_b))
            .expect("persist draft cwd");

        // (b) 草稿态 `/cd /B` → 首轮发送 → Agent `change_directory(/C)`：
        //     `agent_session.cwd = /C`，`agent_cwd_switch = [Tool(/B -> /C)]`。
        let s2 = seed_session(db, &cwd, "draft cd then tool");
        db.set_session_cwd(&cwd, &s2, Some(&canonical_b))
            .expect("persist draft cwd for s2");
        db.record_cwd_switch(
            &cwd,
            &crate::db::chat::CwdSwitchCommit {
                session_id: s2.clone(),
                from_cwd: canonical_b.to_string_lossy().into_owned(),
                to_cwd: canonical_c.to_string_lossy().into_owned(),
                source: crate::db::chat::CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("record tool switch");
        (s1, s2)
    };

    let pane = focused_pane(&state);

    // (a) `/resume` 恢复草稿态 `/cd /B` 会话：active_cwd 与 mention_cwd 均为 Some(/B)。
    assert!(crate::app::update::resume_session(
        &mut state,
        pane,
        &sess_draft_only
    ));
    service.pump(&mut state);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, Some(canonical_b.clone()));
    assert_eq!(target.lx.cwd_switch.mention_cwd, Some(canonical_b.clone()));
    assert_eq!(
        crate::app::update::lx_mention_root_for_pane(&state, pane),
        Some(canonical_b.clone())
    );

    // (b) `/resume` 恢复草稿态 `/cd /B` + Agent `change_directory(/C)` 会话：
    //     active_cwd 恢复 /C，mention_cwd 保留 /B。
    assert!(crate::app::update::resume_session(
        &mut state,
        pane,
        &sess_draft_then_tool
    ));
    service.pump(&mut state);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, Some(canonical_c));
    assert_eq!(target.lx.cwd_switch.mention_cwd, Some(canonical_b.clone()));
    assert_eq!(
        crate::app::update::lx_mention_root_for_pane(&state, pane),
        Some(canonical_b)
    );
}

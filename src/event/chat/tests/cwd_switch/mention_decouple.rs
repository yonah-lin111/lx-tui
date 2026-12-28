//! Agent `change_directory` 与用户手动 `/cd` 对 `@` 面板解耦的事件流回归测试。

use super::*;

#[tokio::test]
async fn manual_cd_to_agent_active_cwd_updates_mention_cwd_and_persists_user_record() {
    let fixture = Fixture::new("cd-align-mention");
    let sub_dir = fixture.workspace().join("packages/app");
    std::fs::create_dir_all(&sub_dir).expect("create sub dir");
    let canonical_sub = canonical_or_self(&sub_dir);
    let canonical_ws = canonical_or_self(fixture.workspace());

    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        fixture.workspace(),
        &session_id,
        SandboxPlan::for_turn(&SandboxSettings::default(), fixture.workspace()),
    );

    // 1. Agent 先调用 `change_directory("packages/app")`：`active_cwd` 变为 /B，但 `mention_cwd` 保持 None（/A）。
    let cd_args = serde_json::json!({ "directory": "packages/app" }).to_string();
    let transport = FakeTransport::new(
        vec![
            tool_calls(&[("call-cd-1", "change_directory", &cd_args, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        fixture.workspace(),
        executor,
        &transport,
        |_, _, _, _| panic!("workspace subdir must not prompt for approval"),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    processes.shutdown().await;

    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(pane.lx.cwd_switch.active_cwd, Some(canonical_sub.clone()));
    assert_eq!(pane.lx.cwd_switch.mention_cwd, None);
    assert_eq!(
        update::lx_mention_root_for_pane(&state, key.pane),
        Some(fixture.workspace().to_path_buf())
    );

    // 2. 切回 Idle 后，用户手动执行 `/cd <packages/app>`：
    //    尽管 `active_cwd` 已在 /B，`mention_cwd` 仍在 /A，不得被 `"Already in ..."` 拦掉。
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.chat.request = RequestState::Idle;
    }
    let (sender, mut receiver) = mpsc::unbounded_channel::<AppEvent>();
    streams.set_event_sender(sender.clone());
    let mut env = ManualCdEnv {
        streams: &mut streams,
        sender: &sender,
        receiver: &mut receiver,
        persistence: &persistence,
    };
    let cd_cmd = format!("/cd {}", sub_dir.display());
    assert!(env.submit(&mut state, key.pane, &cd_cmd).await);

    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(pane.lx.cwd_switch.active_cwd, Some(canonical_sub.clone()));
    assert_eq!(pane.lx.cwd_switch.mention_cwd, Some(canonical_sub.clone()));
    assert_eq!(
        update::lx_mention_root_for_pane(&state, key.pane),
        Some(canonical_sub.clone())
    );
    assert_eq!(
        pane.lx.toast.as_ref().map(|t| (t.kind, t.message.as_str())),
        Some((
            ToastKind::Default,
            text::cwd_switched_toast(&abbreviate_home(&canonical_sub)).as_str()
        ))
    );
    let switches = persistence.cwd_switches(fixture.workspace(), &session_id);
    assert_eq!(
        switches.len(),
        2,
        "必须补落一条 User 记录供 /resume 恢复 mention_cwd"
    );
    assert_eq!(switches[0].source, CwdSwitchSource::Tool);
    assert_eq!(switches[1].source, CwdSwitchSource::User);
    assert_eq!(switches[1].to_cwd, canonical_sub.to_string_lossy());
    assert!(
        switches[1].injected_prompt.is_empty(),
        "Agent 已在目标目录时不应向模型注入冗余 <system-update>"
    );
    assert_eq!(
        crate::app::state::LxCwdSwitch::latest_user_switch_cwd(&switches),
        Some(canonical_sub.clone())
    );

    // 3. 再次执行 `/cd <packages/app>`：此时 active_cwd 与 mention_cwd 均已在 /B，应提示 Already in 且不新增记录。
    assert!(env.submit(&mut state, key.pane, &cd_cmd).await);
    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(
        pane.lx.toast.as_ref().map(|t| (t.kind, t.message.as_str())),
        Some((
            ToastKind::Warning,
            text::cwd_already_in_toast(&abbreviate_home(&canonical_sub)).as_str()
        ))
    );
    assert_eq!(
        persistence
            .cwd_switches(fixture.workspace(), &session_id)
            .len(),
        2
    );
    assert_eq!(
        state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .cwd_switch
            .startup_cwd,
        Some(fixture.workspace().to_path_buf())
    );
    assert_ne!(canonical_ws, canonical_sub);
}

#[tokio::test]
async fn agent_return_to_startup_keeps_user_mention_cwd_until_empty_cd_resets() {
    let fixture = Fixture::new("cd-agent-return-startup");
    let sub_dir = fixture.workspace().join("sub-b");
    std::fs::create_dir_all(&sub_dir).expect("create sub_dir");
    let canonical_sub = canonical_or_self(&sub_dir);
    let canonical_ws = canonical_or_self(fixture.workspace());

    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    let saved_streaming = state
        .pane_anywhere(key.pane)
        .expect("pane")
        .lx
        .chat
        .request
        .clone();
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.chat.request = RequestState::Idle;
    }

    let mut streams = ChatStreams::default();
    let (sender, mut receiver) = mpsc::unbounded_channel::<AppEvent>();
    streams.set_event_sender(sender.clone());

    // 1. 用户先手动 `/cd <sub_dir>`：active_cwd == Some(/B) 且 mention_cwd == Some(/B)。
    {
        let mut env = ManualCdEnv {
            streams: &mut streams,
            sender: &sender,
            receiver: &mut receiver,
            persistence: &persistence,
        };
        let cd_b = format!("/cd {}", sub_dir.display());
        assert!(env.submit(&mut state, key.pane, &cd_b).await);
    }
    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(pane.lx.cwd_switch.active_cwd, Some(canonical_sub.clone()));
    assert_eq!(pane.lx.cwd_switch.mention_cwd, Some(canonical_sub.clone()));

    // 2. Agent 调用 `change_directory(<startup>)` 回到启动目录：
    //    `active_cwd == None`，`startup_cwd == Some(/A)`，`mention_cwd` 与 `@` 面板仍保持 /B。
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.chat.request = saved_streaming;
    }
    let (processes, executor) = spawn_test_executor(
        &canonical_sub,
        &session_id,
        SandboxPlan::for_turn(&SandboxSettings::default(), &canonical_sub),
    );
    let cd_back_args =
        serde_json::json!({ "directory": canonical_ws.display().to_string() }).to_string();
    let transport = FakeTransport::new(
        vec![
            tool_calls(
                &[("call-cd-back", "change_directory", &cd_back_args, 0)],
                None,
            ),
            final_response("returned", None),
        ],
        StopReason::Complete,
    );
    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        &canonical_sub,
        executor,
        &transport,
        |_, _, _, _| panic!("returning to startup workspace must not prompt for approval"),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    processes.shutdown().await;

    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(pane.lx.cwd_switch.active_cwd, None);
    assert_eq!(
        pane.lx.cwd_switch.startup_cwd,
        Some(fixture.workspace().to_path_buf())
    );
    assert_eq!(pane.lx.cwd_switch.mention_cwd, Some(canonical_sub.clone()));
    assert_eq!(
        update::lx_mention_root_for_pane(&state, key.pane),
        Some(canonical_sub)
    );

    // 3. 随后用户执行空参数 `/cd `：将 `mention_cwd` 与 `@` 面板重置回启动目录 /A。
    if let Some(target) = state.pane_mut_anywhere(key.pane) {
        target.lx.chat.request = RequestState::Idle;
    }
    streams.set_event_sender(sender.clone());
    let mut env = ManualCdEnv {
        streams: &mut streams,
        sender: &sender,
        receiver: &mut receiver,
        persistence: &persistence,
    };
    assert!(env.submit(&mut state, key.pane, "/cd ").await);

    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(pane.lx.cwd_switch.active_cwd, None);
    assert_eq!(pane.lx.cwd_switch.mention_cwd, None);
    assert_eq!(
        update::lx_mention_root_for_pane(&state, key.pane),
        Some(fixture.workspace().to_path_buf())
    );
    let switches = persistence.cwd_switches(fixture.workspace(), &session_id);
    assert_eq!(
        crate::app::state::LxCwdSwitch::latest_user_switch_cwd(&switches),
        Some(canonical_ws)
    );
}

#[test]
fn rewind_restores_mixed_user_and_tool_active_and_mention_cwd() {
    use crate::app::effects::{Effect, RewindRequest};
    use crate::app::state::RewindAction;
    use crate::db::chat::{CwdSwitchCommit, Usage};

    let fixture = Fixture::new("cd-rewind-mixed-mention");
    let dir_b = fixture.root.join("ext-b");
    let dir_c = fixture.root.join("ext-c");
    let dir_d = fixture.root.join("ext-d");
    for d in [&dir_b, &dir_c, &dir_d] {
        std::fs::create_dir_all(d).expect("dir");
    }
    let canonical_ws = canonical_or_self(fixture.workspace());
    let canonical_b = canonical_or_self(&dir_b);
    let canonical_c = canonical_or_self(&dir_c);
    let canonical_d = canonical_or_self(&dir_d);

    let db = fixture.database();
    let persistence = Persistence::with_database_at(fixture.reopen(), fixture.db_path());
    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let finish_turn = |text: &str, sid: Option<&str>| {
        let turn = db
            .begin_turn(fixture.workspace(), sid, text, &model)
            .expect("turn");
        db.finish(
            fixture.workspace(),
            &turn.assistant_message_id,
            &[],
            &crate::db::chat::TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
        )
        .expect("finish");
        turn
    };

    let turn1 = finish_turn("turn 1", None);
    db.record_cwd_switch(
        fixture.workspace(),
        &CwdSwitchCommit {
            session_id: turn1.session_id.clone(),
            from_cwd: canonical_ws.to_string_lossy().into_owned(),
            to_cwd: canonical_b.to_string_lossy().into_owned(),
            source: CwdSwitchSource::User,
            injected_prompt: "User -> B".into(),
        },
    )
    .expect("user B");
    let _turn2 = finish_turn("turn 2", Some(&turn1.session_id));
    db.record_cwd_switch(
        fixture.workspace(),
        &CwdSwitchCommit {
            session_id: turn1.session_id.clone(),
            from_cwd: canonical_b.to_string_lossy().into_owned(),
            to_cwd: canonical_c.to_string_lossy().into_owned(),
            source: CwdSwitchSource::Tool,
            injected_prompt: String::new(),
        },
    )
    .expect("tool C");
    let turn3 = finish_turn("turn 3", Some(&turn1.session_id));
    db.record_cwd_switch(
        fixture.workspace(),
        &CwdSwitchCommit {
            session_id: turn1.session_id.clone(),
            from_cwd: canonical_c.to_string_lossy().into_owned(),
            to_cwd: canonical_d.to_string_lossy().into_owned(),
            source: CwdSwitchSource::User,
            injected_prompt: "User -> D".into(),
        },
    )
    .expect("user D");

    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    state.models = models_with();
    let pane = state.active_tab().layout.focus();
    state.effects.push(Effect::LoadChatSession {
        pane,
        session_id: turn1.session_id.clone(),
        intent: crate::app::effects::LoadChatIntent::Open,
    });
    let mut mut_persistence = Persistence::with_database(fixture.reopen());
    mut_persistence.pump(&mut state);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, Some(canonical_d.clone()));
    assert_eq!(target.lx.cwd_switch.mention_cwd, Some(canonical_d));

    // Rewind 删除 turn 3 后，剩余记录为 [User(/B), Tool(/C)]：active_cwd == /C，mention_cwd == /B。
    let rev = db.session_revision(&turn1.session_id).expect("rev");
    let req = RewindRequest {
        pane,
        session_id: turn1.session_id.clone(),
        target_user_message_id: turn3.user_message_id,
        expected_revision: u64::try_from(rev).expect("rev u64"),
        action: RewindAction::RevertAndDelete,
        workspace: fixture.workspace().to_path_buf(),
        input_at_open: String::new(),
        user_text: "turn 3".into(),
        operation_id: "op-rewind-turn3".into(),
    };
    let outcome = crate::event::chat::rewind::execute_rewind(&db, fixture.workspace(), &req);
    assert!(crate::event::chat::rewind::handle_rewind_finished(
        &mut state,
        &persistence,
        pane,
        &turn1.session_id,
        fixture.workspace(),
        "op-rewind-turn3",
        outcome,
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, Some(canonical_c.clone()));
    assert_eq!(target.lx.cwd_switch.mention_cwd, Some(canonical_b.clone()));
    assert_eq!(
        update::lx_mention_root_for_pane(&state, pane),
        Some(canonical_b.clone())
    );

    // 独立校验 validate_pane_active_cwd：active_cwd (/C) 失效时不破坏仍有效的 mention_cwd (/B)。
    std::fs::remove_dir_all(&dir_c).expect("remove dir_c");
    assert!(crate::event::chat::stream_start::validate_pane_active_cwd(
        &mut state,
        &persistence,
        pane,
        Some(fixture.workspace()),
        Some(&turn1.session_id),
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, None);
    assert_eq!(target.lx.cwd_switch.mention_cwd, Some(canonical_b));

    // 当 mention_cwd (/B) 也失效而 active_cwd 已有效（None）时：独立清空 mention_cwd 且返回 false（未回退 active_cwd）。
    std::fs::remove_dir_all(&dir_b).expect("remove dir_b");
    assert!(!crate::event::chat::stream_start::validate_pane_active_cwd(
        &mut state,
        &persistence,
        pane,
        Some(fixture.workspace()),
        Some(&turn1.session_id),
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.mention_cwd, None);
    assert_eq!(
        update::lx_mention_root_for_pane(&state, pane),
        Some(fixture.workspace().to_path_buf())
    );
}

#[test]
fn rewind_before_tool_switch_preserves_draft_cd_mention_cwd() {
    use crate::app::effects::{Effect, RewindRequest};
    use crate::app::state::RewindAction;
    use crate::db::chat::{CwdSwitchCommit, Usage};

    let fixture = Fixture::new("cd-rewind-draft-mention");
    let dir_b = fixture.root.join("draft-b");
    let dir_c = fixture.root.join("tool-c");
    std::fs::create_dir_all(&dir_b).expect("dir_b");
    std::fs::create_dir_all(&dir_c).expect("dir_c");
    let canonical_b = canonical_or_self(&dir_b);
    let canonical_c = canonical_or_self(&dir_c);

    let db = fixture.database();
    let persistence = Persistence::with_database_at(fixture.reopen(), fixture.db_path());
    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let finish_turn = |text: &str, sid: Option<&str>| {
        let turn = db
            .begin_turn(fixture.workspace(), sid, text, &model)
            .expect("turn");
        db.finish(
            fixture.workspace(),
            &turn.assistant_message_id,
            &[],
            &crate::db::chat::TurnOutcome::Complete {
                stop_reason: Some("complete".into()),
            },
            Usage::default(),
        )
        .expect("finish");
        turn
    };

    // 草稿态 `/cd /B` 后发首轮（仅写 agent_session.cwd = /B，无 agent_cwd_switch 行），
    // 第 2 轮中 Agent 调用 `change_directory(/C)` 产生首条 Tool(/B -> /C) 记录。
    let turn1 = finish_turn("turn 1", None);
    db.set_session_cwd(fixture.workspace(), &turn1.session_id, Some(&canonical_b))
        .expect("set draft cwd");
    let turn2 = finish_turn("turn 2", Some(&turn1.session_id));
    db.record_cwd_switch(
        fixture.workspace(),
        &CwdSwitchCommit {
            session_id: turn1.session_id.clone(),
            from_cwd: canonical_b.to_string_lossy().into_owned(),
            to_cwd: canonical_c.to_string_lossy().into_owned(),
            source: CwdSwitchSource::Tool,
            injected_prompt: String::new(),
        },
    )
    .expect("tool C");

    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(fixture.workspace().to_path_buf());
    state.models = models_with();
    let pane = state.active_tab().layout.focus();
    state.effects.push(Effect::LoadChatSession {
        pane,
        session_id: turn1.session_id.clone(),
        intent: crate::app::effects::LoadChatIntent::Open,
    });
    let mut mut_persistence = Persistence::with_database(fixture.reopen());
    mut_persistence.pump(&mut state);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.cwd_switch.active_cwd, Some(canonical_c));
    assert_eq!(target.lx.cwd_switch.mention_cwd, Some(canonical_b.clone()));

    // `/rewind` 删除 turn 2（撤销 Tool(/B -> /C)）：agent_session.cwd 回滚到 /B，
    // switches 为空，但 mention_cwd 必须保留 Some(/B)。
    let rev = db.session_revision(&turn1.session_id).expect("rev");
    let req = RewindRequest {
        pane,
        session_id: turn1.session_id.clone(),
        target_user_message_id: turn2.user_message_id,
        expected_revision: u64::try_from(rev).expect("rev u64"),
        action: RewindAction::RevertAndDelete,
        workspace: fixture.workspace().to_path_buf(),
        input_at_open: String::new(),
        user_text: "turn 2".into(),
        operation_id: "op-rewind-draft-tool".into(),
    };
    let outcome = crate::event::chat::rewind::execute_rewind(&db, fixture.workspace(), &req);
    assert!(crate::event::chat::rewind::handle_rewind_finished(
        &mut state,
        &persistence,
        pane,
        &turn1.session_id,
        fixture.workspace(),
        "op-rewind-draft-tool",
        outcome,
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.cwd_switch.switches.is_empty());
    assert_eq!(target.lx.cwd_switch.active_cwd, Some(canonical_b.clone()));
    assert_eq!(target.lx.cwd_switch.mention_cwd, Some(canonical_b.clone()));
    assert_eq!(
        update::lx_mention_root_for_pane(&state, pane),
        Some(canonical_b)
    );
}

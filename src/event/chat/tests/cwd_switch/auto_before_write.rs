//! 写工具前工作区自动切换（`AutoBeforeWrite`）与 `/rewind` 协同的事件层端到端测试。

use super::*;

fn init_git_repo_with_worktree(main_repo: &Path, wt_path: &Path, branch: &str) {
    let run_git = |cwd: &Path, args: &[&str]| {
        let out = Command::new("git")
            .current_dir(cwd)
            .args(args)
            .output()
            .expect("git command");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(main_repo, &["init"]);
    run_git(main_repo, &["config", "user.email", "test@example.com"]);
    run_git(main_repo, &["config", "user.name", "Test"]);
    std::fs::write(main_repo.join("README.md"), "init\n").expect("seed readme");
    run_git(main_repo, &["add", "README.md"]);
    run_git(main_repo, &["commit", "-m", "init"]);
    if let Some(parent) = wt_path.parent() {
        std::fs::create_dir_all(parent).expect("wt parent");
    }
    run_git(
        main_repo,
        &[
            "worktree",
            "add",
            "-b",
            branch,
            wt_path.to_str().expect("utf8 wt"),
        ],
    );
}

struct NonTempExtDir {
    path: PathBuf,
}

impl NonTempExtDir {
    fn new(label: &str) -> Option<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let path = home.join(format!(
            ".lx-test-event-ext-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).ok()?;
        Some(Self { path })
    }
}

impl Drop for NonTempExtDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[tokio::test]
async fn auto_switch_before_write_nested_worktree_persists_user_card_and_writes() {
    let fixture = Fixture::new("auto-cd-wt");
    let main_repo = fixture.workspace();
    let wt_feat = main_repo.join(".worktrees/feat");
    init_git_repo_with_worktree(main_repo, &wt_feat, "feat/auto-cd");
    let wt_canon = canonical_or_self(&wt_feat);

    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        main_repo,
        &session_id,
        SandboxPlan::for_turn(&SandboxSettings::default(), main_repo),
    );
    let write_args = serde_json::json!({
        "path": ".worktrees/feat/src/app.rs",
        "content": "pub fn app() {}\n"
    })
    .to_string();
    let transport = FakeTransport::new(
        vec![
            tool_calls(&[("call-w-wt", "write", &write_args, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );

    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        main_repo,
        executor,
        &transport,
        |_, _, _, _| panic!("same-repo worktree auto-switch must not prompt for approval"),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        std::fs::read_to_string(wt_feat.join("src/app.rs")).expect("written in worktree"),
        "pub fn app() {}\n"
    );
    assert!(!wt_feat.join(".worktrees").exists());
    assert_eq!(
        persistence.session_cwd(main_repo, &session_id),
        Some(wt_canon.clone())
    );
    let switches = persistence.cwd_switches(main_repo, &session_id);
    assert_eq!(switches.len(), 1);
    assert_eq!(switches[0].source, CwdSwitchSource::Tool);
    assert!(
        switches[0].injected_prompt.is_empty(),
        "AutoBeforeWrite 不应写入跨轮 injected_prompt: {:?}",
        switches[0].injected_prompt
    );
    let pane = state.pane_anywhere(key.pane).expect("pane");
    assert_eq!(pane.lx.cwd_switch.active_cwd, Some(wt_canon));
    assert!(pane.lx.cwd_switch.approved_external_dirs.is_empty());
    assert_eq!(pane.lx.cwd_switch.switches.len(), 1);
    assert_eq!(pane.lx.cwd_switch.switches[0].source, CwdSwitchSource::Tool);

    // 验证时间线渲染为内联 `■ Change directory` 工具卡（位于 `■ Write` 与后续正文 `done` 之前），
    // 且消息底部不再出现 `◆ Working directory`。
    let area = Rect::new(0, 0, 100, 30);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    let mut pane_cache = crate::ui::main_content::lx::PaneCache::default();
    crate::ui::main_content::lx::render(area, &mut buf, &pane.lx, true, None, &mut pane_cache);
    let rendered = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let cd_pos = rendered
        .find("■ Change directory")
        .expect("rendered timeline missing inline ■ Change directory card");
    let write_pos = rendered
        .find("■ Write")
        .expect("rendered timeline missing ■ Write card");
    let done_pos = rendered
        .find("done")
        .expect("rendered timeline missing assistant tail text");
    assert!(
        cd_pos < write_pos && write_pos < done_pos,
        "Change directory must appear inline before Write and tail text:\n{rendered}"
    );
    assert!(
        !rendered.contains("◆ Working directory"),
        "auto switch must not emit trailing ◆ Working directory:\n{rendered}"
    );

    processes.shutdown().await;
}

#[tokio::test]
async fn auto_switch_before_write_external_repo_approves_then_writes_and_denies_without_write() {
    let Some(ext_holder) = NonTempExtDir::new("approve") else {
        return;
    };
    let ext_dir = ext_holder.path.clone();
    let ext_canon = canonical_or_self(&ext_dir);

    // 1. 批准外部目录：弹出 Directory switch approval 面板，批准后落库留卡并当场完成写入。
    let fixture = Fixture::new("auto-cd-ext-approve");
    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        fixture.workspace(),
        &session_id,
        SandboxPlan::for_turn(&state.sandbox, fixture.workspace()),
    );
    let write_args = serde_json::json!({
        "path": ext_dir.join("hello.txt").display().to_string(),
        "content": "approved write\n"
    })
    .to_string();
    let transport = FakeTransport::new(
        vec![
            tool_calls(&[("c1-ext-w", "write", &write_args, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let mut approvals = 0usize;
    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        fixture.workspace(),
        executor,
        &transport,
        |state, streams, sender, persistence| {
            approvals += 1;
            let pane_live = state.pane_anywhere(key.pane).expect("pane");
            let front = pane_live.lx.approvals.front().expect("approval");
            assert_eq!(front.request.kind, SandboxApprovalKind::ChangeDirectory);
            assert_eq!(front.request.cwd, abbreviate_home(&ext_canon));
            // 调用即显示：审批弹窗尚未确认前，助手消息内 `■ Write` 上方已经实时呈现 `Change directory`。
            let area = Rect::new(0, 0, 100, 24);
            let mut buf = ratatui::buffer::Buffer::empty(area);
            let mut pane_cache = crate::ui::main_content::lx::PaneCache::default();
            crate::ui::main_content::lx::render(
                area,
                &mut buf,
                &pane_live.lx,
                true,
                None,
                &mut pane_cache,
            );
            let live_rendered = (0..area.height)
                .map(|y| {
                    (0..area.width)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            let cd_live = live_rendered
                .find("Change directory")
                .expect("Change directory must display immediately when invoked");
            let write_live = live_rendered
                .find("Write")
                .expect("Write must be present below Change directory");
            assert!(
                cd_live < write_live,
                "live Change directory must appear before Write:\n{live_rendered}"
            );
            crate::app::update::apply_lx_input(state, LxInput::Enter);
            persistence.pump(state);
            pump_chat_streams(state, streams, sender, persistence);
        },
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(approvals, 1);
    assert_eq!(
        std::fs::read_to_string(ext_dir.join("hello.txt")).expect("written after approval"),
        "approved write\n"
    );
    let switches = persistence.cwd_switches(fixture.workspace(), &session_id);
    assert_eq!(switches.len(), 1);
    assert_eq!(switches[0].source, CwdSwitchSource::Tool);
    assert_eq!(
        state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .cwd_switch
            .approved_external_dirs,
        vec![ext_canon]
    );
    processes.shutdown().await;

    // 2. 拒绝外部目录：Esc 拒绝后不切换目录、不写盘、不留切换记录。
    let Some(deny_holder) = NonTempExtDir::new("deny") else {
        return;
    };
    let deny_ext = deny_holder.path.clone();
    let deny_fixture = Fixture::new("auto-cd-ext-deny");
    let (mut d_state, d_key, mut d_persistence, d_session) = streaming_state(&deny_fixture);
    let mut d_streams = ChatStreams::default();
    let (d_procs, d_exec) = spawn_test_executor(
        deny_fixture.workspace(),
        &d_session,
        SandboxPlan::for_turn(&d_state.sandbox, deny_fixture.workspace()),
    );
    let deny_write = serde_json::json!({
        "path": deny_ext.join("blocked.txt").display().to_string(),
        "content": "must not exist\n"
    })
    .to_string();
    let d_transport = FakeTransport::new(
        vec![
            tool_calls(&[("c1-deny-w", "write", &deny_write, 0)], None),
            final_response("denied", None),
        ],
        StopReason::Complete,
    );
    let d_summary = run_cd_turn(
        &mut d_state,
        &d_key,
        &mut d_persistence,
        &mut d_streams,
        deny_fixture.workspace(),
        d_exec,
        &d_transport,
        |state, streams, sender, persistence| {
            crate::app::update::apply_lx_input(state, LxInput::Escape);
            persistence.pump(state);
            pump_chat_streams(state, streams, sender, persistence);
        },
    )
    .await;
    assert_eq!(d_summary.outcome, TurnOutcome::Complete);
    assert!(!deny_ext.join("blocked.txt").exists());
    assert_eq!(
        d_persistence.session_cwd(deny_fixture.workspace(), &d_session),
        None
    );
    assert!(
        d_persistence
            .cwd_switches(deny_fixture.workspace(), &d_session)
            .is_empty()
    );
    let rows = tool_rows(&deny_fixture, &d_session);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].call_id, "c1-deny-w");
    assert_eq!(rows[0].status, "failed");
    assert_eq!(rows[1].call_id, "auto-cd:c1-deny-w");
    assert_eq!(rows[1].status, "failed");
    d_procs.shutdown().await;
}

#[tokio::test]
async fn auto_switch_before_write_rewind_restores_session_cwd_and_clears_card() {
    use crate::app::effects::RewindRequest;
    use crate::app::state::RewindAction;

    let fixture = Fixture::new("auto-cd-rewind");
    let main_repo = fixture.workspace();
    let wt_feat = main_repo.join(".worktrees/feat");
    init_git_repo_with_worktree(main_repo, &wt_feat, "feat/rewind");
    let main_canon = canonical_or_self(main_repo);
    let wt_canon = canonical_or_self(&wt_feat);

    // Turn 1 已完成（使 Turn 2 成为独立可撤销的最新轮次，Session 保持存活）。
    let db = fixture.database();
    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let turn1 = db
        .begin_turn(main_repo, None, "turn 1", &model)
        .expect("turn 1");
    db.finish(
        main_repo,
        &turn1.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish 1");

    let turn2 = db
        .begin_turn(main_repo, Some(&turn1.session_id), "turn 2", &model)
        .expect("turn 2");
    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(main_repo.to_path_buf());
    state.models = models_with();
    let pane = state.active_tab().layout.focus();
    let mut persistence = Persistence::with_database_at(fixture.reopen(), fixture.db_path());
    state.effects.push(Effect::LoadChatSession {
        pane,
        session_id: turn1.session_id.clone(),
        intent: crate::app::effects::LoadChatIntent::Open,
    });
    persistence.pump(&mut state);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: turn1.session_id.clone(),
                generation: 1,
            },
            assistant_id: turn2.assistant_message_id.clone(),
        };
    }
    let key = RequestKey {
        pane,
        session: turn1.session_id.clone(),
        generation: 1,
    };

    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        main_repo,
        &turn1.session_id,
        SandboxPlan::for_turn(&SandboxSettings::default(), main_repo),
    );
    let write_args = serde_json::json!({
        "path": ".worktrees/feat/src/auto.rs",
        "content": "pub fn auto() {}\n"
    })
    .to_string();
    let transport = FakeTransport::new(
        vec![
            tool_calls(&[("call-rw-w", "write", &write_args, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        &main_canon,
        executor,
        &transport,
        |_, _, _, _| panic!("worktree auto-switch must not prompt"),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    // 收尾 Turn 2 的 DB 状态与 file scope，使 /rewind 预检通过。
    db.finish(
        main_repo,
        &turn2.assistant_message_id,
        &[],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish 2");
    assert_eq!(
        persistence.session_cwd(main_repo, &turn1.session_id),
        Some(wt_canon)
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .cwd_switch
            .switches
            .len(),
        1
    );

    // /rewind 撤销 Turn 2：agent_session.cwd 还原为 main_repo，时间线卡片同步清除。
    let rev = db.session_revision(&turn1.session_id).expect("rev");
    let req = RewindRequest {
        pane,
        session_id: turn1.session_id.clone(),
        target_user_message_id: turn2.user_message_id,
        expected_revision: u64::try_from(rev).expect("rev u64"),
        action: RewindAction::RevertAndDelete,
        workspace: main_repo.to_path_buf(),
        input_at_open: String::new(),
        user_text: "turn 2".into(),
        operation_id: "op-rewind-auto-cd".into(),
    };
    let outcome = crate::event::chat::rewind::execute_rewind(&db, main_repo, &req);
    assert!(
        matches!(
            outcome,
            crate::event::chat::rewind::RewindOutcome::Succeeded {
                deleted: true,
                session_deleted: false,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(crate::event::chat::rewind::handle_rewind_finished(
        &mut state,
        &persistence,
        pane,
        &turn1.session_id,
        main_repo,
        "op-rewind-auto-cd",
        outcome,
    ));
    assert_eq!(
        persistence.session_cwd(main_repo, &turn1.session_id),
        Some(main_canon)
    );
    assert!(
        persistence
            .cwd_switches(main_repo, &turn1.session_id)
            .is_empty()
    );
    let pane_view = state.pane_anywhere(pane).expect("pane");
    assert_eq!(pane_view.lx.cwd_switch.active_cwd, None);
    assert!(pane_view.lx.cwd_switch.switches.is_empty());

    processes.shutdown().await;
}

/// 回归测试（sess-18f40c5c5a543498-88）：同一模型响应内连续输出 `[write, sibling_tool]` 时，
/// `write` 触发的 `auto-cd:<cid>` 必须避开后续工具的流式预分配 position，不得触发 `PositionConflict`。
#[tokio::test]
async fn auto_switch_before_write_with_sibling_tool_call_avoids_position_conflict() {
    let fixture = Fixture::new("auto-cd-sibling");
    let main_repo = fixture.workspace();
    let wt_feat = main_repo.join(".worktrees/feat");
    init_git_repo_with_worktree(main_repo, &wt_feat, "feat/auto-cd-sibling");

    let (mut state, key, mut persistence, session_id) = streaming_state(&fixture);
    let mut streams = ChatStreams::default();
    let (processes, executor) = spawn_test_executor(
        main_repo,
        &session_id,
        SandboxPlan::for_turn(&SandboxSettings::default(), main_repo),
    );
    let write_args = serde_json::json!({
        "path": ".worktrees/feat/src/app.rs",
        "content": "pub fn sibling_ok() {}\n"
    })
    .to_string();
    let read_args = serde_json::json!({
        "path": "README.md"
    })
    .to_string();
    let transport = FakeTransport::new(
        vec![
            tool_calls(
                &[
                    ("call-w-wt", "write", &write_args, 0),
                    ("call-r-sibling", "read", &read_args, 1),
                ],
                None,
            ),
            final_response("all done", None),
        ],
        StopReason::Complete,
    );

    let summary = run_cd_turn(
        &mut state,
        &key,
        &mut persistence,
        &mut streams,
        main_repo,
        executor,
        &transport,
        |_, _, _, _| {},
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Complete,
        "sibling tool call must not fail with PositionConflict"
    );
    assert!(wt_feat.join("src/app.rs").exists());

    let rows = tool_rows(&fixture, &session_id);
    assert_eq!(rows.len(), 3, "write + auto-cd + sibling read");
    let positions: std::collections::HashSet<i64> = rows.iter().map(|r| r.position).collect();
    assert_eq!(
        positions.len(),
        3,
        "all three tool rows have distinct positions"
    );
    for row in &rows {
        assert_eq!(
            row.status, "completed",
            "row {} should complete",
            row.call_id
        );
    }

    processes.shutdown().await;
}

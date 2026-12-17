//! Prompt 标题 300ms 防抖同步、即时刷新、跨 worktree 共享同步与生命周期清理测试。

use super::super::*;
use super::binding::{
    agent_title, bind_pane, bound_override, seed_bound_live_editor, seed_saved_page_content, snap,
    test_title_models,
};
use crate::app::actions::EditorCommand;
use crate::app::effects::Effect;
use crate::app::prompt::{PromptItem, PromptPage};
use crate::app::state::{Workspace, WorkspaceGit, WorkspaceHistoryEntry};

#[test]
fn live_edit_debounces_300ms_and_syncs_without_touching_osc_or_effects() {
    let (mut state, pane, prompt) = seed_bound_live_editor(
        "&&& plan\n{title: Alpha}\nbody\n&&& plan --end",
        Some("Claude OSC"),
    );
    let t0 = Instant::now();
    // 把光标放到 `{title: Alpha}` 的 `Alpha` 末尾。
    let pos = state.prompt.text().find("Alpha").unwrap() + "Alpha".len();
    state.prompt.set_cursor_offset_for_test(pos);
    crate::app::update::apply_editor(&mut state, EditorCommand::InsertChar('2'));
    let pending = state
        .agent_title_sync
        .expect("live edit must schedule debounce");
    assert_eq!(pending.workspace, 0);
    assert_eq!(pending.prompt, prompt);
    assert_eq!(
        crate::app::update::next_deadline(&state),
        Some(pending.due_at)
    );

    // 光标移动不得新设或重置已到期的防抖。
    let saved_due = pending.due_at;
    crate::app::update::apply_editor(&mut state, EditorCommand::Left);
    assert_eq!(state.agent_title_sync.map(|p| p.due_at), Some(saved_due));

    // 使用确定性基准时刻验证 299ms 前不触发、300ms 到期触发。
    schedule_agent_title_sync(&mut state, t0);
    assert_eq!(
        crate::app::update::next_deadline(&state),
        Some(t0 + AGENT_TITLE_SYNC_DELAY)
    );
    assert!(!crate::app::update::tick(
        &mut state,
        t0 + Duration::from_millis(299)
    ));
    assert_eq!(agent_title(&state, pane, AgentKind::Claude), Some("Alpha"));
    assert!(!state.workspaces[0].layout_dirty);

    state.effects.clear();
    assert!(crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(state.agent_title_sync, None);
    let p = state.pane_anywhere(pane).unwrap();
    assert_eq!(p.agent_display_title(AgentKind::Claude), Some("Alpha2"));
    assert_eq!(
        p.agent.as_ref().and_then(|s| s.title.as_deref()),
        Some("Claude OSC"),
        "不得修改 OSC 快照"
    );
    assert!(state.workspaces[0].layout_dirty);
    assert!(state.effects.is_empty(), "标题同步不得产生 Effect");
}

#[test]
fn continuous_typing_resets_300ms_trailing_edge_deadline() {
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: V1}\n&&& plan --end", None);
    let t0 = Instant::now();
    state
        .prompt
        .set_text("&&& plan\n{title: V2}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, t0);

    // 200ms 时继续输入，尾沿重新顺延 300ms 到 t0 + 500ms。
    state
        .prompt
        .set_text("&&& plan\n{title: V3}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, t0 + Duration::from_millis(200));
    assert_eq!(
        crate::app::update::next_deadline(&state),
        Some(t0 + Duration::from_millis(500))
    );

    assert!(!crate::app::update::tick(
        &mut state,
        t0 + Duration::from_millis(300)
    ));
    assert_eq!(agent_title(&state, pane, AgentKind::Claude), Some("V1"));
    assert!(!crate::app::update::tick(
        &mut state,
        t0 + Duration::from_millis(499)
    ));
    assert!(crate::app::update::tick(
        &mut state,
        t0 + Duration::from_millis(500)
    ));
    assert_eq!(agent_title(&state, pane, AgentKind::Claude), Some("V3"));
}

#[test]
fn clearing_title_falls_back_through_command_page_name_and_page_n() {
    let (mut state, pane, prompt) = seed_bound_live_editor(
        "&&& deploy_plan\n{title: Old Title}\nstep\n&&& deploy_plan --end",
        None,
    );
    let t0 = Instant::now();

    // 1. 清空 {title:} -> 回退模板命令名 `deploy_plan`。
    state
        .prompt
        .set_text("&&& deploy_plan\n{title: }\nstep\n&&& deploy_plan --end");
    schedule_agent_title_sync(&mut state, t0);
    assert!(crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("deploy_plan")
    );

    // 2. 移除模板块 -> 回退页名 `Custom Page`。
    state.prompt.set_text("plain text body");
    schedule_agent_title_sync(&mut state, t0);
    assert!(crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("Custom Page")
    );

    // 3. 页名为空且无模板块 -> 回退 `Page N`（第 2 页为 `Page 2`）。
    let page2 = PromptPage::saved_at(10, "   ", "plain body", 101);
    let page1 = PromptPage::saved_at(9, "First", "first", 100);
    let item = PromptItem {
        id: 7,
        folder_id: None,
        name: "Prompt".to_string(),
        active_page: PromptPageId::Saved(10),
        pages: vec![page1, page2],
    };
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(Vec::new(), vec![item]);
    state.prompt.set_text("plain body");
    state.workspaces[0].tabs[0]
        .pane_mut(pane)
        .unwrap()
        .set_agent_title_override(
            AgentKind::Claude,
            Some(bound_override("Old", prompt.item_id, 10)),
        );
    schedule_agent_title_sync(&mut state, t0);
    assert!(crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(agent_title(&state, pane, AgentKind::Claude), Some("Page 2"));
}

#[test]
fn body_only_edit_does_not_mark_layout_dirty_or_redraw_on_tick() {
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: Stable}\nbody\n&&& plan --end", None);
    let t0 = Instant::now();
    state
        .prompt
        .set_text("&&& plan\n{title: Stable}\nbody edited\n&&& plan --end");
    schedule_agent_title_sync(&mut state, t0);
    state.workspaces[0].layout_dirty = false;
    state.effects.clear();

    assert!(!crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(state.agent_title_sync, None);
    assert!(!state.workspaces[0].layout_dirty);
    assert!(state.effects.is_empty());
    assert_eq!(agent_title(&state, pane, AgentKind::Claude), Some("Stable"));
}

#[test]
fn page_switch_manual_save_and_commit_flush_title_before_300ms() {
    // 1. 切页前立即 flush 并清除防抖。
    let mut state = AppState::demo();
    let p1 = PromptPage::saved_at(9, "P1", "&&& plan\n{title: Before}\n&&& plan --end", 100);
    let p2 = PromptPage::saved_at(10, "P2", "second page", 101);
    let item = PromptItem {
        id: 7,
        folder_id: None,
        name: "Prompt".to_string(),
        active_page: p1.id,
        pages: vec![p1, p2],
    };
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(Vec::new(), vec![item]);
    let pane = state.workspaces[0].tabs[0].layout.focus();
    bind_pane(&mut state, 0, 0, pane, AgentKind::Claude, "Before", 7, 9);
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 7));
    state
        .prompt
        .set_text("&&& plan\n{title: FlushedOnSwitch}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, Instant::now());
    assert!(state.agent_title_sync.is_some());

    assert!(crate::app::update::select_prompt_page(
        &mut state,
        PromptPageId::Saved(10)
    ));
    assert_eq!(state.agent_title_sync, None);
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("FlushedOnSwitch")
    );

    // 2. 手动保存（Ctrl+S / 工具栏圆点）在 300ms 前立即 flush。
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: Initial}\n&&& plan --end", None);
    let pos = state.prompt.text().find("Initial").unwrap();
    state.prompt.set_cursor_offset_for_test(pos);
    crate::app::update::apply_editor(&mut state, EditorCommand::InsertText("New".into()));
    assert!(state.agent_title_sync.is_some());
    crate::app::update::save_prompt_now(&mut state);
    assert_eq!(state.agent_title_sync, None);
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("NewInitial")
    );

    // 3. 即使 `page.content == content && !pending` 命中早退路径，commit_editing_prompt 仍必须 flush。
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: AlreadyInPage}\n&&& plan --end", None);
    state.workspaces[0].tabs[0]
        .pane_mut(pane)
        .unwrap()
        .set_agent_title_override(AgentKind::Claude, Some(bound_override("StaleAgent", 7, 9)));
    schedule_agent_title_sync(&mut state, Instant::now());
    crate::app::update::commit_editing_prompt(&mut state);
    assert_eq!(state.agent_title_sync, None);
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("AlreadyInPage")
    );
}

#[test]
fn cut_and_undo_redo_schedule_300ms_title_sync() {
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: CutMe}\nbody\n&&& plan --end", None);
    state.prompt.resize(80, 10);
    let (start, end) = state
        .prompt
        .cell_range_for_byte_span(
            state.prompt.text().find("CutMe").unwrap(),
            state.prompt.text().find("CutMe").unwrap() + "CutMe".len(),
        )
        .unwrap();
    state.selection = Some(crate::app::selection::Selection::programmatic_range(
        state.prompt.id(),
        start,
        end,
    ));
    let cut = crate::app::update::cut_prompt_selection(&mut state).expect("cut text");
    assert_eq!(cut, "CutMe");
    assert!(!state.prompt.text().contains("CutMe"));
    let due = state
        .agent_title_sync
        .expect("cut must schedule sync")
        .due_at;
    assert!(crate::app::update::tick(&mut state, due));
    assert_eq!(agent_title(&state, pane, AgentKind::Claude), Some("plan"));

    // 工具栏撤销还原 `{title: CutMe}` 后再次调度并同步。
    assert!(crate::app::update::undo_prompt_editor(&mut state));
    let due = state
        .agent_title_sync
        .expect("undo must schedule sync")
        .due_at;
    assert!(crate::app::update::tick(&mut state, due));
    assert_eq!(agent_title(&state, pane, AgentKind::Claude), Some("CutMe"));
}

#[test]
fn ai_title_completion_on_displayed_and_background_page_syncs_immediately() {
    // 1. 前台显示页完成 `/title`。
    let (mut state, pane, _) = seed_bound_live_editor(
        &format!(
            "&&& plan\n{{title: {}}}\nbody\n&&& plan --end",
            crate::ui::text::PROMPT_TITLE_GENERATING
        ),
        None,
    );
    schedule_agent_title_sync(&mut state, Instant::now());
    assert!(crate::app::update::on_prompt_block_title_generated(
        &mut state,
        0,
        0,
        PromptEditing::Item(7),
        PromptPageId::Saved(9),
        0,
        Some("BeforeGen"),
        Some("AI Display Title"),
    ));
    assert_eq!(state.agent_title_sync, None);
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("AI Display Title")
    );

    // 2. 后台停泊页（切到其他工作区后）完成 `/title` 立即同步到工作区 0 的 Agent。
    let (mut state, pane, _) = seed_bound_live_editor(
        &format!(
            "&&& plan\n{{title: {}}}\nbody\n&&& plan --end",
            crate::ui::text::PROMPT_TITLE_GENERATING
        ),
        None,
    );
    crate::app::update::create_workspace(&mut state);
    assert_eq!(state.active_workspace, 1);
    state.workspaces[0].layout_dirty = false;

    assert!(crate::app::update::on_prompt_block_title_generated(
        &mut state,
        0,
        0,
        PromptEditing::Item(7),
        PromptPageId::Saved(9),
        0,
        Some("Old"),
        Some("AI Background Title"),
    ));
    assert!(state.workspaces[0].layout_dirty);
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("AI Background Title")
    );

    // 3. `/title` 生成失败回滚时，同样立即恢复为原标题。
    state.workspaces[0].workspaces_test_set_generating_back();
    assert!(crate::app::update::on_prompt_block_title_generated(
        &mut state,
        0,
        0,
        PromptEditing::Item(7),
        PromptPageId::Saved(9),
        0,
        Some("Restored Title"),
        None,
    ));
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("Restored Title")
    );
}

trait WorkspaceTestExt {
    fn workspaces_test_set_generating_back(&mut self);
}

impl WorkspaceTestExt for Workspace {
    fn workspaces_test_set_generating_back(&mut self) {
        if let Some(page) = self
            .prompt_panel
            .tree
            .item_mut(7)
            .and_then(|item| item.page_mut(PromptPageId::Saved(9)))
        {
            page.content = format!(
                "&&& plan\n{{title: {}}}\nbody\n&&& plan --end",
                crate::ui::text::PROMPT_TITLE_GENERATING
            );
        }
    }
}

#[test]
fn apply_prompt_tree_syncs_all_bound_agent_titles_in_workspace() {
    let mut state = AppState::demo();
    let pane_a = state.workspaces[0].tabs[0].layout.focus();
    let pane_b = crate::app::update::create_agent_tab(&mut state, 0, "codex").expect("pane_b");
    bind_pane(&mut state, 0, 0, pane_a, AgentKind::Claude, "Old A", 7, 9);
    {
        let p = state.workspaces[0].tabs[1].pane_mut(pane_b).unwrap();
        p.agent = Some(snap(AgentKind::Codex));
        p.set_agent_title_override(
            AgentKind::Codex,
            Some(AgentTitleOverride::custom("Custom B")),
        );
    }
    state.workspaces[0].layout_dirty = false;

    let key = state.workspaces[0]
        .repo_key()
        .expect("repo key")
        .to_path_buf();
    let prompts = vec![crate::db::PromptRecord {
        id: 7,
        folder_id: None,
        name: "Prompt".into(),
        content: "&&& plan\n{title: Reloaded Title}\n&&& plan --end".into(),
        active_page_id: Some(9),
        pages: vec![crate::db::PromptPageRecord {
            id: 9,
            position: 0,
            name: "Page 1".into(),
            content: "&&& plan\n{title: Reloaded Title}\n&&& plan --end".into(),
            updated_at: 200,
            todo_binding: None,
        }],
    }];
    assert!(crate::app::update::apply_prompt_tree(
        &mut state,
        0,
        &key,
        Vec::new(),
        prompts
    ));
    assert!(state.workspaces[0].layout_dirty);
    assert_eq!(
        agent_title(&state, pane_a, AgentKind::Claude),
        Some("Reloaded Title")
    );
    assert_eq!(
        agent_title(&state, pane_b, AgentKind::Codex),
        Some("Custom B")
    );
}

#[test]
fn paste_proposal_suppresses_scheduling_and_firing_until_resolved() {
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: Alpha}\n&&& plan --end", None);
    let t0 = Instant::now();

    // 1. 路径粘贴提案期间不得调度也不得触发旧定时器，且 next_deadline 不返回过期时间避免忙转。
    state
        .prompt
        .set_text("&&& plan\n{title: PendingEdit}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, t0);
    let anchor = crate::app::prompt::PasteAnchor::at_cursor(state.prompt.cursor());
    let req = state.prompt.begin_paste_read(anchor);
    let cand = crate::app::prompt::PasteCandidate::external(
        std::path::PathBuf::from("/tmp/example.txt"),
        crate::app::prompt::PasteCandidateKind::File,
    );
    assert!(state.prompt.paste_stage(req, vec![cand]));
    assert!(state.prompt.paste_proposal_open());
    assert!(crate::app::update::next_deadline(&state).is_none());
    assert!(!crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(agent_title(&state, pane, AgentKind::Claude), Some("Alpha"));

    // 确认路径粘贴后恢复调度。
    crate::app::update::select_paste(&mut state, 1);
    assert!(!state.prompt.paste_proposal_open());
    let due = state
        .agent_title_sync
        .expect("paste confirm schedules sync")
        .due_at;
    assert!(crate::app::update::tick(&mut state, due));
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("PendingEdit")
    );

    // 2. 长文本粘贴提案打开期间不调度占位；点击确认原文后调度并更新标题。
    state.prompt.set_text("");
    state.prompt.mark_saved();
    state.agent_title_sync = None;
    let anchor = crate::app::prompt::PasteAnchor::at_cursor(0);
    assert!(state.prompt.begin_text_paste(
        "&&& plan\n{title: PastedTitle}\nline 2\n&&& plan --end".into(),
        "&&& plan\n{title: PastedTitle}\nline 2\n&&& plan --end".into(),
        anchor,
    ));
    schedule_agent_title_sync(&mut state, t0);
    assert_eq!(state.agent_title_sync, None);
    assert!(crate::app::update::next_deadline(&state).is_none());

    let raw_idx = state
        .prompt
        .text_paste_panel()
        .unwrap()
        .actions
        .iter()
        .position(|a| *a == crate::app::paste::TextPasteAction::Raw)
        .unwrap();
    crate::app::update::select_paste(&mut state, raw_idx);
    let due = state
        .agent_title_sync
        .expect("confirming text paste must schedule sync")
        .due_at;
    assert!(crate::app::update::tick(&mut state, due));
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("PastedTitle")
    );
}

#[test]
fn unbinding_or_removing_agent_title_clears_pending_sync() {
    let (mut state, pane, prompt) =
        seed_bound_live_editor("&&& plan\n{title: Alpha}\n&&& plan --end", None);
    let t0 = Instant::now();
    state
        .prompt
        .set_text("&&& plan\n{title: Beta}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, t0);
    assert!(state.agent_title_sync.is_some());

    assert!(unbind_agent_for_prompt(
        &mut state,
        0,
        PromptEditing::Item(prompt.item_id),
        prompt.page_id
    ));
    assert_eq!(state.agent_title_sync, None);
    assert!(crate::app::update::next_deadline(&state).is_none());

    // 重新绑定并调度后，通过 remove_agent_title 同样清除挂起定时器。
    state.workspaces[0].tabs[0]
        .pane_mut(pane)
        .unwrap()
        .set_agent_title_override(AgentKind::Claude, Some(bound_override("Alpha", 7, 9)));
    schedule_agent_title_sync(&mut state, t0);
    assert!(state.agent_title_sync.is_some());
    remove_agent_title(&mut state, 0, 0, pane, AgentKind::Claude);
    assert_eq!(state.agent_title_sync, None);
}

#[test]
fn workspace_close_and_reorder_keep_pending_agent_title_sync_index_valid() {
    let (mut state, pane, prompt) =
        seed_bound_live_editor("&&& plan\n{title: Alpha}\n&&& plan --end", None);
    state
        .workspaces
        .push(Workspace::single_terminal("ws-1".into(), None));
    state.active_workspace = 1;
    state.prompt_pinned = Some(0);
    let t0 = Instant::now();
    state
        .prompt
        .set_text("&&& plan\n{title: MovedTitle}\n&&& plan --end");
    state.agent_title_sync = Some(AgentTitleSyncPending {
        workspace: 0,
        prompt,
        due_at: t0 + AGENT_TITLE_SYNC_DELAY,
    });
    // 重排工作区顺序 0 <-> 1：挂起同步的 workspace 下标随工作区迁移。
    state.workspace_drag = Some(0);
    assert!(crate::app::update::drag_workspace_to(&mut state, 1));
    crate::app::update::end_workspace_drag(&mut state);
    assert_eq!(state.agent_title_sync.map(|p| p.workspace), Some(1));
    assert_eq!(state.prompt_pinned, Some(1));

    // 关闭无关工作区 0（剩余原工作区前移回 0）：挂起同步下移到 0，到期正常刷新。
    crate::app::update::close_workspace(&mut state, 0);
    assert_eq!(state.agent_title_sync.map(|p| p.workspace), Some(0));
    assert!(crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("MovedTitle")
    );
}

#[test]
fn close_workspace_within_debounce_persists_new_agent_title_in_layout_snapshot() {
    let (mut state, _, _) =
        seed_bound_live_editor("&&& plan\n{title: OldTitle}\nbody\n&&& plan --end", None);
    let ws0_path = std::path::PathBuf::from("/repo/p21-ws0");
    state.workspaces[0].cwd = Some(ws0_path.clone());
    state
        .workspaces
        .push(Workspace::single_terminal("ws-1".into(), None));

    let pos = state.prompt.text().find("OldTitle").unwrap() + "OldTitle".len();
    state.prompt.set_cursor_offset_for_test(pos);
    crate::app::update::apply_editor(&mut state, EditorCommand::InsertText("_V2".into()));
    assert!(state.agent_title_sync.is_some());
    state.effects.clear();

    crate::app::update::close_workspace(&mut state, 0);
    assert_eq!(state.agent_title_sync, None);

    let snapshot = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::SaveWorkspaceLayoutSnapshot { path, layout } if *path == ws0_path => {
                Some(layout)
            }
            _ => None,
        })
        .expect("close_workspace must emit SaveWorkspaceLayoutSnapshot");
    assert_eq!(snapshot.agents.len(), 1);
    assert_eq!(snapshot.agents[0].title.as_deref(), Some("OldTitle_V2"));
}

#[test]
fn peer_repo_workspace_edit_syncs_bound_agent_at_300ms_and_on_commit_and_isolates_none_cwd() {
    let content = "&&& plan\n{title: Alpha}\nbody\n&&& plan --end";
    let (mut state, pane, prompt) = seed_bound_live_editor(content, None);
    let repo = std::path::PathBuf::from("/repo-p22");
    let wt = std::path::PathBuf::from("/repo-p22/.worktrees/wt1");
    let make_git = |checkout: std::path::PathBuf, linked: bool, branch: &str| WorkspaceGit {
        repo_root: repo.clone(),
        checkout_path: checkout,
        is_linked: linked,
        branch: Some(branch.into()),
        main_branch: Some("main".into()),
    };
    state.workspaces[0].cwd = Some(repo.clone());
    state.workspaces[0].git = Some(make_git(repo.clone(), false, "main"));

    let mut peer = Workspace::single_terminal("wt1".into(), Some(wt.clone()));
    peer.git = Some(make_git(wt, true, "feat"));
    seed_saved_page_content(&mut peer.prompt_panel, 7, 9, "Custom Page", content);
    state.workspaces.push(peer);

    // `cwd == None` 的工作区必须与其它工作区完全隔离。
    let isolated = Workspace::single_terminal("iso".into(), None);
    let iso_pane = isolated.tabs[0].layout.focus();
    state.workspaces.push(isolated);
    bind_pane(
        &mut state,
        2,
        0,
        iso_pane,
        AgentKind::Codex,
        "Isolated",
        7,
        9,
    );

    crate::app::update::switch_workspace(&mut state, 1);
    assert!(crate::app::update::edit_prompt_item(&mut state, 1, 7));
    for ws in &mut state.workspaces {
        ws.layout_dirty = false;
    }

    let pos = state.prompt.text().find("Alpha").unwrap() + "Alpha".len();
    state.prompt.set_cursor_offset_for_test(pos);
    crate::app::update::apply_editor(&mut state, EditorCommand::InsertText("Peer".into()));
    let pending = state.agent_title_sync.expect("peer edit schedules sync");
    assert_eq!(pending.workspace, 1);
    assert!(crate::app::update::tick(&mut state, pending.due_at));
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("AlphaPeer")
    );
    assert!(state.workspaces[0].layout_dirty);
    assert!(!state.workspaces[1].layout_dirty);
    assert_eq!(
        agent_title(&state, iso_pane, AgentKind::Codex),
        Some("Isolated")
    );
    assert!(!state.workspaces[2].layout_dirty);

    // 提交缓冲同样即时同步到同仓库主工作区，且隔离 `cwd == None` 工作区。
    let pos = state.prompt.text().find("AlphaPeer").unwrap() + "AlphaPeer".len();
    state.prompt.set_cursor_offset_for_test(pos);
    crate::app::update::apply_editor(&mut state, EditorCommand::InsertChar('2'));
    assert!(state.agent_title_sync.is_some());
    crate::app::update::commit_prompt_buffer(&mut state, 1);
    assert_eq!(state.agent_title_sync, None);
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("AlphaPeer2")
    );
    assert_eq!(
        agent_title(&state, iso_pane, AgentKind::Codex),
        Some("Isolated")
    );

    let mut isolated_peer = Workspace::single_terminal("iso2".into(), None);
    seed_saved_page_content(
        &mut isolated_peer.prompt_panel,
        7,
        9,
        "Iso",
        "&&& plan\n{title: Leak}\n&&& plan --end",
    );
    state.workspaces.push(isolated_peer);
    assert!(!sync_agent_title_for_prompt(&mut state, 3, prompt, None));
    assert_eq!(
        agent_title(&state, iso_pane, AgentKind::Codex),
        Some("Isolated")
    );
}

#[test]
fn pending_slash_title_placeholder_does_not_overwrite_agent_until_generated() {
    let (mut state, pane, prompt) = seed_bound_live_editor(
        "&&& plan\n{title: Alpha}\n- Description: Build feature\n\n&&& plan --end",
        None,
    );
    state.models = test_title_models();
    let line_pos = state.prompt.text().find("\n\n&&&").unwrap() + 1;
    state.prompt.set_cursor_offset_for_test(line_pos);
    for ch in "/title".chars() {
        crate::app::update::apply_editor(&mut state, EditorCommand::InsertChar(ch));
    }
    crate::app::update::apply_editor(&mut state, EditorCommand::Newline);
    assert!(
        state
            .prompt
            .text()
            .contains(crate::ui::text::PROMPT_TITLE_GENERATING)
    );
    assert_eq!(state.pending_prompt_titles.len(), 1);
    let due = state.agent_title_sync.expect("scheduled").due_at;
    state.workspaces[0].layout_dirty = false;

    // 300ms 到期也不能用占位符 `Generating title...` 覆盖 Agent 标题或标脏布局。
    assert!(!crate::app::update::tick(&mut state, due));
    assert_eq!(agent_title(&state, pane, AgentKind::Claude), Some("Alpha"));
    assert!(!state.workspaces[0].layout_dirty);

    let request_id = state.prompt_title_request_counter;
    assert!(crate::app::update::on_prompt_block_title_generated(
        &mut state,
        request_id,
        0,
        PromptEditing::Item(prompt.item_id),
        prompt.page_id,
        0,
        Some("Alpha"),
        Some("Smart AI Title"),
    ));
    assert!(state.pending_prompt_titles.is_empty());
    assert_eq!(
        agent_title(&state, pane, AgentKind::Claude),
        Some("Smart AI Title")
    );
    assert!(state.workspaces[0].layout_dirty);
}

#[test]
fn canceling_path_paste_panel_with_esc_does_not_schedule_or_extend_agent_title_sync() {
    let (mut state, _, _) =
        seed_bound_live_editor("&&& plan\n{title: Alpha}\nbody\n&&& plan --end", None);
    let stage = |state: &mut AppState| {
        let body_pos = state.prompt.text().find("body").unwrap();
        state.prompt.set_cursor_offset_for_test(body_pos);
        let req = state
            .prompt
            .begin_paste_read(crate::app::prompt::PasteAnchor::at_cursor(body_pos));
        let cand = crate::app::prompt::PasteCandidate::external(
            std::path::PathBuf::from("/tmp/example.txt"),
            crate::app::prompt::PasteCandidateKind::File,
        );
        assert!(state.prompt.paste_stage(req, vec![cand]));
    };

    stage(&mut state);
    assert!(state.prompt.paste_proposal_open());
    crate::app::update::apply_editor(&mut state, EditorCommand::Escape);
    assert!(!state.prompt.paste_proposal_open());
    assert_eq!(state.agent_title_sync, None);
    assert_eq!(crate::app::update::next_deadline(&state), None);

    // 已有挂起防抖时取消路径粘贴，也不得顺延原到期时刻。
    let pos = state.prompt.text().find("Alpha").unwrap() + "Alpha".len();
    state.prompt.set_cursor_offset_for_test(pos);
    crate::app::update::apply_editor(&mut state, EditorCommand::InsertChar('2'));
    let original_due = state.agent_title_sync.expect("scheduled").due_at;
    stage(&mut state);
    crate::app::update::apply_editor(&mut state, EditorCommand::Escape);
    assert_eq!(state.agent_title_sync.map(|p| p.due_at), Some(original_due));
}

#[test]
fn deleting_bound_page_or_closing_bound_pane_clears_pending_agent_title_sync() {
    // 1. 删除正在等待 300ms 同步的页时清除防抖。
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(std::path::PathBuf::from("/repo-p32"));
    let p1 = PromptPage::saved_at(9, "P1", "&&& plan\n{title: Alpha}\n&&& plan --end", 100);
    let p2 = PromptPage::saved_at(10, "P2", "second", 101);
    let item = PromptItem {
        id: 7,
        folder_id: None,
        name: "Prompt".into(),
        active_page: p1.id,
        pages: vec![p1, p2],
    };
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(Vec::new(), vec![item]);
    let pane = state.workspaces[0].tabs[0].layout.focus();
    bind_pane(&mut state, 0, 0, pane, AgentKind::Claude, "Alpha", 7, 9);
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 7));
    state
        .prompt
        .set_text("&&& plan\n{title: Edited}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, Instant::now());
    assert!(state.agent_title_sync.is_some());
    assert!(crate::app::update::perform_delete_page(
        &mut state,
        0,
        PromptEditing::Item(7),
        PromptPageId::Saved(9),
    ));
    assert_eq!(state.agent_title_sync, None);

    // 2. 关闭绑定窗格时清除防抖。
    let (mut state, pane_a, _) =
        seed_bound_live_editor("&&& plan\n{title: Alpha}\n&&& plan --end", None);
    let _pane_b = state.workspaces[0].tabs[0]
        .split_pane(pane_a, crate::app::state::Direction::Horizontal)
        .expect("split");
    state
        .prompt
        .set_text("&&& plan\n{title: Beta}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, Instant::now());
    crate::app::update::close_pane(&mut state, 0, 0, pane_a);
    assert_eq!(state.agent_title_sync, None);

    // 3. 关闭绑定标签、删除条目、清理最后一个工作区提示词树均清除防抖。
    let (mut state, pane_a, _) =
        seed_bound_live_editor("&&& plan\n{title: Alpha}\n&&& plan --end", None);
    let pane_b = crate::app::update::create_agent_tab(&mut state, 0, "codex").expect("pane_b");
    state.workspaces[0].tabs[0]
        .pane_mut(pane_a)
        .unwrap()
        .set_agent_title_override(AgentKind::Claude, None);
    bind_pane(&mut state, 0, 1, pane_b, AgentKind::Codex, "Alpha", 7, 9);
    state
        .prompt
        .set_text("&&& plan\n{title: TabClosed}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, Instant::now());
    crate::app::update::close_tab(&mut state, 0, 1);
    assert_eq!(state.agent_title_sync, None);

    let (mut state, _, _) =
        seed_bound_live_editor("&&& plan\n{title: Alpha}\n&&& plan --end", None);
    let cwd = std::path::PathBuf::from("/repo-p32-del");
    state.workspaces[0].cwd = Some(cwd.clone());
    state
        .prompt
        .set_text("&&& plan\n{title: Beta}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, Instant::now());
    crate::app::update::delete_prompt_item(&mut state, 0, 7);
    assert_eq!(state.agent_title_sync, None);

    let (mut state, _, _) =
        seed_bound_live_editor("&&& plan\n{title: Alpha}\n&&& plan --end", None);
    state.workspaces[0].cwd = Some(cwd.clone());
    crate::app::update::apply_workspace_history(
        &mut state,
        vec![WorkspaceHistoryEntry {
            name: "ws".into(),
            path: cwd,
            exists: false,
            name_is_manual: true,
            position: 0,
            trusted: true,
            git: None,
            remote_host_id: None,
        }],
    );
    state
        .prompt
        .set_text("&&& plan\n{title: Beta}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, Instant::now());
    assert!(crate::app::update::delete_workspace_history_entry(
        &mut state, 0
    ));
    assert_eq!(state.agent_title_sync, None);
}

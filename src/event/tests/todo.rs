use super::test_support::*;
use super::*;

// ===== 右侧统一容器 tab 事件层 =====

#[test]
fn worktree_candidates_do_not_resurrect_mention_panel_on_todo() {
    // `apply_worktree_entries` 结尾无条件 `mention.refresh`，而 `clear()` 只 bump
    // generation、不清 cache。若 Todo 期间的回调仍被处理，刚收起的提及面板会被
    // 重新置 Some —— 一个看不见、却能吞滚轮的面板。
    use crate::app::markdown::{MentionEntry, WorktreeCandidate};
    use crate::db::Database;
    use crate::db::service::Persistence;
    use crate::event::chat::ChatStreams;
    use std::collections::HashSet;

    fn candidates() -> Vec<WorktreeCandidate> {
        vec![WorktreeCandidate {
            branch: "main".into(),
            path: PathBuf::from("/tmp/lx-tui-wt"),
            is_main: true,
        }]
    }

    let mut state = demo_terminal();
    state.prompt.resize(40, 8);
    update::focus_prompt(&mut state);
    // 制造提及面板：`@` 触发 + 扫描结果入缓存。
    update::apply_editor(
        &mut state,
        crate::app::actions::EditorCommand::InsertChar('@'),
    );
    let (generation, _) = state
        .prompt
        .take_mention_scan_request()
        .expect("scan requested");
    let prompt = state.prompt.id();
    update::apply_mention_entries(
        &mut state,
        prompt,
        generation,
        vec![MentionEntry {
            path: "app.rs".into(),
            is_directory: false,
        }],
    );
    // 回调只在工作区 git 元数据的仓库根匹配时才被处理（`targeted`）：
    // 不造出来，下面的断言就只是"回调被丢弃"，测不到闸门。
    let prompt_workspace = state.prompt_workspace();
    state.workspaces[prompt_workspace].git = Some(crate::app::state::WorkspaceGit {
        repo_root: PathBuf::from("/tmp/lx-tui-wt"),
        checkout_path: PathBuf::from("/tmp/lx-tui-wt"),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    });
    // 先建立 worktree 候选，再补一次扫描缓存（候选取值变化会清 cache）。
    state.prompt.apply_worktree_entries(candidates());
    let (generation, _) = state
        .prompt
        .take_mention_scan_request()
        .expect("scan requested again");
    update::apply_mention_entries(
        &mut state,
        prompt,
        generation,
        vec![MentionEntry {
            path: "app.rs".into(),
            is_directory: false,
        }],
    );
    assert!(state.prompt.mention().is_some(), "前提：提及面板可见");

    assert!(update::select_right_tab(&mut state, RightTab::Todo));
    assert!(state.prompt.mention().is_none(), "切走即收起");

    // 相同候选到达（cache 不失效）——这正是复活的那条路径。
    // 库路径必须**每次唯一**：固定路径会被并发测试与其他 worktree 反复打开，
    // 一旦某个分支把 `SCHEMA_VERSION` 推进到更高值，这个文件就被写成高版本库，
    // 低版本二进制再打开会直接 `UnsupportedSchema`（实测：v15 分支跑过之后，
    // 另一侧再跑这条用例必挂）。用完即删。
    let db_path = std::env::temp_dir().join(format!(
        "lx-tui-wt-gate-{}-{:?}.db",
        std::process::id(),
        std::thread::current().id()
    ));
    let untrusted = Database::open(&db_path).expect("open side db");
    let persistence = Persistence::with_database(untrusted);
    let mut streams = ChatStreams::default();
    let mut inflight = HashSet::new();
    handle_app_event(
        AppEvent::PromptWorktreeListed {
            repo_root: PathBuf::from("/tmp/lx-tui-wt"),
            candidates: candidates(),
            failed: false,
        },
        &mut state,
        &mut HashMap::new(),
        &mut inflight,
        &mut streams,
        &persistence,
    );

    assert!(
        state.prompt.mention().is_none(),
        "Todo 期间到达的 worktree 回调不得复活隐藏的提及面板"
    );
    drop(persistence);
    let _ = std::fs::remove_file(&db_path);
}

#[test]
fn mouse_click_todo_blank_still_focuses_container() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    state.prompt.insert_str("ab\ncd");
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    // 点分割线（既不是按钮也不是行）：容器进入选中态，但不动数据、不穿透。
    let divider = geometry::prompt_divider_rect(geo.view.right_panel).expect("divider visible");
    let cursor = state.prompt.cursor();
    let focused_pane = state.active_tab().layout.focus();
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            divider.x + 1,
            divider.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(!state.prompt_focused(), "Todo 空白处点击不聚焦编辑器");
    assert!(state.todo_focused(), "点容器任意位置即让右侧容器进入选中态");
    assert_eq!(state.prompt.cursor(), cursor, "Todo 空白处点击不动光标");
    assert_eq!(
        state.active_tab().layout.focus(),
        focused_pane,
        "不穿透到窗格、不改焦点"
    );
    assert!(!dirty, "已聚焦时点空白不产生变化");
    assert!(sessions.is_empty(), "点击不写终端");
}

#[test]
fn mouse_click_prompt_toolbar_ignored_on_todo_tab() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    let mode_before: PromptMode = state.prompt_owner().prompt_panel.mode;
    assert_eq!(mode_before, PromptMode::Editor, "前提：当前是编辑视图");
    let mut sessions = HashMap::new();
    let mut dirty = false;

    // 编辑视图 `[≡]` 按钮：Todo 下必须整行吞掉，绝不执行动作。
    let mode = geometry::prompt_toolbar_button_rect(
        geo.view.right_panel,
        geometry::PromptToolbarButton::Mode,
        PromptMode::Editor,
        None,
    )
    .expect("mode button visible");
    assert_eq!(
        geometry::prompt_toolbar_button_at(
            geo.view.right_panel,
            mode.x,
            mode.y,
            PromptMode::Editor,
            None
        ),
        Some(geometry::PromptToolbarButton::Mode),
        "前提：该坐标确实命中工具栏按钮"
    );
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), mode.x, mode.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert_eq!(
        state.prompt_owner().prompt_panel.mode,
        mode_before,
        "Todo 下提示词工具栏按钮不切换视图"
    );
    assert!(state.overlay.is_none(), "Todo 下提示词工具栏按钮不打开浮层");
    // 同一坐标现在属于 Todo 自己的 `[≡]` 按钮（两个面板共用工具栏行），
    // 因此这里**会**触发 Todo 自己的列表管理视图切换，而非 Prompt 动作。
    assert_eq!(
        state.todo.view_mode(),
        crate::app::state::todo::TodoViewMode::ScopeList,
        "点击落到 Todo 的 [≡] 按钮上，切入 ScopeList 视图"
    );
    assert!(dirty, "Todo 按钮命中必须置脏");
}

#[test]
fn mouse_wheel_over_todo_scrolls_list_without_moving_selection() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    let text = geometry::prompt_text_rect(geo.view.right_panel);
    state.prompt.resize(text.width, text.height);
    for _ in 0..=usize::from(text.height) {
        state.prompt.insert_str("line\n");
    }
    crate::app::update::set_prompt_scroll(&mut state, 2);
    assert!(state.prompt.scroll() > 0, "前提：正文可滚动且已有偏移");
    let prompt_scroll = state.prompt.scroll();
    let tree_scroll = state.prompt_owner().prompt_panel.scroll;

    // 塞满超过一屏的 todo，保证视口可以滚动。
    let visible = crate::ui::right_panel::todo::visible_rows(geo.view.right_panel);
    assert!(visible > 0, "前提：列表区可见");
    state.todo.replace(
        (0..visible + 5)
            .map(|index| {
                crate::db::todo::TodoRecord::new(
                    format!("item {index}"),
                    crate::db::todo::TodoStatus::Todo,
                    i64::try_from(index).unwrap_or(i64::MAX),
                )
            })
            .collect(),
    );
    state.todo.set_viewport_rows(visible);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    let selected = state.todo.selected();
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(MouseEventKind::ScrollDown, text.x + 1, text.y + 1),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(state.todo.scroll() > 0, "Todo 下滚轮滚动列表视口");
    assert_eq!(state.todo.selected(), selected, "滚轮不动高亮");
    assert!(dirty, "视口移动必须置脏");
    assert_eq!(
        state.prompt.scroll(),
        prompt_scroll,
        "Todo 下滚轮不动 prompt 正文视口"
    );
    assert_eq!(
        state.prompt_owner().prompt_panel.scroll,
        tree_scroll,
        "Todo 下滚轮不动树视图视口"
    );
}

#[test]
fn mouse_click_todo_row_selects_and_focuses() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    state.todo.replace(
        (0..3)
            .map(|index| {
                crate::db::todo::TodoRecord::new(
                    format!("item {index}"),
                    crate::db::todo::TodoStatus::Todo,
                    index,
                )
            })
            .collect(),
    );
    state
        .todo
        .set_viewport_rows(crate::ui::right_panel::todo::visible_rows(
            geo.view.right_panel,
        ));
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    let list = crate::ui::right_panel::todo::list_rect(geo.view.right_panel);
    let mut sessions = HashMap::new();
    let mut dirty = false;

    // 点第二行。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            list.x + 1,
            list.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert_eq!(state.todo.selected(), Some(1), "点击选中该行");
    assert!(state.todo_focused(), "点击行聚焦 Todo 面板");
    assert!(!state.prompt_focused(), "与 prompt 焦点互斥");
    assert!(dirty, "选中变化置脏");
}

#[test]
fn mouse_click_todo_toolbar_button_runs_action() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    let new = crate::ui::right_panel::todo::button_rect(
        geo.view.right_panel,
        &state,
        crate::app::tooltip::TodoButton::New,
    )
    .expect("[new] visible");
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), new.x, new.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(
        state
            .todo
            .editing()
            .is_some_and(|edit| edit.target.is_none()),
        "[new] 进入新建编辑"
    );
    assert!(state.todo_focused(), "按钮隐式聚焦");
    assert!(dirty, "按钮动作置脏");
}

#[test]
fn mouse_double_click_todo_row_enters_edit() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    state.todo.replace(
        (0..3)
            .map(|index| {
                crate::db::todo::TodoRecord::new(
                    format!("item {index}"),
                    crate::db::todo::TodoStatus::Todo,
                    index,
                )
            })
            .collect(),
    );
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    let list = crate::ui::right_panel::todo::list_rect(geo.view.right_panel);
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // 第一击：选中 + 聚焦，不进编辑。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            list.x + 1,
            list.y + 2,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.todo.selected(), Some(2));
    assert!(!state.todo.is_editing(), "单击不进入编辑");

    // 第二击（仍在判定窗口内）：进入该行的行内编辑，输入框带原文。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            list.x + 1,
            list.y + 2,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let edit = state.todo.editing().expect("双击进入编辑");
    assert_eq!(
        edit.target.as_deref(),
        Some(state.todo.items()[2].id.as_str())
    );
    assert_eq!(edit.input.text(), "item 2", "编辑现场带原文");
    assert!(state.todo_focused());
}

/// 点容器顶边框的 tab 旁空白：同样让右侧容器进入选中态（不应"只有点进输入框"才算）。
#[test]
fn mouse_click_todo_border_blank_focuses_container() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    assert!(state.todo_focused(), "前提：切 tab 后右栏持焦点");
    // 顶边框最右端（tab 之外、折叠按钮之外的空白）。
    let border = crate::ui::right_panel::prompt::geometry::prompt_border_rect(geo.view.right_panel)
        .expect("border visible");
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            border.right() - 3,
            border.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(
        state.todo_focused(),
        "切 tab 后右栏即选中；点边框空白不改焦点"
    );
    assert!(!state.prompt_focused());
    assert!(!dirty, "已聚焦时点边框空白不产生变化");
}

#[test]
fn mouse_click_todo_toolbar_gap_focuses_without_data_change() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    state.todo.replace(
        (0..3)
            .map(|index| {
                crate::db::todo::TodoRecord::new(
                    format!("item {index}"),
                    crate::db::todo::TodoStatus::Todo,
                    i64::from(index),
                )
            })
            .collect(),
    );
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    let new = crate::ui::right_panel::todo::button_rect(
        geo.view.right_panel,
        &state,
        crate::app::tooltip::TodoButton::New,
    )
    .expect("[+] visible");
    let cursor = state.prompt.cursor();
    let focused_pane = state.active_tab().layout.focus();
    let mut sessions = HashMap::new();
    let mut dirty = false;

    // `[+]` 与 `[sort]` 之间的空档：不是按钮也不是行，应只聚焦容器。
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), new.right(), new.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(state.todo_focused(), "点工具栏空档时右栏保持选中");
    assert!(!state.todo.is_editing(), "空档不是行，不进入编辑");
    assert_eq!(state.todo.selected(), Some(0), "选中行不变");
    assert_eq!(state.prompt.cursor(), cursor, "光标不动");
    assert_eq!(
        state.active_tab().layout.focus(),
        focused_pane,
        "窗格焦点不动"
    );
    assert!(!dirty, "已聚焦时点工具栏空档不产生变化");
}

#[test]
fn todo_keys_never_reach_pty() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    assert!(state.todo_focused(), "切到 Todo tab 后右栏持焦点");
    let mut sessions = HashMap::new();
    let keys = [
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        // 下面三种都**不在** `todo_key` 映射表里：它们只能靠 `route` 的
        // `todo_focused` 分支吞掉。若该分支写成「未映射键回落去编码写窗格」，
        // 这三条就会变成 `Routed::Pane`，测试随即失败。
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::F(5), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Insert, KeyModifiers::NONE),
    ];

    // 路由层是唯一可能产出终端字节的地方。这里断言的是**强不变量**：
    // Todo 聚焦时任何键只能路由成 `None`（吞掉）或 `Routed::Todo`（进面板）；
    // `Routed::Pane`/`Lx`/`Editor` 全都意味着字节会流向别处。
    // （不断言「`sessions` 表为空」——那张表只会被 `write_to_pane` 查不会插，
    // 空表上的断言恒真，是空转测试。）
    for key in keys {
        let routed = crate::input::route(
            key,
            alacritty_terminal::term::TermMode::empty(),
            crate::app::state::FocusedContainer::Todo,
            None,
            false,
        );
        assert!(
            matches!(routed, None | Some(crate::input::Routed::Todo(_))),
            "{key:?} 只允许进 Todo 或被吞掉，实际 {routed:?}"
        );
    }

    // 端到端：`a` 开新建、`j`/`x` 成为文本、`Enter` 提交、`Tab` 被吞——
    // 全都留在 Todo 面板里。
    for key in keys {
        let mut dirty = false;
        handle_terminal_event(
            TerminalEvent::Key(key),
            &mut state,
            &mut sessions,
            &geo,
            &config,
            &mut ui::RenderCache::default(),
            &mut dirty,
        );
    }
    assert_eq!(state.todo.items()[0].text, "jx", "按键落在 Todo 编辑框");
    assert!(!state.todo.is_editing(), "Enter 已提交");
}

/// 点终端窗格要提交编辑、并释放 Todo 焦点（`focus_pane` 的两件事）。
#[test]
fn focus_pane_releases_todo_focus() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    state.todo.replace(vec![crate::db::todo::TodoRecord::new(
        "keep",
        crate::db::todo::TodoStatus::Todo,
        0,
    )]);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::New
    ));
    assert!(crate::app::update::apply_todo_paste(&mut state, "draft"));
    let pane = state.active_tab().layout.focus();
    let mut sessions = HashMap::new();
    let mut dirty = false;

    let inner = tiling::pane_inner_rect(geo.view.main_content);
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            inner.x + 1,
            inner.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert_eq!(
        state.active_tab().layout.focus(),
        pane,
        "前提：点的是终端窗格"
    );
    assert!(!state.todo_focused(), "点终端窗格释放 Todo 焦点");
    assert!(!state.todo.is_editing(), "编辑中的内容已提交");
    assert_eq!(state.todo.items().len(), 2, "提交后新增一条");
    assert_eq!(state.todo.items()[1].text, "draft");
}

/// 没有可撤销内容时 `Ctrl+Z` 必须被吞掉，不能漏进终端。
#[test]
fn ctrl_z_without_undo_is_consumed_not_forwarded() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    assert!(state.todo_focused(), "切到 Todo tab 后右栏持焦点");
    assert!(!state.todo.can_undo(), "前提：撤销槽为空");
    let mut sessions = HashMap::new();
    let mut dirty = false;

    let key = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(
        !matches!(
            crate::input::route(
                key,
                alacritty_terminal::term::TermMode::empty(),
                crate::app::state::FocusedContainer::Todo,
                None,
                false
            ),
            Some(crate::input::Routed::Pane(_))
        ),
        "Ctrl+Z 在 Todo 聚焦时绝不路由到终端"
    );
    handle_terminal_event(
        TerminalEvent::Key(key),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(!state.todo.can_undo(), "无内容可撤销");
    assert!(!dirty, "撤销槽为空时不产生状态变化");
}

#[test]
fn todo_key_escape_blurs() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    assert!(state.todo_focused(), "切到 Todo tab 后右栏持焦点");
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(!state.todo_focused(), "Esc 释放 Todo 焦点");
    assert!(dirty);
}

#[test]
fn ctrl_q_wins_over_todo_focus() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    assert!(state.todo_focused(), "切到 Todo tab 后右栏持焦点");
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(!state.should_quit, "第一次 Ctrl+Q 只显示退出 toast");
    assert!(state.quit_requested_at.is_some());
    let toast = state.toast.as_ref().expect("quit toast");
    assert_eq!(toast.message, crate::ui::text::EXIT_CONFIRM_TOAST);
    assert_eq!(toast.anchor, None, "退出提示必须是全局 toast");
    assert!(dirty, "退出请求置脏");
    assert!(state.todo_focused(), "Ctrl+Q 不碰 todo 焦点");
    assert!(state.todo.items().is_empty(), "Ctrl+Q 不改 todo 列表");
    assert!(!state.todo.is_editing(), "Ctrl+Q 不开编辑");
}

#[test]
fn pane_content_inner_is_zero_on_todo_tab() {
    // 兜底口径：Todo 下 prompt 没有可交互内容区，按内容区坐标换算必须拿到零矩形，
    // 否则残留路径会把鼠标位置写进一个看不见的编辑器光标。
    let config = desktop_config();
    let mut state = demo_terminal();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let prompt = state.prompt.id();
    let inner = tiling::pane_inner_rect(geo.view.right_panel);
    let active = super::mouse::hit::pane_content_inner(&state, &geo.view, prompt, inner);
    assert!(
        active.width > 0 && active.height > 0,
        "前提：Prompt 态内容区非空: {active:?}"
    );

    state.right_tab = RightTab::Todo;
    assert_eq!(
        super::mouse::hit::pane_content_inner(&state, &geo.view, prompt, inner),
        Rect::ZERO,
        "Todo 下 prompt 内容区为零矩形"
    );
}

#[test]
fn mouse_right_click_prompt_tree_on_todo_opens_todo_menu() {
    // 提示词树右键菜单的闸门：Todo 下内容区不接收提示词树右键，而是打开 Todo 菜单。
    // 正向对照在前提里：同一坐标在 Prompt 态确实能打开提示词树菜单。
    use crate::app::overlay::OverlayTarget;
    use crate::app::prompt::PromptItem;
    let config = desktop_config();
    let mut state = demo_terminal();
    update::show_prompt_tree(&mut state);
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(vec![], vec![PromptItem::single(7, None, "item", "body")]);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let area = paste::prompt_text_area(&geo.view);
    let target = (area.y.saturating_add(2)..area.bottom())
        .find_map(|row| {
            let index = ui::right_panel::prompt::tree::row_at(
                area,
                &state.prompt_owner().prompt_panel,
                area.x + 2,
                row,
            )?;
            let kind = state.prompt_owner().prompt_panel.rows().get(index)?.kind;
            matches!(
                kind,
                crate::app::prompt::PromptRowKind::Item
                    | crate::app::prompt::PromptRowKind::Temp
                    | crate::app::prompt::PromptRowKind::Folder
            )
            .then_some((area.x + 2, row))
        })
        .expect("前提：树中有可打开菜单的行");
    let (col, row) = target;
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Right), col, row),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(
        matches!(state.overlay, Some(Overlay::Menu(_))),
        "前提：Prompt 态同坐标能开菜单"
    );

    update::close_overlay(&mut state);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    dirty = false;
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Right), col, row),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("Todo 列表区右键打开 Todo 菜单");
    };
    assert!(
        matches!(
            menu.target,
            OverlayTarget::TodoItem { .. } | OverlayTarget::TodoBlank
        ),
        "目标为 TodoItem 或 TodoBlank: {:?}",
        menu.target
    );
    assert!(dirty);
}

#[test]
fn mouse_drag_on_todo_does_not_move_hidden_cursor() {
    // 拖拽光标跟随的闸门：Todo 下拖动不得改写隐藏编辑器的光标。
    let config = desktop_config();
    let mut state = demo_terminal();
    state.prompt.set_text("alpha beta gamma\nsecond line");
    state.prompt.resize(40, 8);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let text = geometry::prompt_text_rect(geo.view.right_panel);
    let prompt = state.prompt.id();
    let mut sessions = HashMap::new();
    let mut dirty = false;

    // 正向对照：Prompt 态拖拽会移动光标。
    update::focus_prompt(&mut state);
    update::begin_selection(&mut state, prompt, 0, 0);
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            text.x + 3,
            text.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.prompt.cursor() > 0, "前提：Prompt 态拖拽移动光标");

    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    let cursor = state.prompt.cursor();
    // `select_right_tab` 已清选区；这里直接构造拖拽事件，验证闸门而非选区状态。
    state.selection = Some(crate::app::selection::Selection::begin(prompt, 0, 0));
    dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            text.x + 1,
            text.y + 2,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(
        state.prompt.cursor(),
        cursor,
        "Todo 下拖拽不改隐藏编辑器的光标"
    );
    // 这一条由两道防线共同保证：`drag.rs` 的 `prompt_panel_active` 闸门与
    // `pane_content_inner` 的零矩形兜底。删掉闸门后零矩形提前返回，行为不变；
    // 删掉兜底后闸门兜住，行为也不变。两道都删才会漏，因此单独移除任一处的
    // 变异都不会让本用例变红——这是**冗余防线**，不是测试失效。
    state.selection = None;
}

#[test]
fn mouse_click_title_row_focuses_without_moving_cursor() {
    let config = desktop_config();
    let mut state = paged_prompt_state();
    state.set_focus(crate::app::state::FocusedContainer::Panes);
    state.prompt.set_cursor_offset_for_test(0);
    let geo = geometry(&state, &config, Rect::new(0, 0, 140, 30));
    let title = ui::right_panel::prompt::frame::title_row(geo.view.right_panel).expect("title row");
    assert_eq!(
        title.y,
        crate::tiling::pane_inner_rect(geo.view.right_panel).y + 1,
        "标题行 = 工具栏下一行的分割线"
    );
    // 标题行内找一个既非页控件、也非页名的空白列（避开两侧边框列的分割线拖拽区）。
    let blank_x = (title.x + 2..title.right().saturating_sub(2))
        .find(|x| {
            ui::right_panel::prompt::frame::prompt_page_control_at(
                geo.view.right_panel,
                &state,
                *x,
                title.y,
            )
            .is_none()
        })
        .expect("title row has blank column");
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), blank_x, title.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(state.prompt_focused(), "点标题行空白只把焦点交给编辑器");
    assert_eq!(state.prompt.cursor(), 0, "标题行点击不移动正文光标");
    assert!(dirty);
}

/// 释放 Todo 滚动条拖拽后必须清空抓取状态：否则之后所有左键拖拽都被 Todo 分支吞掉。
#[test]
fn todo_scrollbar_drag_releases_on_mouse_up() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    let visible = crate::ui::right_panel::todo::visible_rows(geo.view.right_panel);
    state.todo.replace(
        (0..visible + 8)
            .map(|index| {
                crate::db::todo::TodoRecord::new(
                    format!("t{index}"),
                    crate::db::todo::TodoStatus::Todo,
                    i64::try_from(index).unwrap_or(i64::MAX),
                )
            })
            .collect(),
    );
    state.todo.set_viewport_rows(visible);
    let bar = crate::ui::right_panel::todo::scrollbar(geo.view.right_panel, &state)
        .expect("前提：列表溢出");
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            bar.thumb.x,
            bar.thumb.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.todo_scroll_drag.is_some(), "前提：抓住了 thumb");

    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            bar.thumb.x,
            bar.thumb.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(
        state.todo_scroll_drag.is_none(),
        "松开必须释放抓取状态，否则后续所有拖拽被劫持"
    );
}

/// Prompt tab 下点正文右缘不得滚动隐藏的 Todo 列表（两者共用最右一列）。
#[test]
fn prompt_gutter_click_does_not_scroll_hidden_todo() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    assert_eq!(state.right_tab, RightTab::Prompt, "前提：Prompt tab");
    let visible = crate::ui::right_panel::todo::visible_rows(geo.view.right_panel);
    state.todo.replace(
        (0..visible + 8)
            .map(|index| {
                crate::db::todo::TodoRecord::new(
                    format!("t{index}"),
                    crate::db::todo::TodoStatus::Todo,
                    i64::try_from(index).unwrap_or(i64::MAX),
                )
            })
            .collect(),
    );
    state.todo.set_viewport_rows(visible);
    // 点 Todo 列表区最右列的最后一行：两面板的最右列重合（都是 inner.right()-1），
    // 这一行只在 Todo 列表轨道内，能真正触发「隐藏滚动条被点中」的路径。
    let list = crate::ui::right_panel::todo::list_rect(geo.view.right_panel);
    let bar = Rect {
        x: list.right(),
        y: list.y,
        width: 1,
        height: list.height,
    };
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            bar.x,
            bar.bottom().saturating_sub(1),
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert_eq!(state.todo.scroll(), 0, "隐藏的 Todo 列表不得被滚动");
    assert!(state.todo_scroll_drag.is_none(), "也不得开始 Todo 拖拽");
}

#[test]
fn mouse_drag_todo_onto_another_row_merges_into_group_without_breaking_double_click() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    state.todo.replace(vec![
        crate::db::todo::TodoRecord::new("task a", crate::db::todo::TodoStatus::Todo, 0),
        crate::db::todo::TodoRecord::new("task b", crate::db::todo::TodoStatus::Todo, 1),
        crate::db::todo::TodoRecord::new("task c", crate::db::todo::TodoStatus::InProgress, 2),
    ]);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    let list = crate::ui::right_panel::todo::list_rect(geo.view.right_panel);
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // 1. 按住第 0 行（"task a"）拖到第 2 行（"task c"）并松开：合并为同一聚合组且状态对齐目标。
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), list.x + 1, list.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.todo_drag.is_some(), "按下待办行登记拖拽起点");

    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            list.x + 1,
            list.y + 2,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state
            .todo_drag
            .as_ref()
            .is_some_and(|drag| drag.dragging && drag.target_index == Some(2)),
        "跨行拖动激活 dragging 并锁定目标行 2"
    );

    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            list.x + 1,
            list.y + 2,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.todo_drag.is_none(), "松手后清空拖拽状态");
    assert_eq!(state.todo.items()[0].text, "task b");
    assert!(state.todo.items()[0].group_id.is_none());
    assert_eq!(state.todo.items()[1].text, "task c");
    assert_eq!(state.todo.items()[2].text, "task a");
    assert!(
        state.todo.items()[1].group_id.is_some()
            && state.todo.items()[1].group_id == state.todo.items()[2].group_id,
        "task a 并入 task c 组成聚合组"
    );
    assert_eq!(
        state.todo.items()[2].status,
        crate::db::todo::TodoStatus::InProgress,
        "被并入条目的状态自动对齐目标组"
    );

    // 2. 点击聚合组状态锚点（2 条组首行 list.y + 1 的状态框 list.x + 2）：整组状态联动切换为 Done。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            list.x + 2,
            list.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(
        state.todo.items()[1].status,
        crate::db::todo::TodoStatus::Done
    );
    assert_eq!(
        state.todo.items()[2].status,
        crate::db::todo::TodoStatus::Done
    );

    // 3. 未跨行松开的连续两次点击仍正常触发双击行内编辑。
    for _ in 0..2 {
        handle_terminal_event(
            mouse(MouseEventKind::Down(MouseButton::Left), list.x + 1, list.y),
            &mut state,
            &mut sessions,
            &geo,
            &config,
            &mut cache,
            &mut dirty,
        );
        handle_terminal_event(
            mouse(MouseEventKind::Up(MouseButton::Left), list.x + 1, list.y),
            &mut state,
            &mut sessions,
            &geo,
            &config,
            &mut cache,
            &mut dirty,
        );
    }
    assert_eq!(
        state.todo.editing().map(|edit| edit.input.text()),
        Some("task b"),
        "原地双击第 0 行进入行内编辑"
    );
}

#[test]
fn tab_switch_collapse_wheel_and_right_click_handle_todo_drag_cleanly() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    let visible = crate::ui::right_panel::todo::visible_rows(geo.view.right_panel);
    state.todo.replace(
        (0..visible + 6)
            .map(|index| {
                crate::db::todo::TodoRecord::new(
                    format!("item {index}"),
                    crate::db::todo::TodoStatus::Todo,
                    i64::try_from(index).unwrap_or(i64::MAX),
                )
            })
            .collect(),
    );
    state.todo.set_viewport_rows(visible);
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    let list = crate::ui::right_panel::todo::list_rect(geo.view.right_panel);
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // 1. 按下第 0 行并拖到第 1 行；滚轮只滚视口，落点按滚动后的指针行重算。
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), list.x + 1, list.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            list.x + 1,
            list.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.todo_drag.as_ref().is_some_and(|d| d.dragging));
    handle_terminal_event(
        mouse(MouseEventKind::ScrollDown, list.x + 1, list.y + 1),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(
        state.todo.scroll(),
        usize::try_from(crate::app::update::WHEEL_LINES).expect("wheel lines"),
        "拖拽待办行期间滚轮只改视口"
    );
    assert_eq!(
        state.todo_drag.as_ref().and_then(|drag| drag.target_index),
        Some(4),
        "落点按滚动后的指针行重算"
    );
    assert!(
        state.todo_drag.as_ref().is_some_and(|drag| drag.dragging),
        "滚动让指针原地跨行，拖拽保持置臂"
    );

    // 2. 拖动期间右键点击：立即取消 todo_drag，后续左键松开不会把两行合并。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Right),
            list.x + 1,
            list.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.todo_drag.is_none(), "右键按下必须取消在途 todo_drag");
    update::close_overlay(&mut state);
    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            list.x + 1,
            list.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state
            .todo
            .items()
            .iter()
            .all(|item| item.group_id.is_none()),
        "被右键中止的拖拽在左键释放时不得合并条目"
    );

    // 3. 拖动期间切到 Prompt tab 或折叠右栏：drag/up 分支防御性清空残留 todo_drag，不误合并。
    state.todo_row_click = None;
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), list.x + 1, list.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.todo_drag.is_some());
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            list.x + 1,
            list.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    state.right_tab = RightTab::Prompt;
    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            list.x + 1,
            list.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state.todo_drag.is_none(),
        "非 Todo tab 下松开左键清空残留 todo_drag"
    );
    assert!(
        state
            .todo
            .items()
            .iter()
            .all(|item| item.group_id.is_none()),
        "非 Todo tab 下松开左键不得合并后台 Todo 条目"
    );

    state.right_tab = RightTab::Todo;
    state.todo_row_click = None;
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), list.x + 1, list.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.todo_drag.is_some());
    state.prompt_collapsed = true;
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            list.x + 1,
            list.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state.todo_drag.is_none(),
        "右栏折叠后拖拽立即清空残留 todo_drag"
    );
}

#[test]
fn todo_scope_list_mouse_keyboard_wheel_scrollbar_and_menu_wiring() {
    use crate::app::overlay::OverlayTarget;
    use crate::app::state::todo::{TodoScope, TodoViewMode};
    use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

    struct Env {
        state: AppState,
        sessions: HashMap<PaneId, PtySession>,
        geo: super::super::session::Geometry,
        config: Config,
        cache: ui::RenderCache,
        dirty: bool,
    }
    impl Env {
        fn ev(&mut self, ev: TerminalEvent) {
            handle_terminal_event(
                ev,
                &mut self.state,
                &mut self.sessions,
                &self.geo,
                &self.config,
                &mut self.cache,
                &mut self.dirty,
            );
        }
        fn key(&mut self, c: KeyCode, m: KeyModifiers) {
            self.ev(TerminalEvent::Key(KeyEvent::new(c, m)));
        }
        fn m(&mut self, k: MouseEventKind, x: u16, y: u16) {
            self.ev(mouse(k, x, y));
        }
    }

    let mut state = demo_terminal();
    state.workspaces[0].name = "ws-a".into();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/todo-ev-a"));
    state.workspaces[0].git = None;
    state.workspace_history.loaded = true;
    let today = state.todo.today_date().to_string();
    let records: Vec<TodoRecord> = (0..30)
        .map(|i| {
            let mut r = TodoRecord::new_on(
                &today,
                format!("h-{i}"),
                TodoStatus::Todo,
                TodoPriority::P1,
                0,
            )
            .with_workspace_key(format!("/tmp/hist-ev-{i:02}"));
            r.id = format!("h-{i}");
            r
        })
        .collect();
    update::apply_todo_list(&mut state, records);
    let (config, geo) = toolbar_geometry(&mut state);
    assert!(update::select_right_tab(&mut state, RightTab::Todo));
    let mut env = Env {
        state,
        sessions: HashMap::new(),
        geo,
        config,
        cache: ui::RenderCache::default(),
        dirty: false,
    };
    let (down, drag, up, rdown) = (
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
        MouseEventKind::Down(MouseButton::Right),
    );

    let btn = ui::right_panel::todo::button_rect(
        env.geo.view.right_panel,
        &env.state,
        crate::app::tooltip::TodoButton::List,
    )
    .expect("[≡]");
    env.m(down, btn.x, btn.y);
    assert_eq!(env.state.todo.view_mode(), TodoViewMode::ScopeList);
    env.key(KeyCode::Char('l'), KeyModifiers::CONTROL);
    assert_eq!(env.state.todo.view_mode(), TodoViewMode::Items);
    env.key(KeyCode::Char('l'), KeyModifiers::SUPER);
    assert_eq!(env.state.todo.view_mode(), TodoViewMode::ScopeList);

    let bar = ui::right_panel::todo::scope_list::scrollbar(env.geo.view.right_panel, &env.state)
        .expect("sb");
    env.m(MouseEventKind::ScrollDown, bar.track.x - 2, bar.track.y);
    assert!(env.state.todo.scope_list.scroll > 0);
    let bar = ui::right_panel::todo::scope_list::scrollbar(env.geo.view.right_panel, &env.state)
        .expect("sb after scroll");
    env.m(down, bar.thumb.x, bar.thumb.y);
    assert!(env.state.todo.scope_list.scroll_drag.is_some());
    env.m(drag, bar.track.x, bar.track.bottom() - 1);
    env.m(up, bar.track.x, bar.track.bottom() - 1);
    assert!(env.state.todo.scope_list.scroll_drag.is_none());
    let _ = update::set_todo_scope_scroll(&mut env.state, 0, bar.visible);

    let body =
        ui::right_panel::geometry::body_rect(tiling::pane_inner_rect(env.geo.view.right_panel));
    env.m(MouseEventKind::Moved, body.x + 2, body.y + 2);
    assert_eq!(env.state.todo.scope_list.hover, Some(0));
    env.m(rdown, body.x + 2, body.y + 2);
    assert!(
        matches!(env.state.overlay, Some(Overlay::Menu(ref m)) if matches!(m.target, OverlayTarget::TodoScope { scope: TodoScope::Global, .. }))
    );
    update::close_overlay(&mut env.state);

    env.key(KeyCode::Char('h'), KeyModifiers::NONE);
    env.key(
        KeyCode::Char('a'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    env.key(KeyCode::Char('x'), KeyModifiers::CONTROL);
    assert_eq!(env.state.todo.scope_list.search.text(), "");
    assert!(env.state.toast.is_some());
    env.m(down, body.x + 2, body.y + 2);
    assert_eq!(env.state.todo.view_mode(), TodoViewMode::Items);
    assert_eq!(env.state.todo.active_scope(), &TodoScope::Global);
}

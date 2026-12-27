//! `Lx` 主输入框与 `DetailComposer` 类飞书列表键盘路由及 `/` `@` 回归测试。

use std::path::PathBuf;

use crate::app::actions::LxInput;
use crate::app::state::{AppState, LxEntry, PaneView, SlashPanel, SubagentRun, TaskPage, TaskTab};
use crate::app::update::{apply_lx_input, set_lx_entry};
use crate::tiling::PaneId;

fn lx_state() -> (AppState, PaneId) {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .set_mention_root(Some(PathBuf::from("/repo")));
    (state, pane)
}

fn type_lx(state: &mut AppState, text: &str) {
    for ch in text.chars() {
        apply_lx_input(state, LxInput::Char(ch));
    }
}

#[test]
fn lx_tab_indents_list_while_shift_tab_switches_work_mode_without_outdenting() {
    use crate::chat::work_mode::WorkMode;

    let (mut state, pane) = lx_state();
    type_lx(&mut state, "1. first");
    apply_lx_input(&mut state, LxInput::Newline);
    type_lx(&mut state, "second");
    apply_lx_input(&mut state, LxInput::Newline);
    type_lx(&mut state, "third");

    // 回到 `2. second` 行按 Tab 缩进仍生效
    apply_lx_input(&mut state, LxInput::Up);
    apply_lx_input(&mut state, LxInput::Tab);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "1. first\n  1. second\n2. third"
    );

    // 主输入框已移除 Shift+Tab 列表反缩进，改为切换 Plan/Build 并保留草稿
    apply_lx_input(&mut state, LxInput::PrevStep);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.work_mode, WorkMode::Plan);
    assert_eq!(target.lx.input, "1. first\n  1. second\n2. third");

    // Plan 模式下再按 Shift+Tab 打开 Build 选择面板，草稿保持不变
    apply_lx_input(&mut state, LxInput::PrevStep);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(matches!(target.lx.slash, Some(SlashPanel::BuildReview(_))));
    assert_eq!(target.lx.input, "1. first\n  1. second\n2. third");
}

#[test]
fn lx_triggers_slash_and_mention_immediately_after_removing_list_item() {
    let (mut state, pane) = lx_state();

    // 1. `- ` 触发 BlockPanel 后 Backspace 移除，输入 `/` 立即弹出命令面板
    type_lx(&mut state, "- ");
    assert!(state.pane_anywhere(pane).expect("pane").lx.panel.is_some());
    apply_lx_input(&mut state, LxInput::Backspace);
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.input, "");
        assert!(lx.panel.is_none());
    }
    type_lx(&mut state, "/");
    assert!(
        matches!(
            state.pane_anywhere(pane).expect("pane").lx.slash,
            Some(SlashPanel::Commands { .. })
        ),
        "移除 `- ` 后输入 `/` 必须打开命令面板"
    );

    // 2. 删除 `/` 后重新建立有序列表并按 Backspace 移除标记，输入 `@` 立即触发提及面板
    apply_lx_input(&mut state, LxInput::Backspace);
    type_lx(&mut state, "1. a");
    apply_lx_input(&mut state, LxInput::Newline);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "1. a\n2. "
    );
    apply_lx_input(&mut state, LxInput::Backspace);
    assert_eq!(state.pane_anywhere(pane).expect("pane").lx.input, "1. a\n");
    type_lx(&mut state, "@");
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .mention_visible(),
        "移除列表项后输入 `@` 必须立即触发提及面板"
    );

    // 3. 缩进前导空白下的 `/model` 触发与采纳不留残余空白
    apply_lx_input(&mut state, LxInput::Clear);
    type_lx(&mut state, "  /mod");
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(SlashPanel::Commands { .. })
    ));
    apply_lx_input(&mut state, LxInput::Enter);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "", "采纳带前导空格的 `/mod` 必须清净整行");
}

#[test]
fn lx_ai_web_home_shift_tab_keeps_injection_toggle_priority_over_list_outdent() {
    let (mut state, pane) = lx_state();
    set_lx_entry(&mut state, pane, LxEntry::AiWeb);
    state.ai_web_prompts.deepseek.prompt = "Always reply concisely.".into();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "  - nested".into();
    state.pane_mut_anywhere(pane).expect("pane").lx.cursor = 10;

    apply_lx_input(&mut state, LxInput::PrevStep);
    assert!(
        !state.ai_web_prompts.deepseek.enabled,
        "AI Web 首页 Shift+Tab 优先切换注入开关"
    );
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "  - nested",
        "AI Web 首页优先分支不顺便反缩进列表"
    );
}

#[test]
fn detail_composers_support_feishu_list_tab_shift_tab_backspace_and_slash_after_removal() {
    // 1. BTW DetailComposer
    let (mut btw_state, pane) = lx_state();
    {
        let target = btw_state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.chat.session_id = Some("sess-1".into());
        target.lx.task = Some(TaskPage {
            tab: TaskTab::Btw,
            ..Default::default()
        });
        target.lx.btw.ensure_thread("qa-1");
        target.lx.btw.editing = true;
        target.lx.btw.qa_loaded = true;
        target
            .lx
            .sync_btw_composer_context(Some(PathBuf::from("/repo")), None);
    }
    type_lx(&mut btw_state, "- ");
    assert!(
        btw_state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .active_editor()
            .panel
            .is_some(),
        "BTW composer `- ` 打开 BlockPanel"
    );
    // 面板打开时 Tab 先采纳，再 Tab 缩进，Shift+Tab 反缩进，Backspace 删除
    apply_lx_input(&mut btw_state, LxInput::Tab);
    apply_lx_input(&mut btw_state, LxInput::Tab);
    assert_eq!(
        btw_state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .active_editor()
            .input,
        "  - "
    );
    apply_lx_input(&mut btw_state, LxInput::PrevStep);
    assert_eq!(
        btw_state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .active_editor()
            .input,
        "- "
    );
    apply_lx_input(&mut btw_state, LxInput::Backspace);
    assert_eq!(
        btw_state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .active_editor()
            .input,
        ""
    );
    type_lx(&mut btw_state, "/");
    assert!(
        matches!(
            btw_state
                .pane_anywhere(pane)
                .expect("pane")
                .lx
                .active_editor()
                .slash,
            Some(SlashPanel::Commands { .. })
        ),
        "BTW composer 移除列表后输入 `/` 正常打开命令面板"
    );

    // 2. Agents 追问 DetailComposer
    let (mut agent_state, pane) = lx_state();
    {
        let target = agent_state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.chat.session_id = Some("sess-1".into());
        target.lx.agents.runs = vec![SubagentRun::from_record(&crate::db::chat::SubagentRecord {
            agent_id: "sub-1".into(),
            nickname: None,
            agent_path: "/root/sub-1".into(),
            child_session_id: "child-1".into(),
            parent_session_id: "sess-1".into(),
            spawn_message_id: None,
            role: crate::chat::agent::AgentRole::Explorer,
            model_provider: String::new(),
            model_id: String::new(),
            model_variant: None,
            status: "idle".into(),
            title: "check".into(),
            created_at_ms: 0,
            completed_at_ms: Some(1_000),
            report_json: None,
            report_delivered: false,
        })];
        target.lx.agents.ensure_composer("sub-1");
        let page = target.lx.task.get_or_insert_with(Default::default);
        page.tab = TaskTab::Agents;
        page.agent_edit = Some("sub-1".into());
        target.lx.sync_agent_composer_context();
    }
    type_lx(&mut agent_state, "1. one");
    apply_lx_input(&mut agent_state, LxInput::Newline);
    type_lx(&mut agent_state, "two");
    apply_lx_input(&mut agent_state, LxInput::Tab);
    assert_eq!(
        agent_state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .active_editor()
            .input,
        "1. one\n  1. two"
    );
    apply_lx_input(&mut agent_state, LxInput::PrevStep);
    assert_eq!(
        agent_state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .active_editor()
            .input,
        "1. one\n2. two"
    );
}

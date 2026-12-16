//! Subagent 与 BTW 详情追问 `DetailComposer` 内存输入历史测试。

use super::*;
use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::lx::agent::SubagentRun;
use crate::app::state::{PaneView, TaskPage, TaskTab};
use crate::app::update::chat::btw::{AcceptedBtw, on_accepted};
use crate::app::update::pane::apply_lx_input;
use crate::chat::agent::AgentRole;
use crate::db::chat::SubagentRecord;

fn setup_agent_edit_state() -> (AppState, PaneId) {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    let run = SubagentRun::from_record(&SubagentRecord {
        agent_id: "sub-1".into(),
        nickname: None,
        agent_path: "/root/sub-1".into(),
        child_session_id: "sess-child".into(),
        parent_session_id: "sess-parent".into(),
        spawn_message_id: None,
        role: AgentRole::Explorer,
        model_provider: String::new(),
        model_id: String::new(),
        model_variant: None,
        status: "idle".into(),
        title: "explore".into(),
        created_at_ms: 0,
        completed_at_ms: Some(100),
        report_json: None,
        report_delivered: false,
    });
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.chat.session_id = Some("sess-parent".into());
        target.lx.agents.runs = vec![run];
        target.lx.task = Some(TaskPage {
            tab: TaskTab::Agents,
            ..Default::default()
        });
    }
    apply_lx_input(&mut state, LxInput::EnterFolder);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.agent_edit_id(),
        Some("sub-1")
    );
    (state, pane)
}

fn setup_btw_edit_state() -> (AppState, PaneId) {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.chat.session_id = Some("sess-parent".into());
        target.lx.task = Some(TaskPage {
            tab: TaskTab::Btw,
            ..Default::default()
        });
        target.lx.btw.ensure_thread("qa-1");
        target.lx.btw.editing = true;
    }
    (state, pane)
}

fn type_lx(state: &mut AppState, text: &str) {
    for ch in text.chars() {
        apply_lx_input(state, LxInput::Char(ch));
    }
}

#[test]
fn agent_detail_history_records_in_memory_browses_preserves_draft_and_esc_exits_browse_first() {
    let (mut state, pane) = setup_agent_edit_state();

    // 提交两轮追问：仅写内存历史，不产生 RecordPromptHistory DB Effect。
    type_lx(&mut state, "first agent followup");
    apply_lx_input(&mut state, LxInput::Enter);
    type_lx(&mut state, "second agent followup");
    apply_lx_input(&mut state, LxInput::Enter);

    assert_eq!(
        state
            .agent_detail_history
            .entries()
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>(),
        vec!["first agent followup", "second agent followup"]
    );
    assert!(state.btw_detail_history.is_empty());
    assert!(state.prompt_history.is_empty());
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RecordPromptHistory { .. })),
        "不持久化详情输入历史"
    );

    // 保留当前草稿并按 ↑/↓ 浏览，Esc 先退出浏览再退出编辑态。
    type_lx(&mut state, "unsent draft");
    apply_lx_input(&mut state, LxInput::Home);
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .text(),
        "second agent followup"
    );
    apply_lx_input(&mut state, LxInput::Home);
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .text(),
        "first agent followup"
    );
    apply_lx_input(&mut state, LxInput::End);
    apply_lx_input(&mut state, LxInput::Down);
    apply_lx_input(&mut state, LxInput::End);
    apply_lx_input(&mut state, LxInput::Down);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .text(),
        "unsent draft"
    );

    // 再次进入浏览态：首按 Esc 退出浏览态但留在编辑态，再按 Esc 才退出编辑态。
    apply_lx_input(&mut state, LxInput::Home);
    apply_lx_input(&mut state, LxInput::Up);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .editor()
            .history_browsing()
    );
    apply_lx_input(&mut state, LxInput::Escape);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.agent_edit_id(),
        Some("sub-1"),
        "首按 Esc 只退历史浏览，不退出编辑态"
    );
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .editor()
            .history_browsing()
    );
    apply_lx_input(&mut state, LxInput::Escape);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.agent_edit_id(),
        None
    );
}

#[test]
fn multiline_draft_only_triggers_history_at_doc_boundaries() {
    let (mut state, pane) = setup_agent_edit_state();
    state.agent_detail_history.record("older question");

    type_lx(&mut state, "line1");
    apply_lx_input(&mut state, LxInput::Newline);
    type_lx(&mut state, "line2");
    // 光标在第二行末尾按 ↑：应移动到第一行而非立即翻历史。
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .text(),
        "line1\nline2"
    );
    // 移到文首再按 ↑：翻到历史。
    apply_lx_input(&mut state, LxInput::DocStart);
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .text(),
        "older question"
    );
}

#[test]
fn slash_panel_takes_priority_over_detail_history() {
    let (mut state, pane) = setup_btw_edit_state();
    state.btw_detail_history.record("saved btw");

    type_lx(&mut state, "/");
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .btw
            .active_composer()
            .expect("composer")
            .slash
            .is_some()
    );
    apply_lx_input(&mut state, LxInput::Home);
    apply_lx_input(&mut state, LxInput::Up);
    // `/` 面板打开期间文本不被历史覆盖。
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .btw
            .active_composer()
            .expect("composer")
            .input,
        "/"
    );
}

#[test]
fn btw_detail_history_records_on_accepted_isolates_and_survives_session_switch() {
    let (mut state, pane) = setup_btw_edit_state();
    type_lx(&mut state, "ask btw about auth");
    apply_lx_input(&mut state, LxInput::Enter);

    // 仅发 Effect 尚未被接受时，不记入历史。
    assert!(state.btw_detail_history.is_empty());

    let submit_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .btw
        .active_thread()
        .expect("thread")
        .pending_submit
        .as_ref()
        .expect("pending")
        .0
        .clone();
    assert!(on_accepted(
        &mut state,
        pane,
        AcceptedBtw {
            qa_id: "qa-1".into(),
            submit_id,
            thread_id: "th-1".into(),
            child_session_id: "child-1".into(),
            user_message_id: "u-1".into(),
            text: "ask btw about auth".into(),
        },
    ));

    assert_eq!(
        state
            .btw_detail_history
            .entries()
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>(),
        vec!["ask btw about auth"]
    );
    assert!(state.agent_detail_history.is_empty());
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RecordPromptHistory { .. }))
    );

    // 切换主会话清空 LxBtw，但 AppState.btw_detail_history 进程内保留。
    crate::app::update::chat::new_session(&mut state, pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.task = Some(TaskPage {
            tab: TaskTab::Btw,
            ..Default::default()
        });
        target.lx.btw.ensure_thread("qa-2");
        target.lx.btw.editing = true;
    }
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .btw
            .active_composer()
            .expect("composer")
            .input,
        "ask btw about auth"
    );
}

#[test]
fn bang_prefixed_detail_history_preserves_literal_bang_and_chat_mode() {
    use crate::app::state::LxInputMode;

    // BTW composer
    let (mut btw_state, btw_pane) = setup_btw_edit_state();
    btw_state.btw_detail_history.record("!git status");
    type_lx(&mut btw_state, "draft");
    apply_lx_input(&mut btw_state, LxInput::Home);
    apply_lx_input(&mut btw_state, LxInput::Up);
    {
        let editor = btw_state
            .pane_anywhere(btw_pane)
            .expect("pane")
            .lx
            .btw
            .active_composer()
            .expect("composer");
        assert_eq!(editor.input, "!git status");
        assert_eq!(editor.input_mode(), LxInputMode::Chat);
        assert!(!editor.shell_mode());
    }
    apply_lx_input(&mut btw_state, LxInput::End);
    apply_lx_input(&mut btw_state, LxInput::Down);
    assert_eq!(
        btw_state
            .pane_anywhere(btw_pane)
            .expect("pane")
            .lx
            .btw
            .active_composer()
            .expect("composer")
            .input,
        "draft"
    );

    // Subagent composer
    let (mut agent_state, agent_pane) = setup_agent_edit_state();
    agent_state.agent_detail_history.record("!cargo test");
    type_lx(&mut agent_state, "agent draft");
    apply_lx_input(&mut agent_state, LxInput::Home);
    apply_lx_input(&mut agent_state, LxInput::Up);
    {
        let editor = agent_state
            .pane_anywhere(agent_pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .editor();
        assert_eq!(editor.input, "!cargo test");
        assert_eq!(editor.input_mode(), LxInputMode::Chat);
        assert!(!editor.shell_mode());
    }
}

#[test]
fn mention_panel_edit_and_confirm_clear_history_browsing_in_detail_composers() {
    use crate::app::markdown::MentionEntry;
    use crate::app::update::{
        MentionScanOwner, apply_lx_mention_entries, take_lx_mention_scan_requests,
    };

    // 1. Subagent composer: recall `@` entry -> edit char clears browse; confirm candidate clears browse.
    let (mut state, pane) = setup_agent_edit_state();
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.set_mention_root(Some(std::path::PathBuf::from("/work/demo")));
        lx.sync_agent_composer_context();
    }
    state.agent_detail_history.record("check @");
    state.agent_detail_history.record("see @src");

    // 两次 `↑` 退到更早条目，再 `LineEnd` + `↓` 落回 `"see @src"` 文末，激活 `@` 提及面板且仍处于浏览态。
    apply_lx_input(&mut state, LxInput::Up);
    apply_lx_input(&mut state, LxInput::Up);
    apply_lx_input(&mut state, LxInput::LineEnd);
    apply_lx_input(&mut state, LxInput::Down);
    let (_, owner, generation, root) = take_lx_mention_scan_requests(&mut state)
        .into_iter()
        .find(|(_, owner, ..)| matches!(owner, MentionScanOwner::Agent(_)))
        .expect("agent mention scan");
    apply_lx_mention_entries(
        &mut state,
        pane,
        owner,
        generation,
        &root,
        vec![MentionEntry {
            path: "src/main.rs".into(),
            is_directory: false,
        }],
    );
    {
        let editor = state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .editor();
        assert!(editor.mention_visible());
        assert!(editor.history_browsing());
    }
    // Typing while mention panel is visible clears history_browsing().
    apply_lx_input(&mut state, LxInput::Char('m'));
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .editor()
            .history_browsing()
    );

    // Re-enter browse on `@` with cursor at end, then confirm candidate via Enter -> clears history_browsing().
    apply_lx_input(&mut state, LxInput::Escape); // dismiss mention
    apply_lx_input(&mut state, LxInput::Clear);
    apply_lx_input(&mut state, LxInput::Up);
    apply_lx_input(&mut state, LxInput::Up);
    apply_lx_input(&mut state, LxInput::LineEnd);
    apply_lx_input(&mut state, LxInput::Down);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .editor()
            .history_browsing()
    );
    apply_lx_input(&mut state, LxInput::Enter);
    {
        let editor = state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .agents
            .composer("sub-1")
            .expect("composer")
            .editor();
        assert!(!editor.history_browsing());
        assert_eq!(editor.input, "see @src/main.rs ");
    }

    // 2. BTW composer: recall `@` entry -> edit char clears browse; confirm candidate clears browse.
    let (mut btw_state, btw_pane) = setup_btw_edit_state();
    btw_state
        .pane_mut_anywhere(btw_pane)
        .expect("pane")
        .lx
        .set_mention_root(Some(std::path::PathBuf::from("/work/demo")));
    btw_state
        .pane_mut_anywhere(btw_pane)
        .expect("pane")
        .lx
        .sync_btw_composer_context(Some(std::path::PathBuf::from("/work/demo")), None);
    btw_state.btw_detail_history.record("older");
    btw_state.btw_detail_history.record("ask @src");
    apply_lx_input(&mut btw_state, LxInput::Up);
    apply_lx_input(&mut btw_state, LxInput::Up);
    apply_lx_input(&mut btw_state, LxInput::LineEnd);
    apply_lx_input(&mut btw_state, LxInput::Down);
    let (_, owner, generation, root) = take_lx_mention_scan_requests(&mut btw_state)
        .into_iter()
        .find(|(_, owner, ..)| matches!(owner, MentionScanOwner::Btw(_)))
        .expect("btw mention scan");
    apply_lx_mention_entries(
        &mut btw_state,
        btw_pane,
        owner,
        generation,
        &root,
        vec![MentionEntry {
            path: "src/lib.rs".into(),
            is_directory: false,
        }],
    );
    assert!(
        btw_state
            .pane_anywhere(btw_pane)
            .expect("pane")
            .lx
            .btw
            .active_composer()
            .expect("composer")
            .mention_visible()
    );
    assert!(
        btw_state
            .pane_anywhere(btw_pane)
            .expect("pane")
            .lx
            .btw
            .active_composer()
            .expect("composer")
            .history_browsing()
    );
    apply_lx_input(&mut btw_state, LxInput::Char('l'));
    assert!(
        !btw_state
            .pane_anywhere(btw_pane)
            .expect("pane")
            .lx
            .btw
            .active_composer()
            .expect("composer")
            .history_browsing()
    );

    apply_lx_input(&mut btw_state, LxInput::Escape);
    apply_lx_input(&mut btw_state, LxInput::Clear);
    apply_lx_input(&mut btw_state, LxInput::Up);
    apply_lx_input(&mut btw_state, LxInput::Up);
    apply_lx_input(&mut btw_state, LxInput::LineEnd);
    apply_lx_input(&mut btw_state, LxInput::Down);
    assert!(
        btw_state
            .pane_anywhere(btw_pane)
            .expect("pane")
            .lx
            .btw
            .active_composer()
            .expect("composer")
            .history_browsing()
    );
    apply_lx_input(&mut btw_state, LxInput::Enter);
    let btw_editor = btw_state
        .pane_anywhere(btw_pane)
        .expect("pane")
        .lx
        .btw
        .active_composer()
        .expect("composer");
    assert!(!btw_editor.history_browsing());
    assert!(btw_editor.input.contains("src/lib.rs"));
}

#[test]
fn composer_clear_ends_history_browsing() {
    let (mut state, pane) = setup_btw_edit_state();
    state.btw_detail_history.record("old question");
    apply_lx_input(&mut state, LxInput::Up);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .btw
            .active_composer()
            .expect("composer")
            .history_browsing()
    );
    composer::clear(&mut state, pane);
    let editor = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .btw
        .active_composer()
        .expect("composer");
    assert!(editor.input.is_empty());
    assert!(!editor.history_browsing());
}

#[test]
fn try_send_persists_folded_paste_tokens_in_turn_and_prompt_history_for_recall() {
    let tok = crate::app::paste::encode_pasted_text("line 1\nline 2\nline 3");
    let expected_draft = format!("Please analyze {tok}");
    let mut state = ready_state(&expected_draft);
    let pane = focus_pane(&state);

    assert!(try_send(&mut state, pane));
    let (generation, sent_draft) = match &state.pane_anywhere(pane).unwrap().lx.chat.request {
        RequestState::Committing {
            generation, draft, ..
        } => (*generation, draft.clone()),
        other => panic!("expected Committing, got {other:?}"),
    };
    assert_eq!(sent_draft, expected_draft);

    let begin_draft = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            crate::app::effects::Effect::BeginChatTurn { draft, .. } => Some(draft.clone()),
            _ => None,
        })
        .expect("BeginChatTurn effect");
    assert_eq!(begin_draft, expected_draft);

    // On commit ack, input is cleared and prompt_history records the folded token so ↑ recalls it folded.
    assert!(on_turn_committed(
        &mut state,
        pane,
        generation,
        &committed("sess-fold")
    ));
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.input, "");
    assert_eq!(
        state
            .prompt_history
            .entries()
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>(),
        vec![expected_draft.as_str()]
    );

    // Pressing Up in Lx input box recalls the history entry with the folded token intact!
    crate::app::update::apply_lx_input(&mut state, crate::app::actions::LxInput::Up);
    let lx = &state.pane_anywhere(pane).unwrap().lx;
    assert_eq!(lx.input, expected_draft);
    assert_eq!(
        lx.projection().text(),
        "Please analyze [Pasted text 3 lines]"
    );
}

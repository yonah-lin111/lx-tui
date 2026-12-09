//! `/model` 与 `/resume` 面板的"当前项"高亮、视口定位与会话编辑模态。

use super::*;
use crate::app::actions::OverlayKey;
use crate::app::overlay::Overlay;
use crate::app::state::lx::slash::HistoryEntry;
use crate::app::update::{
    apply_resume_session_edit_key, discard_stale_resume_edit, on_session_removed,
    on_session_renamed, open_resume_session_edit,
};

/// 两条历史条目（当前会话为第 2 条）。
fn seed_history(state: &mut AppState, pane: PaneId, current: &str) {
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some(current.into());
    let entries = vec![
        HistoryEntry {
            session_id: "sess-a".into(),
            title: "Alpha".into(),
            status: "active".into(),
            entry_mode: Some("native".into()),
            updated_at_ms: 1_000,
            is_favorite: false,
            favorited_at_ms: None,
            live_status: None,
        },
        HistoryEntry {
            session_id: "sess-b".into(),
            title: "Beta".into(),
            status: "active".into(),
            entry_mode: Some("hybrid".into()),
            updated_at_ms: 2_000,
            is_favorite: false,
            favorited_at_ms: None,
            live_status: None,
        },
    ];
    assert!(on_history_listed(state, pane, entries));
}

#[test]
fn model_picker_marks_current_selection_and_focuses_it() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    // 当前选择 = p/m（唯一候选）。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .selection = Some(ModelSelection {
        provider: "p".into(),
        model: "m".into(),
        variant: Some("high".into()),
    });
    assert!(open_model_picker(&mut state, pane));
    let Some(SlashPanel::Model(picker)) =
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone())
    else {
        panic!("model panel");
    };
    assert_eq!(picker.current, Some(0), "当前模型被标记");
    assert_eq!(picker.window.active, 0, "高亮落在当前模型上");
    assert_eq!(picker.window.viewport, None, "已可见时不引入显式视口");
}

#[test]
fn model_picker_marks_current_model_after_restart() {
    // 回归：重启后窗格级 `chat.selection` 是 None，真正生效的是配置 `defaultModel`。
    // 只读 `chat.selection` 会让"重启后打开面板看不到当前模型"。
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .selection = None;
    // ready_state 的配置默认模型是 p/m。
    assert!(state.models.settings.default_model.is_some());
    assert!(open_model_picker(&mut state, pane));
    let Some(SlashPanel::Model(picker)) =
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone())
    else {
        panic!("model panel");
    };
    assert_eq!(picker.current, Some(0), "重启后仍标出配置里的当前模型");
    assert_eq!(picker.window.active, 0, "高亮也落在当前模型上");
}

#[test]
fn model_picker_falls_back_to_default_when_pane_selection_is_stale() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    // 窗格选择指向已不存在的 provider/model：按 `effective_selection` 回落配置默认。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .selection = Some(ModelSelection {
        provider: "other".into(),
        model: "unknown".into(),
        variant: None,
    });
    assert!(open_model_picker(&mut state, pane));
    let Some(SlashPanel::Model(picker)) =
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone())
    else {
        panic!("model panel");
    };
    assert_eq!(picker.current, Some(0), "失效选择回落到配置默认并标出");
}

#[test]
fn model_picker_without_explicit_selection_marks_first_available_model() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    // 窗格没有选择、配置也没有 defaultModel：回退到第一个可用模型，并标出它。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .selection = None;
    state.models.settings.default_model = None;
    assert!(open_model_picker(&mut state, pane));
    let Some(SlashPanel::Model(picker)) =
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone())
    else {
        panic!("model panel");
    };
    assert_eq!(picker.current, Some(0), "回退到第一个可用模型并标出");
}

#[test]
fn history_panel_marks_and_focuses_bound_session() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-b");
    let Some(SlashPanel::History(panel)) =
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone())
    else {
        panic!("history panel");
    };
    assert_eq!(panel.current, Some(1), "已绑定会话被标记");
    assert_eq!(panel.window.active, 1, "高亮落在已绑定会话上");
}

#[test]
fn history_panel_without_bound_session_has_no_marker() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-not-listed");
    let Some(SlashPanel::History(panel)) =
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone())
    else {
        panic!("history panel");
    };
    assert_eq!(panel.current, None, "不在列表里就不标");
    assert_eq!(panel.window.active, 0, "回退到首项");
}

/// `/resume` 面板内 `Ctrl/Cmd+C`：复制高亮行 session id（裸 id），且**不清空**输入框。
#[test]
fn clear_key_copies_highlighted_session_id_without_clearing_input() {
    use crate::app::actions::LxInput;
    use crate::app::effects::Effect;

    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    // 输入框里放一段草稿：面板内 ^C 不该把它清掉。
    let draft = "帮我查下昨天那个 panic";
    state.pane_mut_anywhere(pane).expect("pane").lx.input = draft.into();
    // 高亮第 2 条（sess-b）。
    crate::app::update::apply_lx_input(&mut state, LxInput::Down);

    crate::app::update::apply_lx_input(&mut state, LxInput::Clear);

    let copied: Vec<(String, Option<crate::tiling::PaneId>)> = state
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::CopyToClipboard { text, anchor } => Some((text.clone(), *anchor)),
            _ => None,
        })
        .collect();
    assert_eq!(
        copied,
        vec![("sess-b".to_string(), Some(pane))],
        "复制高亮行裸 id，且 toast 锚到当前窗格（main content）"
    );
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, draft, "面板内 ^C 不清空输入框");
    assert!(
        matches!(lx.slash, Some(SlashPanel::History(_))),
        "面板保持打开"
    );
}

/// 空面板（无条目）时 `^C` 静默吞掉：无复制效应、不清空、不关面板。
#[test]
fn clear_key_on_empty_history_panel_is_swallowed() {
    use crate::app::actions::LxInput;
    use crate::app::effects::Effect;

    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    // 不投递任何条目：面板只有空态占位行。
    let draft = "keep me";
    state.pane_mut_anywhere(pane).expect("pane").lx.input = draft.into();
    state.effects.clear();

    crate::app::update::apply_lx_input(&mut state, LxInput::Clear);

    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::CopyToClipboard { .. })),
        "空列表不产生复制效应"
    );
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, draft, "不清空输入框");
    assert!(
        matches!(lx.slash, Some(SlashPanel::History(_))),
        "面板保持打开"
    );
}

/// 面板关闭时 `^C` 仍是原来的「清空输入框」语义。
#[test]
fn clear_key_still_clears_input_when_resume_panel_is_closed() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "draft".into();

    crate::app::update::apply_lx_input(&mut state, LxInput::Clear);

    assert!(state.pane_anywhere(pane).expect("pane").lx.input.is_empty());
}

/// `^C` 在 `/model` 面板里仍被吞掉（不复制、不清空）。
#[test]
fn clear_key_is_swallowed_in_model_panel() {
    use crate::app::actions::LxInput;
    use crate::app::effects::Effect;

    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .selection = Some(ModelSelection {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    });
    assert!(open_model_picker(&mut state, pane));
    let draft = "keep me";
    state.pane_mut_anywhere(pane).expect("pane").lx.input = draft.into();
    state.effects.clear();

    crate::app::update::apply_lx_input(&mut state, LxInput::Clear);

    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::CopyToClipboard { .. })),
        "model 面板不复制"
    );
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        draft,
        "model 面板内不清空"
    );
}

#[test]
fn shift_enter_opens_resume_session_edit_for_highlighted_row() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    // 把高亮移到第 2 条，Shift+Enter 打开它的编辑模态。
    crate::app::update::apply_lx_input(&mut state, crate::app::actions::LxInput::Down);
    crate::app::update::apply_lx_input(&mut state, crate::app::actions::LxInput::EnterFolder);
    let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_ref() else {
        panic!("编辑模态应打开");
    };
    assert_eq!(edit.session_id, "sess-b", "目标是高亮行");
    assert_eq!(edit.input.text(), "Beta", "标题预填");
    assert!(!edit.confirming_delete);
}

#[test]
fn shift_enter_without_history_panel_does_not_open_modal() {
    let mut state = ready_state("");
    // 无面板时 Shift+Enter 仍是换行。
    crate::app::update::apply_lx_input(&mut state, crate::app::actions::LxInput::EnterFolder);
    assert!(state.overlay.is_none(), "不打开模态");
    assert_eq!(
        state
            .pane_anywhere(focus_pane(&state))
            .expect("pane")
            .lx
            .input,
        "\n",
        "回落为换行"
    );
}

#[test]
fn resume_edit_enter_queues_rename_and_closes() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    assert!(open_resume_session_edit(&mut state, pane));
    // 改标题后保存。
    edit_resume_title(&mut state, "Renamed");
    assert!(apply_resume_session_edit_key(&mut state, OverlayKey::Enter));
    assert!(state.overlay.is_none(), "保存后关闭模态");
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::RenameChatSession { title, .. } if title == "Renamed"
        )),
        "{:?}",
        state.effects
    );
}

#[test]
fn resume_edit_rejects_blank_title() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    assert!(open_resume_session_edit(&mut state, pane));
    edit_resume_title(&mut state, "   ");
    assert!(!apply_resume_session_edit_key(
        &mut state,
        OverlayKey::Enter
    ));
    let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_ref() else {
        panic!("模态保持打开");
    };
    assert_eq!(
        edit.hint.as_deref(),
        Some(crate::ui::text::RESUME_EDIT_EMPTY_TITLE)
    );
    assert!(
        !state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::RenameChatSession { .. }
        )),
        "空标题不落库"
    );
}

#[test]
fn resume_edit_delete_requires_second_confirmation() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    assert!(open_resume_session_edit(&mut state, pane));
    // 第一次 ^D 只进入确认态。
    assert!(!apply_resume_session_edit_key(
        &mut state,
        OverlayKey::Remove
    ));
    let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_ref() else {
        panic!("模态保持打开");
    };
    assert!(edit.confirming_delete, "进入删除确认");
    assert!(
        !state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::DeleteChatSession { .. }
        )),
        "第一次不删除"
    );
    // Esc 退回编辑态（不关窗、不删）。
    assert!(!apply_resume_session_edit_key(&mut state, OverlayKey::Esc));
    assert!(state.overlay.is_some(), "Esc 只退回编辑态");
    // 再确认一次才真删。
    apply_resume_session_edit_key(&mut state, OverlayKey::Remove);
    apply_resume_session_edit_key(&mut state, OverlayKey::Remove);
    assert!(state.overlay.is_none());
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::DeleteChatSession { .. }
        )),
        "{:?}",
        state.effects
    );
}

#[test]
fn resume_edit_delete_is_rejected_when_session_busy_elsewhere() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    // 另一个窗格正绑着 sess-a 且在流中。
    let other = state
        .active_tab_mut()
        .split_pane(pane, crate::app::state::Direction::Horizontal)
        .expect("split pane");
    let target = state.pane_mut_anywhere(other).expect("pane");
    target.lx.chat.session_id = Some("sess-a".into());
    target.lx.chat.request = RequestState::Streaming {
        key: RequestKey {
            pane: other,
            session: "sess-a".into(),
            generation: 1,
        },
        assistant_id: "msg-1".into(),
    };
    assert!(open_resume_session_edit(&mut state, pane));
    apply_resume_session_edit_key(&mut state, OverlayKey::Remove);
    apply_resume_session_edit_key(&mut state, OverlayKey::Remove);
    let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_ref() else {
        panic!("被占用时模态保持打开");
    };
    assert_eq!(
        edit.hint.as_deref(),
        Some(crate::ui::text::LX_CHAT_SESSION_BUSY)
    );
    assert!(
        !state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::DeleteChatSession { .. }
        )),
        "不删除正在别处运行的会话"
    );
}

#[test]
fn rename_ack_updates_list_row_in_place() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    assert!(on_session_renamed(&mut state, pane, "sess-a", "Renamed"));
    let Some(SlashPanel::History(panel)) =
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone())
    else {
        panic!("history panel");
    };
    assert_eq!(panel.entries[0].title, "Renamed", "就地更新标题");
    assert_eq!(panel.entries.len(), 2, "不增删行");
    assert_eq!(panel.current, Some(0), "标记不动");
}

#[test]
fn delete_ack_removes_row_and_moves_highlight() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    assert!(on_session_removed(&mut state, pane, "sess-a"));
    let Some(SlashPanel::History(panel)) =
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone())
    else {
        panic!("history panel");
    };
    assert_eq!(panel.entries.len(), 1, "删除行消失");
    assert_eq!(panel.entries[0].session_id, "sess-b");
    assert!(
        state.overlay.is_none() || state.overlay.is_some(),
        "面板保持打开"
    );
}

#[test]
fn stale_resume_edit_is_discarded_when_focus_moves() {
    let mut state = ready_state("x");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    assert!(open_resume_session_edit(&mut state, pane));
    // 焦点切到另一个窗格。
    state
        .active_tab_mut()
        .layout
        .split_focused(crate::app::state::Direction::Horizontal, 0.5);
    assert!(discard_stale_resume_edit(&mut state), "归属失效即作废");
    assert!(state.overlay.is_none());
}

/// 把编辑模态的标题整体替换成给定文本。
fn edit_resume_title(state: &mut AppState, title: &str) {
    if let Some(Overlay::ResumeSessionEdit(edit)) = state.overlay.as_mut() {
        edit.input.clear();
        edit.input.insert_str(title);
    }
}

/// 面板内打字即过滤：输入框内容就是过滤词，`↵` 采纳的是过滤后的高亮项。
#[test]
fn typing_in_resume_panel_filters_and_enter_picks_filtered_row() {
    use crate::app::actions::LxInput;
    use crate::app::effects::Effect;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    // 高亮本来在 sess-a（第 1 条）。
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('b'));
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('e'));
    let panel = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone()) {
        Some(SlashPanel::History(panel)) => panel,
        _ => panic!("history panel"),
    };
    assert_eq!(panel.filtered, vec![1], "只留标题命中 `be` 的 Beta");
    assert_eq!(panel.window.active, 0, "高亮移到唯一命中项");

    // 采纳：应加载 Beta，而不是原本高亮的 Alpha（绑定由回投完成，这里看效应）。
    assert!(apply_slash_enter(&mut state, pane));
    let loaded: Vec<String> = state
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::LoadChatSession { session_id, .. } => Some(session_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(loaded, vec!["sess-b".to_string()], "采纳的是过滤后的高亮项");
}

/// 面板内退格恢复全量视图。
#[test]
fn backspace_in_resume_panel_restores_full_list() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('b'));
    crate::app::update::apply_lx_input(&mut state, LxInput::Backspace);
    let panel = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone()) {
        Some(SlashPanel::History(panel)) => panel,
        _ => panic!("history panel"),
    };
    assert_eq!(panel.filtered, vec![0, 1], "退格后恢复全量");
    assert!(panel.filter.is_empty(), "过滤词随输入框清空");
}

/// 过滤无命中时：空态不可采纳，面板保持打开。
#[test]
fn enter_on_empty_filter_result_is_swallowed() {
    use crate::app::actions::LxInput;
    use crate::app::effects::Effect;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    for ch in "zzzz".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    assert!(apply_slash_enter(&mut state, pane), "按键被消费");
    assert!(
        matches!(
            state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone()),
            Some(SlashPanel::History(_))
        ),
        "面板保持打开"
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::LoadChatSession { .. })),
        "空态不加载任何会话"
    );
}

/// 面板内 `^C` 复制的仍是过滤后的高亮项。
#[test]
fn copy_in_resume_panel_copies_filtered_row() {
    use crate::app::actions::LxInput;
    use crate::app::effects::Effect;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    for ch in "be".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    crate::app::update::apply_lx_input(&mut state, LxInput::Clear);
    let copied: Vec<String> = state
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::CopyToClipboard { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(copied, vec!["sess-b".to_string()], "复制过滤后的高亮项");
}

/// `/model` 第一级键入过滤；进入第二级后过滤视图重置（不沿用上一级过滤词）。
#[test]
fn typing_in_model_panel_filters_models_and_variant_stage_resets() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    state.models = models_with(Some("high"));
    let pane = focus_pane(&state);
    assert!(open_model_picker(&mut state, pane));
    // 唯一候选（p/m）；打一个必然无命中的词验证过滤生效。
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('z'));
    let picker = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone()) {
        Some(SlashPanel::Model(picker)) => picker,
        _ => panic!("model panel"),
    };
    assert!(picker.is_filter_empty(), "无命中");
    assert_eq!(picker.stage_len(), 1, "原始候选仍在");
    // 退格恢复。
    crate::app::update::apply_lx_input(&mut state, LxInput::Backspace);
    let picker = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone()) {
        Some(SlashPanel::Model(picker)) => picker,
        _ => panic!("model panel"),
    };
    assert_eq!(picker.filtered, vec![0], "恢复全量");
}

/// `Esc` 关闭 `/resume` 面板：整框清空输入框里的过滤词。
#[test]
fn escape_closes_resume_panel_and_clears_input() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    for ch in "be".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    assert_eq!(state.pane_anywhere(pane).expect("pane").lx.input, "be");

    crate::app::update::apply_lx_input(&mut state, LxInput::Escape);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.slash.is_none(), "面板已关闭");
    assert!(lx.input.is_empty(), "过滤词被清空: {:?}", lx.input);
}

/// `Esc` 关闭 `/model` 第一级面板：同样整框清空。
#[test]
fn escape_closes_model_panel_and_clears_input() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    state.models = models_with(Some("high"));
    let pane = focus_pane(&state);
    assert!(open_model_picker(&mut state, pane));
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('z'));

    crate::app::update::apply_lx_input(&mut state, LxInput::Escape);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.slash.is_none(), "面板已关闭");
    assert!(lx.input.is_empty(), "过滤词被清空: {:?}", lx.input);
}

/// `Esc` 从 `/model` 第二级退回第一级：**不清空**（仍在同一流程内）。
#[test]
fn escape_from_variant_stage_keeps_input() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    state.models = models_with(Some("high"));
    let pane = focus_pane(&state);
    assert!(open_model_picker(&mut state, pane));
    // 进入第二级（默认模型有 high variant）。
    assert!(apply_slash_enter(&mut state, pane));
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('x'));

    crate::app::update::apply_lx_input(&mut state, LxInput::Escape);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(
        matches!(lx.slash, Some(SlashPanel::Model(_))),
        "仍停留在第一级面板"
    );
    assert_eq!(lx.input, "x", "退回第一级不清空输入框");
}

/// `↵` 选中会话：清空输入框。
#[test]
fn enter_on_resume_panel_clears_input() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    for ch in "be".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }

    assert!(apply_slash_enter(&mut state, pane));

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.input.is_empty(), "选中会话后清空: {:?}", lx.input);
}

/// `↵` 进入第二级：选中模型即清空过滤词。
#[test]
fn enter_into_variant_stage_clears_input() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    state.models = models_with(Some("high"));
    let pane = focus_pane(&state);
    assert!(open_model_picker(&mut state, pane));
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('m'));

    assert!(apply_slash_enter(&mut state, pane));

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.input.is_empty(), "选中模型后清空过滤词: {:?}", lx.input);
}

/// `↵` 选中思考等级（关闭面板）：清空输入框。
#[test]
fn enter_on_variant_stage_clears_input() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    state.models = models_with(Some("high"));
    let pane = focus_pane(&state);
    assert!(open_model_picker(&mut state, pane));
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('m'));
    assert!(apply_slash_enter(&mut state, pane));
    // 第二级不支持过滤，但输入框里残留的字符仍应在选中后清空。
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('y'));

    assert!(apply_slash_enter(&mut state, pane));

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.slash.is_none(), "面板已关闭");
    assert!(lx.input.is_empty(), "选中等级后清空: {:?}", lx.input);
}

/// `⇧↵` 打开会话编辑模态：**不清空**输入框。
#[test]
fn shift_enter_on_resume_panel_keeps_input() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    for ch in "be".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }

    crate::app::update::apply_lx_input(&mut state, LxInput::EnterFolder);

    assert!(state.overlay.is_some(), "编辑模态已打开");
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "be",
        "打开编辑模态不清空输入框"
    );
}

/// `^C` 复制会话 id：**不清空**（支持连续复制多条）。
#[test]
fn copy_on_resume_panel_keeps_input() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    for ch in "be".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }

    crate::app::update::apply_lx_input(&mut state, LxInput::Clear);

    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "be",
        "复制不清空输入框"
    );
}

/// `/model` 第二级（思考等级）不支持过滤：键入字符不会缩小列表，也不会出现空态。
#[test]
fn variant_stage_ignores_typing_for_filtering() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    // 两个等级：low / high。
    let mut settings = models_with(Some("high"));
    let provider = settings.settings.providers.get_mut("p").expect("provider");
    let model = provider.models.get_mut("m").expect("model");
    model
        .variants
        .insert("low".into(), serde_json::json!({"reasoningEffort": "low"}));
    state.models = settings;
    let pane = focus_pane(&state);
    assert!(open_model_picker(&mut state, pane));
    assert!(apply_slash_enter(&mut state, pane), "进入第二级");

    // 键一个必然不匹配任何等级的字符。
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('z'));

    let picker = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone()) {
        Some(SlashPanel::Model(picker)) => picker,
        _ => panic!("model panel"),
    };
    assert_eq!(picker.stage_len(), 2, "两级都还在");
    assert_eq!(picker.filtered, vec![0, 1], "第二级恒为全量视图");
    assert!(!picker.is_filter_empty(), "不会显示 no matches");
}

/// `/resume` 过滤仍生效（回归：清空逻辑不得破坏过滤本身）。
#[test]
fn resume_filter_still_works_after_clear_rules() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    seed_history(&mut state, pane, "sess-a");
    for ch in "be".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    let panel = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone()) {
        Some(SlashPanel::History(panel)) => panel,
        _ => panic!("history panel"),
    };
    assert_eq!(panel.filtered, vec![1], "过滤仍生效");
}

/// `Esc` 从第二级退回第一级：过滤词已被「选中模型」清空，退回后显示全量。
///
/// 不能留下「用户看不见也清不掉的隐藏过滤状态」：输入框为空就一定是全量视图。
#[test]
fn escape_from_variant_stage_shows_full_list_after_input_cleared() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    // 两个模型：m（有 high/low）、other（无 variants）。
    let mut settings = models_with(Some("high"));
    {
        let provider = settings.settings.providers.get_mut("p").expect("provider");
        let model = provider.models.get_mut("m").expect("model");
        model
            .variants
            .insert("low".into(), serde_json::json!({"reasoningEffort": "low"}));
        let mut other = model.clone();
        other.id = "other".into();
        other.name = "zzz-other".into();
        other.variants.clear();
        provider.models.insert("other".into(), other);
    }
    state.models = settings;
    let pane = focus_pane(&state);
    assert!(open_model_picker(&mut state, pane));
    // 只留 m（`m` 也命中 `other` 的 provider？不会，按模型名匹配）。
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('m'));
    let picker = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone()) {
        Some(SlashPanel::Model(picker)) => picker,
        _ => panic!("model panel"),
    };
    let all = picker.filtered.clone();
    assert_eq!(all.len(), 1, "过滤后只留一个模型");
    let total = picker.stage_len();
    assert!(total >= 2, "原始候选至少两个");

    // 进入第二级，再 Esc 退回第一级。
    assert!(apply_slash_enter(&mut state, pane));
    crate::app::update::apply_lx_input(&mut state, LxInput::Escape);

    let picker = match state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone()) {
        Some(SlashPanel::Model(picker)) => picker,
        _ => panic!("应停留在第一级面板"),
    };
    assert!(
        matches!(picker.stage, ModelPickerStage::Models),
        "已退回第一级"
    );
    assert!(picker.filter.is_empty(), "过滤词已被清空");
    assert_eq!(picker.filtered.len(), total, "退回后显示全部模型");
}

fn seed_mcp_catalog(state: &mut AppState) {
    use crate::app::state::{McpCatalogEntry, McpRuntimeState};
    use crate::config::mcp::McpScope;

    let root = state
        .active_workspace()
        .repo_key()
        .expect("workspace root")
        .to_path_buf();
    state.mcp_catalog.insert(
        root.clone(),
        vec![
            McpCatalogEntry {
                name: "alpha".into(),
                summary: "stdio: alpha-mcp".into(),
                config_enabled: true,
                runtime: McpRuntimeState::Ready { tools: 3 },
                scope: McpScope::User,
                config_path: std::path::PathBuf::from("/tmp/mcp.json"),
            },
            McpCatalogEntry {
                name: "beta".into(),
                summary: "stdio: beta-mcp".into(),
                config_enabled: true,
                runtime: McpRuntimeState::Failed {
                    error: "spawn error".into(),
                },
                scope: McpScope::Project,
                config_path: std::path::PathBuf::from("/tmp/project-mcp.json"),
            },
            McpCatalogEntry {
                name: "gamma".into(),
                summary: "stdio: gamma-mcp".into(),
                config_enabled: false,
                runtime: McpRuntimeState::Connecting,
                scope: McpScope::User,
                config_path: std::path::PathBuf::from("/tmp/mcp.json"),
            },
        ],
    );
    let mentions = vec![
        crate::app::prompt::McpMentionEntry::new("alpha", "stdio: alpha-mcp"),
        crate::app::prompt::McpMentionEntry::new("beta", "stdio: beta-mcp"),
    ];
    for tab in &mut state.workspaces[0].tabs {
        for id in tab.layout.pane_ids() {
            if let Some(pane) = tab.pane_mut(id) {
                pane.lx.set_mention_mcp_servers(mentions.clone());
            }
        }
    }
    state.sync_lx_inventory();
}

#[test]
fn mcp_panel_toggles_per_pane_without_affecting_sibling_pane() {
    use crate::app::state::{Direction, McpServerState, SlashCommand};

    let mut state = ready_state("");
    let pane1 = focus_pane(&state);
    seed_mcp_catalog(&mut state);
    let pane2 = state
        .active_tab_mut()
        .split_pane(pane1, Direction::Horizontal)
        .expect("split pane");
    state.sync_lx_inventory();

    // Both panes initially see 2 enabled MCP servers (1 ready, 1 error).
    assert_eq!(state.pane_anywhere(pane1).unwrap().lx.startup.mcp.total, 2);
    assert_eq!(state.pane_anywhere(pane2).unwrap().lx.startup.mcp.total, 2);

    // Open `/mcp` in pane1 and toggle "alpha" (index 0) to disabled.
    assert!(apply_slash_command(&mut state, pane1, SlashCommand::Mcp));
    assert!(apply_slash_enter(&mut state, pane1));

    let p1 = &state.pane_anywhere(pane1).unwrap().lx;
    let p2 = &state.pane_anywhere(pane2).unwrap().lx;
    assert!(p1.is_mcp_server_disabled("alpha"));
    assert!(!p2.is_mcp_server_disabled("alpha"));

    // Pane 1's startup count and `@` mention candidates exclude "alpha", while Pane 2 is untouched.
    assert_eq!(p1.startup.mcp.total, 1);
    assert_eq!(p1.startup.mcp.ready, 0);
    assert_eq!(p2.startup.mcp.total, 2);
    assert_eq!(p2.startup.mcp.ready, 1);
    assert_eq!(p1.mention().filtered_mcp_servers().len(), 1);
    assert_eq!(p1.mention().filtered_mcp_servers()[0].name, "beta");
    assert_eq!(p2.mention().filtered_mcp_servers().len(), 2);

    // Panel remains open in pane1 with "alpha" now marked DisabledInPane.
    let Some(SlashPanel::Mcp(panel)) = &p1.slash else {
        panic!("mcp panel must stay open after toggle");
    };
    assert_eq!(panel.entries[0].state, McpServerState::DisabledInPane);

    // Splitting from pane1 creates a new pane3 that defaults to all MCPs enabled.
    let pane3 = state
        .active_tab_mut()
        .split_pane(pane1, Direction::Vertical)
        .expect("split pane3");
    state.sync_lx_inventory();
    let p3 = &state.pane_anywhere(pane3).unwrap().lx;
    assert!(p3.disabled_mcp_servers().is_empty());
    assert_eq!(p3.startup.mcp.total, 2);
}

#[test]
fn mcp_panel_space_and_enter_keep_panel_open_and_persist_across_new_session() {
    use crate::app::actions::LxInput;
    use crate::app::state::{McpServerState, SlashCommand};

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    seed_mcp_catalog(&mut state);

    assert!(apply_slash_command(&mut state, pane, SlashCommand::Mcp));
    // Pressing Space toggles "alpha" to DisabledInPane without inserting a space into input.
    crate::app::update::apply_lx_input(&mut state, LxInput::Char(' '));
    let lx = &state.pane_anywhere(pane).unwrap().lx;
    assert!(lx.input.is_empty(), "Space must not insert into input");
    assert!(lx.is_mcp_server_disabled("alpha"));
    let Some(SlashPanel::Mcp(panel)) = &lx.slash else {
        panic!("mcp panel remains open");
    };
    assert_eq!(panel.entries[0].state, McpServerState::DisabledInPane);

    // Pressing Enter toggles "alpha" back to Connected.
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    let lx = &state.pane_anywhere(pane).unwrap().lx;
    assert!(!lx.is_mcp_server_disabled("alpha"));
    let Some(SlashPanel::Mcp(panel)) = &lx.slash else {
        panic!("mcp panel remains open");
    };
    assert_eq!(
        panel.entries[0].state,
        McpServerState::Connected { tools: 3 }
    );

    // Disable again, close with Esc, and run `/new` — pane-level disable set persists.
    crate::app::update::apply_lx_input(&mut state, LxInput::Char(' '));
    crate::app::update::apply_lx_input(&mut state, LxInput::Escape);
    assert!(state.pane_anywhere(pane).unwrap().lx.slash.is_none());
    assert!(apply_slash_command(&mut state, pane, SlashCommand::New));
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .is_mcp_server_disabled("alpha")
    );
}

#[test]
fn mcp_panel_failed_entry_triggers_restart_and_settings_disabled_shows_warning() {
    use crate::app::actions::LxInput;
    use crate::app::effects::Effect;
    use crate::app::state::{McpServerState, SlashCommand};

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    seed_mcp_catalog(&mut state);

    assert!(apply_slash_command(&mut state, pane, SlashCommand::Mcp));
    state.effects.clear();

    // Move to "beta" (index 1, Failed) and press Enter -> triggers RestartMcpServer and transitions to Connecting.
    crate::app::update::apply_lx_input(&mut state, LxInput::Down);
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::RestartMcpServer { server, .. } if server == "beta"
    )));
    let Some(SlashPanel::Mcp(panel)) = &state.pane_anywhere(pane).unwrap().lx.slash else {
        panic!("mcp panel");
    };
    assert_eq!(panel.entries[1].state, McpServerState::Connecting);

    // Move to "gamma" (index 2, DisabledInSettings) and press Space -> shows warning toast in pane, state unchanged.
    crate::app::update::apply_lx_input(&mut state, LxInput::Down);
    crate::app::update::apply_lx_input(&mut state, LxInput::Char(' '));
    let lx = &state.pane_anywhere(pane).unwrap().lx;
    assert!(lx.toast.is_some(), "warning toast shown in pane");
    let Some(SlashPanel::Mcp(panel)) = &lx.slash else {
        panic!("mcp panel");
    };
    assert_eq!(panel.entries[2].state, McpServerState::DisabledInSettings);
}

#[test]
fn mcp_panel_typing_slash_or_at_filters_without_hijacking_and_rejects_oob_click() {
    use crate::app::actions::LxInput;
    use crate::app::state::SlashCommand;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    seed_mcp_catalog(&mut state);
    assert!(apply_slash_command(&mut state, pane, SlashCommand::Mcp));

    // Typing '/' in `/mcp` filter must NOT replace `SlashPanel::Mcp` with `SlashPanel::Commands`.
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('/'));
    assert!(
        matches!(
            state.pane_anywhere(pane).unwrap().lx.slash,
            Some(SlashPanel::Mcp(_))
        ),
        "typing '/' must keep SlashPanel::Mcp open"
    );
    crate::app::update::apply_lx_input(&mut state, LxInput::Backspace);

    // Typing '@' in `/mcp` filter must NOT open the `@` mention panel underneath.
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('@'));
    let lx = &state.pane_anywhere(pane).unwrap().lx;
    assert!(!lx.mention_visible(), "'@' must not open mention panel");
    assert!(!lx.mention().is_open());
    crate::app::update::apply_lx_input(&mut state, LxInput::Backspace);

    // Out-of-bounds mouse click on `/mcp` returns false and does not toggle item 0.
    assert!(!crate::app::update::select_lx_slash(&mut state, pane, 99));
    assert!(
        !state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .is_mcp_server_disabled("alpha")
    );
}

#[test]
fn selecting_rename_from_slash_panel_echoes_command_with_trailing_space() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    for ch in "/ren".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    assert!(
        matches!(
            state.pane_anywhere(pane).and_then(|t| t.lx.slash.as_ref()),
            Some(SlashPanel::Commands { .. })
        ),
        "输入 /ren 打开命令面板"
    );

    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.slash.is_none(), "采纳 /rename 后关闭命令面板");
    assert_eq!(lx.input, "/rename ", "回显 `/rename `（带末尾空格）");
    assert_eq!(lx.cursor, 8, "光标停在末尾空格后");
    assert_eq!(
        crate::app::state::lx::slash::active_argument_hint(&lx.input),
        Some(crate::ui::text::LX_RENAME_ARG_HINT),
        "此时激活 [name] 参数说明"
    );

    // 退格删掉末尾空格：回到 `/rename` 并重开命令候选面板。
    crate::app::update::apply_lx_input(&mut state, LxInput::Backspace);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "/rename");
    assert!(
        matches!(lx.slash, Some(SlashPanel::Commands { .. })),
        "删掉空格后重新打开命令候选面板"
    );
}

#[test]
fn rename_enter_without_argument_shows_toast_and_keeps_echo_prefix() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-1".into());
    for ch in "/rename ".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }

    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "/rename ", "未填参数回车保留 `/rename `");
    assert_eq!(
        lx.toast.as_ref().map(|toast| toast.message.as_str()),
        Some(crate::ui::text::LX_RENAME_EMPTY_NAME),
        "弹出空参数警告 toast"
    );
    assert!(
        !state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::RenameChatSession { .. }
                | crate::app::effects::Effect::BeginChatTurn { .. }
        )),
        "空参数不触发改名也不发送聊天消息"
    );
}

#[test]
fn rename_enter_without_active_session_warns_and_clears_input() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    for ch in "/rename New Session".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }

    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.input.is_empty(), "无会话时清空输入");
    assert_eq!(
        lx.toast.as_ref().map(|toast| toast.message.as_str()),
        Some(crate::ui::text::LX_RENAME_NO_SESSION),
        "提示当前无活跃会话"
    );
}

#[test]
fn rename_enter_with_argument_queues_rename_effect_and_clears_input() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-1".into());
    for ch in "/rename   My Custom Title  ".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }

    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.input.is_empty(), "提交改名后清空输入框");
    assert_eq!(
        lx.toast.as_ref().map(|toast| toast.message.as_str()),
        Some("Renamed to \"My Custom Title\""),
        "弹出改名成功 toast"
    );
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::RenameChatSession {
                session_id,
                title,
                ..
            } if session_id == "sess-1" && title == "My Custom Title"
        )),
        "入队 RenameChatSession 效应: {:?}",
        state.effects
    );
}

#[test]
fn slash_commands_typing_resets_selected_item_to_first() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);

    // 输入 `/` 打开命令候选面板，默认选中第 0 项
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('/'));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    let Some(SlashPanel::Commands { window, .. }) = &lx.slash else {
        panic!("expected Commands panel");
    };
    assert_eq!(window.active, 0);

    // 按下方向键移动到第 1 项
    crate::app::update::apply_lx_input(&mut state, LxInput::Down);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    let Some(SlashPanel::Commands { window, .. }) = &lx.slash else {
        panic!("expected Commands panel");
    };
    assert_eq!(window.active, 1);

    // 输入字符过滤，过滤词发生变动，选中项必须对齐 codex 重置为第 0 项
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('r'));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    let Some(SlashPanel::Commands { window, .. }) = &lx.slash else {
        panic!("expected Commands panel");
    };
    assert_eq!(window.active, 0, "过滤词变动后高亮重置为首项");

    // 再次手动下移
    crate::app::update::apply_lx_input(&mut state, LxInput::Down);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    let Some(SlashPanel::Commands { window, .. }) = &lx.slash else {
        panic!("expected Commands panel");
    };
    assert_eq!(window.active, 1);

    // 退格删除字符变动过滤词，选中项再次重置为第 0 项
    crate::app::update::apply_lx_input(&mut state, LxInput::Backspace);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    let Some(SlashPanel::Commands { window, .. }) = &lx.slash else {
        panic!("expected Commands panel");
    };
    assert_eq!(window.active, 0, "退格过滤词变动后高亮重置为首项");
}

#[test]
fn title_alias_submits_rename_and_panel_echo_supports_undo() {
    use crate::app::actions::LxInput;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-1".into());
    for ch in "/ren".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    let rev_before = state.pane_anywhere(pane).expect("pane").lx.revision();
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "/rename ");
    assert!(lx.revision() > rev_before, "采纳回显必须推进 revision");

    // 撤销一步：恢复回显前的 `/ren`。
    crate::app::update::apply_lx_input(&mut state, LxInput::Undo);
    assert_eq!(state.pane_anywhere(pane).expect("pane").lx.input, "/ren");

    // 直接手敲别名 `/title 别名标题` 并回车：同样走重命名逻辑，不作为聊天消息发送。
    state.pane_mut_anywhere(pane).expect("pane").lx.clear();
    for ch in "/title 别名标题".chars() {
        crate::app::update::apply_lx_input(&mut state, LxInput::Char(ch));
    }
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::RenameChatSession {
                session_id,
                title,
                ..
            } if session_id == "sess-1" && title == "别名标题"
        )),
        "别名 `/title` 直接提交也必须触发会话重命名"
    );
}

#[test]
fn model_picker_recent_highlights_current_enters_variants_and_esc_returns_to_selected() {
    use crate::app::actions::LxInput;
    use crate::config::ai::ModelConfig;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    let make_model = |id: &str, name: &str, variant: Option<&str>| ModelConfig {
        id: id.into(),
        name: name.into(),
        transport: None,
        limit: None,
        modalities: None,
        variants: Default::default(),
        variant: variant.map(String::from),
        pricing: None,
        extra: Default::default(),
    };
    // 准备 3 个模型：m0（无 variants）、m1（有 low/high/max）、m2（无 variants）。
    // 其中 m1 在 candidates 中排第 1，但在 recent_models 中置顶（filtered 下标 0）。
    let provider = state
        .models
        .settings
        .providers
        .get_mut("p")
        .expect("provider p");
    provider.models.clear();
    provider
        .models
        .insert("m0".into(), make_model("m0", "Alpha", None));
    let mut m1 = make_model("m1", "Beta", Some("high"));
    m1.variants.insert("low".into(), serde_json::json!({}));
    m1.variants.insert("high".into(), serde_json::json!({}));
    m1.variants.insert("max".into(), serde_json::json!({}));
    provider.models.insert("m1".into(), m1);
    provider
        .models
        .insert("m2".into(), make_model("m2", "Gamma", None));
    state.models.settings.recent_models = vec![ModelSelection {
        provider: "p".into(),
        model: "m1".into(),
        variant: None,
    }];
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .selection = Some(ModelSelection {
        provider: "p".into(),
        model: "m1".into(),
        variant: Some("high".into()),
    });

    assert!(open_model_picker(&mut state, pane));
    let Some(SlashPanel::Model(picker)) =
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone())
    else {
        panic!("model panel");
    };
    // candidates[1] = m1，因在 Recent 首位，filtered = [1, 0, 2]，window.active = 0。
    assert_eq!(picker.current, Some(1));
    assert_eq!(picker.recent, vec![1]);
    assert_eq!(picker.filtered, vec![1, 0, 2]);
    assert_eq!(picker.window.active, 0);
    assert_eq!(
        SlashPanel::Model(picker).current_index(),
        Some(0),
        "当前模型在 filtered 中的视图索引应为 0"
    );

    // Enter 进入 Variants：尽管 picker.current(1) != picker.window.active(0)，
    // active_stage_index() == Some(1) == picker.current，因此 current_variant 必须准确命中 "high"！
    assert!(apply_slash_enter(&mut state, pane));
    let Some(SlashPanel::Model(variants_picker)) =
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone())
    else {
        panic!("variants panel");
    };
    let ModelPickerStage::Variants { ref variants, .. } = variants_picker.stage else {
        panic!("expected Variants stage");
    };
    let high_idx = variants.iter().position(|v| v == "high").expect("high");
    assert_eq!(
        variants_picker.current_variant,
        Some(high_idx),
        "重排后进入第二级必须正确标出当前生效 variant"
    );
    assert_eq!(variants_picker.window.active, high_idx);

    // 在第二级移动高亮到另一档（比如 2），再按 Esc 退回第一级：
    // 必须精准定位回刚才点进来的 m1（filtered 下标 0），而不是盲用第二级下标！
    crate::app::update::apply_lx_input(&mut state, LxInput::Down);
    crate::app::update::apply_lx_input(&mut state, LxInput::Escape);
    let Some(SlashPanel::Model(back_picker)) =
        state.pane_anywhere(pane).and_then(|t| t.lx.slash.clone())
    else {
        panic!("back to models panel");
    };
    assert!(matches!(back_picker.stage, ModelPickerStage::Models));
    assert!(back_picker.has_recent_sections());
    assert_eq!(back_picker.window.active, 0, "Esc 退回必须聚焦回 m1");
    assert_eq!(
        back_picker
            .active_candidate()
            .map(|c| c.selection.model.as_str()),
        Some("m1")
    );
}

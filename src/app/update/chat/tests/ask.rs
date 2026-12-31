//! `ask` 面板的输入与提交：键位表、鼠标语义、`Esc` 双击、计时补偿与草稿不变量。
//!
//! 全部走 `apply_lx_input`（生产路由），不直接调内部函数：这里要锁住的正是
//! 「ask 分支排在后台任务页之后、rewind 之前」这条路由。

use super::*;
use crate::app::actions::LxInput;
use crate::app::state::{AskHit, AskState, AskWheelZone};
use crate::chat::tools::ask::{AskOption, AskQuestion};

fn question(id: &str, multi_select: bool, labels: &[&str]) -> AskQuestion {
    AskQuestion {
        id: id.into(),
        header: id.into(),
        question: format!("{id}?"),
        multi_select,
        options: labels
            .iter()
            .map(|label| AskOption {
                label: (*label).into(),
                description: format!("{label} 的说明"),
                preview: None,
            })
            .collect(),
    }
}

fn key_for(pane: PaneId) -> RequestKey {
    RequestKey {
        pane,
        session: "sess-ask".into(),
        generation: 1,
    }
}

/// 流中窗格 + 挂起面板；返回（状态，窗格，key）。
fn asking(questions: Vec<AskQuestion>) -> (AppState, PaneId, RequestKey) {
    let mut state = ready_state("草稿 abc");
    let pane = focus_pane(&state);
    let key = key_for(pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(key.session.clone());
        target.lx.chat.request = RequestState::Streaming {
            key: key.clone(),
            assistant_id: "a1".into(),
        };
        target.lx.ask = Some(AskState::new(key.clone(), "call-1".into(), questions));
        target.lx.cursor = target.lx.input.len();
    }
    (state, pane, key)
}

fn panel(state: &AppState, pane: PaneId) -> &AskState {
    state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.ask.as_ref())
        .expect("面板挂起")
}

fn ask_present(state: &AppState, pane: PaneId) -> bool {
    state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.ask.is_some())
}

fn toast_message(state: &AppState, pane: PaneId) -> Option<String> {
    state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.toast.as_ref())
        .map(|toast| toast.message.clone())
}

fn answer_effect(state: &AppState) -> Option<crate::chat::tools::AskAnswers> {
    answer_submission(state).map(|submission| submission.answers)
}

fn answer_submission(state: &AppState) -> Option<crate::chat::tools::AskSubmission> {
    state.effects.iter().find_map(|effect| match effect {
        crate::app::effects::Effect::AnswerAsk { submission, .. } => Some(submission.clone()),
        _ => None,
    })
}

/// 一次性按下若干键（走真实路由）。
fn press(state: &mut AppState, command: LxInput) -> bool {
    let before = state.pane_anywhere(focus_pane(state)).is_some();
    assert!(before, "窗格存在");
    let pane = focus_pane(state);
    let previous = snapshot(state, pane);
    crate::app::update::apply_lx_input(state, command);
    snapshot(state, pane) != previous
}

/// 面板 + 草稿的可比较快照。
fn snapshot(state: &AppState, pane: PaneId) -> String {
    let target = state.pane_anywhere(pane).expect("pane");
    let ask = target.lx.ask.as_ref();
    format!(
        "input={:?} cursor={} rev={} ask={:?} editing={:?} current={:?} highlight={:?} selected={:?} custom_on={:?}",
        target.lx.input,
        target.lx.cursor,
        target.lx.revision(),
        ask.map(|ask| ask.call_id.clone()),
        ask.map(|ask| ask.editing),
        ask.map(|ask| ask.current),
        ask.map(|ask| ask.highlight.clone()),
        ask.map(|ask| ask.selected.clone()),
        ask.map(|ask| ask.custom_on.clone()),
    )
}

// ===== 列表态键位（design §4.3.3）=====

#[test]
fn list_navigation_honors_arrows_and_swallows_other_keys() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A", "B"])]);
    press(&mut state, LxInput::Down);
    assert_eq!(panel(&state, pane).highlight[0], 1);
    press(&mut state, LxInput::Up);
    assert_eq!(panel(&state, pane).highlight[0], 0);
    // `↑` 从首行绕到末行（对齐 opencode 的循环高亮）。
    press(&mut state, LxInput::Up);
    assert_eq!(
        panel(&state, pane).highlight[0],
        panel(&state, pane).row_count() - 1
    );
    // 回到普通选项行：未绑定的字符键一律吞掉，不动高亮、也不漏进草稿。
    press(&mut state, LxInput::Down);
    assert_eq!(panel(&state, pane).highlight[0], 0);
    for command in [LxInput::Char('j'), LxInput::Char('k')] {
        assert!(!press(&mut state, command), "按键必须被吞掉");
    }
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "草稿 abc",
        "草稿不变量"
    );
}

#[test]
fn space_toggles_selection_and_opens_the_inline_editor() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A", "B"])]);
    press(&mut state, LxInput::Char(' '));
    assert_eq!(panel(&state, pane).selected[0], vec![0]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Char(' '));
    assert_eq!(panel(&state, pane).selected[0], vec![1], "单选只保留一个");
    // 「其他」行：Space 进入原地编辑态（不提交）。
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Char(' '));
    assert!(panel(&state, pane).editing);
    assert_eq!(
        panel(&state, pane).highlight[0],
        panel(&state, pane).other_row()
    );
}

#[test]
fn single_question_single_select_enter_submits_immediately() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A", "B"])]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    assert!(!ask_present(&state, pane), "单题单选：回车选中后直接提交");
    assert_eq!(
        answer_effect(&state).and_then(|answers| answers.get("q").cloned()),
        Some(vec!["B".to_string()])
    );
}

#[test]
fn multi_question_single_select_advances_then_enters_the_submit_tab() {
    let (mut state, pane, _key) = asking(vec![
        question("a", false, &["A"]),
        question("b", false, &["B"]),
    ]);
    // 第 1 题：回车选中并自动前进。
    press(&mut state, LxInput::Enter);
    assert_eq!(panel(&state, pane).current, 1);
    assert_eq!(panel(&state, pane).answers_at(0), vec!["A".to_string()]);
    // 末题：回车选中并进入 Submit 汇总，不自动提交。
    press(&mut state, LxInput::Enter);
    assert!(ask_present(&state, pane), "必须进入 Submit 汇总再提交");
    let ask = panel(&state, pane);
    assert_eq!(ask.answers_at(1), vec!["B".to_string()]);
    assert!(ask.is_confirm());
    // 再回车才真正提交。
    press(&mut state, LxInput::Enter);
    assert!(!ask_present(&state, pane));
    let answers = answer_effect(&state).expect("AnswerAsk");
    assert_eq!(answers.get("a"), Some(&vec!["A".to_string()]));
    assert_eq!(answers.get("b"), Some(&vec!["B".to_string()]));
}

#[test]
fn tab_keys_cycle_between_questions_and_the_submit_tab() {
    let (mut state, pane, _key) = asking(vec![
        question("a", false, &["A"]),
        question("b", false, &["B"]),
    ]);
    press(&mut state, LxInput::Tab);
    assert_eq!(panel(&state, pane).current, 1);
    press(&mut state, LxInput::Tab);
    assert!(panel(&state, pane).is_confirm(), "Tab 前进到 Submit 汇总");
    press(&mut state, LxInput::Tab);
    assert_eq!(panel(&state, pane).current, 0, "汇总循环回第一题");
    assert!(!panel(&state, pane).is_confirm());
    // Shift+Tab（`PrevStep`）与 ← 反向循环。
    press(&mut state, LxInput::PrevStep);
    assert!(panel(&state, pane).is_confirm());
    press(&mut state, LxInput::Left);
    assert_eq!(panel(&state, pane).current, 1, "汇总后退落到末题");
    press(&mut state, LxInput::Right);
    assert!(panel(&state, pane).is_confirm());
}

#[test]
fn single_select_question_has_no_tab_cycling() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A", "B"])]);
    assert!(!press(&mut state, LxInput::Tab));
    assert!(!press(&mut state, LxInput::PrevStep));
    assert!(!panel(&state, pane).is_confirm());
}

#[test]
fn digit_shortcut_selects_and_confirms_a_single_select_answer() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A", "B"])]);
    press(&mut state, LxInput::Char('2'));
    assert!(!ask_present(&state, pane), "数字键选中后立即提交");
    assert_eq!(
        answer_effect(&state).and_then(|answers| answers.get("q").cloned()),
        Some(vec!["B".to_string()])
    );
}

#[test]
fn multi_select_enter_only_toggles_and_submit_tab_commits() {
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A", "B"])]);
    press(&mut state, LxInput::Enter);
    assert_eq!(panel(&state, pane).selected[0], vec![0]);
    assert!(ask_present(&state, pane), "多选回车绝不自动提交");
    // 切到 Submit tab 按回车提交。
    press(&mut state, LxInput::Tab);
    assert!(panel(&state, pane).is_confirm());
    press(&mut state, LxInput::Enter);
    assert!(!ask_present(&state, pane), "在 Submit tab 按回车提交");
    assert_eq!(
        answer_effect(&state).and_then(|answers| answers.get("q").cloned()),
        Some(vec!["A".to_string()])
    );
}

#[test]
fn submit_with_unanswered_questions_toasts_and_jumps_back() {
    let (mut state, pane, _key) = asking(vec![
        question("a", false, &["A"]),
        question("b", false, &["B"]),
    ]);
    // 直接跳到末题作答并进入 Submit 汇总：第 1 题仍未答。
    assert!(crate::app::update::apply_ask_click(
        &mut state,
        pane,
        AskHit::Tab(1)
    ));
    press(&mut state, LxInput::Enter);
    assert!(panel(&state, pane).is_confirm());
    press(&mut state, LxInput::Enter);
    assert!(ask_present(&state, pane), "未答完不得提交");
    assert_eq!(
        toast_message(&state, pane).as_deref(),
        Some(crate::ui::text::agent::ASK_TOAST_ANSWER_REQUIRED)
    );
    assert_eq!(panel(&state, pane).current, 0, "自动跳回首个未答题");
    assert!(!panel(&state, pane).is_confirm());
}

#[test]
fn enter_on_other_row_enters_edit_instead_of_submitting() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A"])]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    assert!(panel(&state, pane).editing);
    assert!(
        panel(&state, pane).answers_at(0).is_empty(),
        "进入编辑不等于提交"
    );
}

#[test]
fn space_in_confirm_tab_behaves_like_enter() {
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A"])]);
    press(&mut state, LxInput::Char(' '));
    press(&mut state, LxInput::Tab);
    assert!(panel(&state, pane).is_confirm());
    press(&mut state, LxInput::Char(' '));
    assert!(!ask_present(&state, pane), "Submit 汇总页 Space 等价回车");
}

#[test]
fn confirm_tab_arrows_move_focus_between_notes_and_submit_button() {
    use crate::app::state::ConfirmFocus;
    let (mut state, pane, _key) = asking(vec![
        question("a", false, &["A"]),
        question("b", false, &["B"]),
    ]);
    press(&mut state, LxInput::Tab);
    press(&mut state, LxInput::Tab);
    assert!(panel(&state, pane).is_confirm());
    assert_eq!(
        panel(&state, pane).confirm_focus,
        ConfirmFocus::SubmitButton,
        "默认聚焦底部 Submit 按钮"
    );
    press(&mut state, LxInput::Up);
    assert_eq!(panel(&state, pane).confirm_focus, ConfirmFocus::OverallNote);
    press(&mut state, LxInput::Up);
    assert_eq!(
        panel(&state, pane).confirm_focus,
        ConfirmFocus::QuestionNote(1)
    );
    press(&mut state, LxInput::Up);
    assert_eq!(
        panel(&state, pane).confirm_focus,
        ConfirmFocus::QuestionNote(0)
    );
    press(&mut state, LxInput::Down);
    assert_eq!(
        panel(&state, pane).confirm_focus,
        ConfirmFocus::QuestionNote(1)
    );
    press(&mut state, LxInput::Down);
    assert_eq!(panel(&state, pane).confirm_focus, ConfirmFocus::OverallNote);
    press(&mut state, LxInput::Down);
    assert_eq!(
        panel(&state, pane).confirm_focus,
        ConfirmFocus::SubmitButton
    );
}

#[test]
fn submit_tab_notes_and_overall_note_flow_into_answer_submission() {
    let (mut state, pane, _key) = asking(vec![
        question("a", false, &["A"]),
        question("b", true, &["B"]),
    ]);
    press(&mut state, LxInput::Enter);
    assert_eq!(panel(&state, pane).current, 1, "第 1 题选中后前进");
    press(&mut state, LxInput::Char(' '));
    press(&mut state, LxInput::Tab);
    assert!(panel(&state, pane).is_confirm());

    // Submit 默认焦点在按钮：Up 三次到第 1 题备注框；直接键入进入编辑态。
    for _ in 0..3 {
        press(&mut state, LxInput::Up);
    }
    for ch in "keep".chars() {
        press(&mut state, LxInput::Char(ch));
    }
    assert!(panel(&state, pane).editing);
    press(&mut state, LxInput::Enter);
    assert!(!panel(&state, pane).editing, "Enter 结束备注编辑且保留文本");

    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    for ch in "fix".chars() {
        press(&mut state, LxInput::Char(ch));
    }
    press(&mut state, LxInput::Enter);

    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    for ch in "ship".chars() {
        press(&mut state, LxInput::Char(ch));
    }
    press(&mut state, LxInput::Enter);

    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    assert!(!ask_present(&state, pane), "Enter 在 Submit 按钮上提交");
    let submission = answer_submission(&state).expect("AnswerAsk submission");
    assert_eq!(submission.answers.get("a"), Some(&vec!["A".to_string()]));
    assert_eq!(submission.answers.get("b"), Some(&vec!["B".to_string()]));
    assert_eq!(submission.notes.get("a").map(String::as_str), Some("keep"));
    assert_eq!(submission.notes.get("b").map(String::as_str), Some("fix"));
    assert_eq!(submission.overall_note.as_deref(), Some("ship"));
}

#[test]
fn page_keys_scroll_the_unified_list() {
    let mut q = question("q", false, &["A", "B"]);
    q.options[0].preview = Some("1\n2\n3\n4\n5\n6".into());
    let (mut state, pane, _key) = asking(vec![q]);
    // 事件循环每帧把几何落进状态；测试里手动落同一份窗口（内容 20 行 / 视口 5 行）。
    {
        let ask = state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.ask.as_mut())
            .expect("ask");
        ask.sync_list_window(0, 20, 5);
    }
    press(&mut state, LxInput::PageDown);
    assert_eq!(panel(&state, pane).viewport(), Some(5), "PageDown 前进一屏");
    assert_eq!(panel(&state, pane).highlight[0], 0, "翻页不动高亮");
    press(&mut state, LxInput::PageUp);
    assert_eq!(panel(&state, pane).viewport(), Some(0));
}

// ===== 编辑态（design §4.3.4）=====

#[test]
fn edit_mode_enter_commits_and_single_select_submits() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A"])]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    for ch in "自己写".chars() {
        press(&mut state, LxInput::Char(ch));
    }
    press(&mut state, LxInput::Enter);
    assert!(!ask_present(&state, pane), "单题单选：确认手写文本即提交");
    assert_eq!(
        answer_effect(&state).and_then(|answers| answers.get("q").cloned()),
        Some(vec!["自己写".to_string()])
    );
}

#[test]
fn edit_mode_enter_on_multi_select_only_commits_the_text() {
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A"])]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    for ch in "补充".chars() {
        press(&mut state, LxInput::Char(ch));
    }
    press(&mut state, LxInput::Enter);
    let ask = panel(&state, pane);
    assert!(!ask.editing, "Enter 退出编辑态");
    assert!(ask_present(&state, pane), "多选不自动提交");
    assert_eq!(ask.answers_at(0), vec!["补充".to_string()]);
}

#[test]
fn edit_mode_newline_and_escape_keep_the_text() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A"])]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    for ch in "ab".chars() {
        press(&mut state, LxInput::Char(ch));
    }
    press(&mut state, LxInput::EnterFolder);
    press(&mut state, LxInput::Char('c'));
    assert_eq!(panel(&state, pane).custom[0].text(), "ab\nc");
    // Esc 只退出编辑：文本保留，整轮不取消。
    press(&mut state, LxInput::Escape);
    assert!(!panel(&state, pane).editing);
    assert!(ask_present(&state, pane));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .stop_armed_at
            .is_none(),
        "编辑态 Esc 不得进入停止待命"
    );
}

#[test]
fn edit_mode_tab_commits_and_moves_to_the_next_tab() {
    let (mut state, pane, _key) = asking(vec![
        question("a", false, &["A"]),
        question("b", false, &["B"]),
    ]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    for ch in "自己写".chars() {
        press(&mut state, LxInput::Char(ch));
    }
    press(&mut state, LxInput::Tab);
    let ask = panel(&state, pane);
    assert!(!ask.editing, "Tab 先离开编辑框");
    assert_eq!(ask.current, 1, "再切到下一题");
    assert_eq!(ask.answers_at(0), vec!["自己写".to_string()]);
}

#[test]
fn typing_on_the_other_row_starts_editing_with_that_character() {
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A"])]);
    press(&mut state, LxInput::Down);
    assert_eq!(
        panel(&state, pane).highlight[0],
        panel(&state, pane).other_row()
    );
    press(&mut state, LxInput::Char('x'));
    let ask = panel(&state, pane);
    assert!(ask.editing, "在 Other 行直接键入即开始编辑");
    assert_eq!(ask.custom[0].text(), "x", "首字符不能丢");
}

#[test]
fn typing_digit_on_the_other_row_starts_editing_instead_of_selecting_option() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A", "B"])]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Down);
    assert_eq!(
        panel(&state, pane).highlight[0],
        panel(&state, pane).other_row()
    );
    press(&mut state, LxInput::Char('1'));
    assert!(
        ask_present(&state, pane),
        "高亮在 Other 时按 '1' 不得误选第 1 项并提交面板"
    );
    let ask = panel(&state, pane);
    assert!(ask.editing, "高亮在 Other 时按数字键必须进入行内编辑");
    assert_eq!(ask.custom[0].text(), "1", "数字首字符必须写入 AskEditor");
    assert!(ask.selected[0].is_empty(), "普通选项不得被误选");
}

#[test]
fn editing_or_pasting_after_wheel_scroll_resets_the_explicit_viewport() {
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A"])]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    assert!(panel(&state, pane).editing);

    assert!(crate::app::update::apply_ask_wheel(
        &mut state,
        pane,
        AskWheelZone::Options,
        1,
        Some((0, 20, 5))
    ));
    assert_eq!(panel(&state, pane).viewport(), Some(3));

    press(&mut state, LxInput::Char('a'));
    assert_eq!(
        panel(&state, pane).viewport(),
        None,
        "行内输入必须清掉滚轮视口"
    );

    assert!(crate::app::update::apply_ask_wheel(
        &mut state,
        pane,
        AskWheelZone::Options,
        1,
        Some((0, 20, 5))
    ));
    assert_eq!(panel(&state, pane).viewport(), Some(3));
    assert!(crate::app::update::apply_ask_paste(&mut state, pane, "bc"));
    assert_eq!(
        panel(&state, pane).viewport(),
        None,
        "行内粘贴必须清掉滚轮视口"
    );
    assert_eq!(panel(&state, pane).custom[0].text(), "abc");
}

#[test]
fn custom_text_stops_at_the_byte_limit_with_a_toast() {
    let limit = crate::chat::tools::ask::MAX_ASK_CUSTOM_BYTES;
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A"])]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    assert!(panel(&state, pane).editing);

    // 恰好填满上限：整次写入放行。
    assert!(crate::app::update::apply_ask_paste(
        &mut state,
        pane,
        &"a".repeat(limit)
    ));
    assert_eq!(panel(&state, pane).custom[0].text().len(), limit);

    // 再键入一个字符：拒绝写入（绝不截断）并给出窗格内提示。
    press(&mut state, LxInput::Char('b'));
    assert_eq!(panel(&state, pane).custom[0].text().len(), limit);
    assert_eq!(
        toast_message(&state, pane).as_deref(),
        Some(crate::app::update::chat::ask::ASK_HINT_TOO_LONG)
    );

    // 超限粘贴整次拒绝，已写内容一个字节不变。
    assert!(!crate::app::update::apply_ask_paste(&mut state, pane, "cc"));
    assert_eq!(panel(&state, pane).custom[0].text().len(), limit);
}

#[test]
fn paste_budget_uses_the_sanitized_length() {
    // `\t` 写入时会展开成两个空格：按原始长度预检会让上限翻倍。
    let limit = crate::chat::tools::ask::MAX_ASK_CUSTOM_BYTES;
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A"])]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);

    let tabs = "\t".repeat(limit);
    assert!(
        !crate::app::update::apply_ask_paste(&mut state, pane, &tabs),
        "净化后超限必须整次拒绝"
    );
    assert_eq!(panel(&state, pane).custom[0].text(), "");

    // 半个上限的 tab 净化后正好填满。
    let half = "\t".repeat(limit / 2);
    assert!(crate::app::update::apply_ask_paste(&mut state, pane, &half));
    assert_eq!(panel(&state, pane).custom[0].text().len(), limit);
}

#[test]
fn list_mode_paste_is_swallowed_and_never_touches_the_draft() {
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A"])]);
    assert!(!crate::app::update::apply_ask_paste(
        &mut state, pane, "hidden"
    ));
    assert_eq!(panel(&state, pane).custom[0].text(), "");
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "草稿 abc",
        "草稿不变量"
    );
}

// ===== 提交（design §4.3.3）=====

#[test]
fn submit_never_touches_the_draft() {
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A"])]);
    let before = {
        let target = state.pane_anywhere(pane).expect("pane");
        (
            target.lx.input.clone(),
            target.lx.cursor,
            target.lx.revision(),
        )
    };
    // 全程在面板里操作（含原地编辑输入）。
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    for ch in "手写".chars() {
        press(&mut state, LxInput::Char(ch));
    }
    press(&mut state, LxInput::Enter);
    press(&mut state, LxInput::Tab);
    press(&mut state, LxInput::Enter);
    let after = {
        let target = state.pane_anywhere(pane).expect("pane");
        (
            target.lx.input.clone(),
            target.lx.cursor,
            target.lx.revision(),
        )
    };
    assert_eq!(before, after, "作答全程草稿/光标/修订号不变");
    assert!(before.0.contains("草稿"));
    assert!(!ask_present(&state, pane));
}

#[test]
fn undo_after_submit_restores_the_draft_history_not_ask_text() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    // 草稿自身产生一次撤销点：输入 "ab" 后撤销应回到 "a"。
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('a'));
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('b'));
    let key = key_for(pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(key.session.clone());
        target.lx.chat.request = RequestState::Streaming {
            key: key.clone(),
            assistant_id: "a1".into(),
        };
        target.lx.ask = Some(AskState::new(
            key,
            "call-1".into(),
            vec![question("q", false, &["A"])],
        ));
    }
    // 单选单题：在「其他」里写字并提交整题。
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Enter);
    for ch in "ask 文本".chars() {
        press(&mut state, LxInput::Char(ch));
    }
    press(&mut state, LxInput::Enter);
    assert!(!ask_present(&state, pane));
    // 草稿的撤销栈必须仍是它自己的：撤销一次回到 "a"。
    crate::app::update::apply_lx_input(&mut state, LxInput::Undo);
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.input, "a", "ask 编辑绝不能污染草稿的撤销栈");
    assert_eq!(target.lx.cursor, 1);
}

#[test]
fn submit_compensates_the_wait_time_into_the_turn_clock() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A"])]);
    let now = crate::db::now_ms();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.turn_started_at_ms = Some(now);
        target.lx.ask.as_mut().expect("ask").started_at_ms = now - 10_000;
    }
    press(&mut state, LxInput::Enter);
    assert!(!ask_present(&state, pane));
    let started = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .turn_started_at_ms
        .expect("本轮起点仍在");
    assert!(
        started >= now + 9_000,
        "用户作答的 10 秒必须从本轮耗时里剔除：{started} vs {now}"
    );
}

#[test]
fn loading_tick_freezes_the_turn_clock_while_asking() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A"])]);
    let now = crate::db::now_ms();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.turn_started_at_ms = Some(now - 5_000);
        target.lx.chat.turn_elapsed_ms = Some(5_000);
        target.lx.chat.loading_frame = 0;
        target.lx.chat.status.streaming = true;
    }
    assert!(
        !crate::app::update::chat::advance_lx_loading(&mut state),
        "ask 等待期间没有任何推进"
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.loading_frame, 0, "主会话扫描帧冻结");
    assert_eq!(target.lx.chat.turn_elapsed_ms, Some(5_000), "耗时冻结");
}

// ===== Esc 双击（design §4.3.3）=====

#[test]
fn escape_arms_then_cancels_on_second_press() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A"])]);
    press(&mut state, LxInput::Escape);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .stop_armed_at
            .is_some(),
        "第一次 Esc 只待命"
    );
    assert!(ask_present(&state, pane), "待命不清面板");
    press(&mut state, LxInput::Escape);
    assert!(
        state.pane_anywhere(pane).unwrap().lx.slash.is_none(),
        "ask 期间不得打开不可见的停止面板"
    );
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, crate::app::effects::Effect::CancelChatStream { .. })),
        "第二次 Esc 直接取消整轮"
    );
}

// ===== 鼠标（design §4.3.3）=====

#[test]
fn click_single_select_submits_immediately() {
    let mut first = question("q", false, &["A", "B"]);
    first.options[0].preview = Some("left".into());
    first.options[1].preview = Some("right".into());
    let (mut state, pane, _key) = asking(vec![first]);
    assert!(crate::app::update::apply_ask_click(
        &mut state,
        pane,
        AskHit::Option(1)
    ));
    assert!(!ask_present(&state, pane), "单题单选：单击选项直接提交");
    assert_eq!(
        answer_effect(&state).and_then(|answers| answers.get("q").cloned()),
        Some(vec!["B".to_string()])
    );
}

#[test]
fn click_multi_select_toggles_without_submitting() {
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A", "B"])]);
    assert!(crate::app::update::apply_ask_click(
        &mut state,
        pane,
        AskHit::Option(1)
    ));
    assert_eq!(panel(&state, pane).selected[0], vec![1]);
    assert!(ask_present(&state, pane), "多选点击只勾选");
    assert!(crate::app::update::apply_ask_click(
        &mut state,
        pane,
        AskHit::Option(1)
    ));
    assert!(panel(&state, pane).selected[0].is_empty(), "再点取消");
}

#[test]
fn click_other_enters_edit_and_click_tab_commits_and_switches() {
    let (mut state, pane, _key) = asking(vec![
        question("a", false, &["A"]),
        question("b", false, &["B"]),
    ]);
    assert!(crate::app::update::apply_ask_click(
        &mut state,
        pane,
        AskHit::Other
    ));
    assert!(panel(&state, pane).editing);
    assert!(crate::app::update::apply_ask_click(
        &mut state,
        pane,
        AskHit::Tab(1)
    ));
    assert_eq!(panel(&state, pane).current, 1);
    assert!(!panel(&state, pane).editing, "切题退出编辑态");
    // 越界 tab 进入 Submit 汇总（不再钳到末题）。
    assert!(crate::app::update::apply_ask_click(
        &mut state,
        pane,
        AskHit::Tab(9)
    ));
    assert!(panel(&state, pane).is_confirm());
    assert!(crate::app::update::apply_ask_click(
        &mut state,
        pane,
        AskHit::Tab(0)
    ));
    assert_eq!(panel(&state, pane).current, 0);
    assert!(!panel(&state, pane).is_confirm());
}

#[test]
fn submit_tab_requires_every_answer() {
    let (mut state, pane, _key) = asking(vec![
        question("a", false, &["A"]),
        question("b", false, &["B"]),
    ]);
    // 跳过第 1 题切到 Submit tab 再点一次（或按回车）：全部作答未满足 → toast + 跳回未答题。
    crate::app::update::apply_ask_click(&mut state, pane, AskHit::Tab(2));
    assert!(panel(&state, pane).is_confirm());
    crate::app::update::apply_ask_click(&mut state, pane, AskHit::Tab(2));
    assert!(ask_present(&state, pane));
    assert_eq!(
        toast_message(&state, pane).as_deref(),
        Some(crate::ui::text::agent::ASK_TOAST_ANSWER_REQUIRED)
    );
    assert_eq!(panel(&state, pane).current, 0);
    // 逐题作答（单选点击后自动前进），进入汇总后按回车（或再点 Submit tab）才放行。
    crate::app::update::apply_ask_click(&mut state, pane, AskHit::Option(0));
    assert_eq!(panel(&state, pane).current, 1);
    crate::app::update::apply_ask_click(&mut state, pane, AskHit::Option(0));
    assert!(panel(&state, pane).is_confirm(), "末题答完进入 Submit 汇总");
    press(&mut state, LxInput::Enter);
    assert!(!ask_present(&state, pane));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::AnswerAsk { call_id, .. } if call_id == "call-1"
    )));
}

#[test]
fn wheel_scrolls_options_and_preview_panes_independently_without_moving_highlight() {
    let mut q = question("q", false, &["A", "B"]);
    q.options[0].preview = Some("1\n2\n3\n4\n5\n6\n7\n8".into());
    let (mut state, pane, _key) = asking(vec![q]);
    // 独立预览区与选项列表各自维护滚动视口，互不干扰。
    assert!(crate::app::update::apply_ask_wheel(
        &mut state,
        pane,
        AskWheelZone::Preview,
        1,
        Some((0, 20, 5))
    ));
    assert_eq!(panel(&state, pane).preview_scroll(), 3);
    assert_eq!(panel(&state, pane).viewport(), None);
    assert!(crate::app::update::apply_ask_wheel(
        &mut state,
        pane,
        AskWheelZone::Options,
        1,
        Some((0, 20, 5))
    ));
    assert_eq!(panel(&state, pane).viewport(), Some(3));
    assert_eq!(panel(&state, pane).preview_scroll(), 3);
    assert_eq!(panel(&state, pane).highlight[0], 0, "滚轮绝不动高亮");

    // 内容装得下时滚轮不产生位移，也不记视口。
    assert!(!crate::app::update::apply_ask_wheel(
        &mut state,
        pane,
        AskWheelZone::Options,
        1,
        Some((0, 4, 8))
    ));
    assert!(!crate::app::update::apply_ask_wheel(
        &mut state,
        pane,
        AskWheelZone::Preview,
        1,
        Some((0, 4, 8))
    ));
    // 拿不到几何时吞掉滚轮，绝不猜基准。
    assert!(!crate::app::update::apply_ask_wheel(
        &mut state,
        pane,
        AskWheelZone::Options,
        1,
        None
    ));
}

#[test]
fn keyboard_navigation_clears_the_explicit_viewport() {
    // 滚轮建立的显式视口在键盘移动高亮后必须作废，窗口重新跟随高亮。
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A", "B", "C"])]);
    assert!(crate::app::update::apply_ask_wheel(
        &mut state,
        pane,
        AskWheelZone::Options,
        1,
        Some((0, 20, 5))
    ));
    assert_eq!(panel(&state, pane).viewport, Some(3));
    press(&mut state, LxInput::Down);
    assert_eq!(panel(&state, pane).highlight[0], 1, "键盘移动高亮");
    assert_eq!(panel(&state, pane).viewport, None, "窗口重新跟随高亮");
}

// ===== 与其它面板/路由的关系 =====

#[test]
fn ask_branch_precedes_history_browsing() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A", "B"])]);
    // 草稿有内容、光标在末尾：无 ask 时 ↑ 会被历史接管；有 ask 时必须归面板。
    press(&mut state, LxInput::Down);
    assert_eq!(panel(&state, pane).highlight[0], 1, "↓ 归面板");
    press(&mut state, LxInput::Up);
    assert_eq!(panel(&state, pane).highlight[0], 0, "↑ 归面板");
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.input, "草稿 abc", "面板接管期间草稿不变");
    assert_eq!(target.lx.cursor, "草稿 abc".len());
}

#[test]
fn arrow_after_mouse_scroll_restores_the_follow_window() {
    // 高亮被滚出视口后按方向键：窗口必须交还给高亮，否则键盘"没反应"。
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A", "B", "C"])]);
    assert!(crate::app::update::apply_ask_wheel(
        &mut state,
        pane,
        AskWheelZone::Options,
        3,
        Some((0, 20, 5))
    ));
    assert!(panel(&state, pane).viewport().is_some());
    press(&mut state, LxInput::Up);
    assert_eq!(panel(&state, pane).viewport(), None, "窗口交还给高亮");
}

#[test]
fn down_moves_cursor_across_wrapped_custom_rows() {
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A"])]);
    // 高亮移到 Other 行并按 Space 进入原地编辑。
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Char(' '));
    {
        let editor = state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.ask.as_mut())
            .and_then(AskState::editor_mut)
            .expect("编辑框");
        editor.insert_str("abcdefghij");
        editor.resize(5, 3);
        assert_eq!(editor.visual_rows().len(), 2, "width={}", editor.width());
        // 光标从末尾上移两次到全文开头（`home` 只到当前视觉行行首）。
        editor.move_up();
        editor.move_up();
        assert_eq!(editor.cursor(), 0);
    }
    press(&mut state, LxInput::Down);
    let cursor = |state: &AppState| {
        state
            .pane_anywhere(pane)
            .and_then(|target| target.lx.ask.as_ref())
            .and_then(AskState::editor)
            .map(|editor| editor.cursor())
            .expect("编辑框")
    };
    assert_eq!(cursor(&state), 5);
    press(&mut state, LxInput::Down);
    assert_eq!(cursor(&state), 10);
    press(&mut state, LxInput::Up);
    assert_eq!(cursor(&state), 4, "从第二折行末上移直接落到第一折行");
    // 此时已在首个视觉行，再按 Up 离开编辑框并上移选项高亮。
    press(&mut state, LxInput::Up);
    let ask = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.ask.as_ref())
        .expect("ask state");
    assert!(!ask.editing, "首个视觉行按 Up 应离开编辑框");
    assert_eq!(ask.highlight[0], 0, "并上移高亮到上一选项");
}

#[test]
fn ask_custom_input_supports_keyboard_selection_and_delete() {
    let (mut state, pane, _key) = asking(vec![question("q", true, &["A"])]);
    press(&mut state, LxInput::Down);
    press(&mut state, LxInput::Char(' '));
    for ch in "abc".chars() {
        press(&mut state, LxInput::Char(ch));
    }
    press(&mut state, LxInput::SelectLeft);
    press(&mut state, LxInput::SelectLeft);
    assert_eq!(
        panel(&state, pane).custom[0].selected_text().as_deref(),
        Some("bc")
    );
    press(&mut state, LxInput::Delete);
    assert_eq!(panel(&state, pane).custom[0].text(), "a");

    press(&mut state, LxInput::SelectAll);
    press(&mut state, LxInput::Char('x'));
    assert_eq!(panel(&state, pane).custom[0].text(), "x");
}

#[test]
fn zero_option_question_types_inline_and_submits_on_enter() {
    let (mut state, pane, _key) = asking(vec![question("free", false, &[])]);
    assert!(panel(&state, pane).editing, "0 选项题进入即编辑");

    press(&mut state, LxInput::Char('h'));
    press(&mut state, LxInput::Char('i'));
    assert_eq!(panel(&state, pane).editor().expect("editor").text(), "hi");
    assert!(ask_present(&state, pane), "键入过程不提交");

    press(&mut state, LxInput::Enter);
    assert!(!ask_present(&state, pane), "回车即提交并关闭面板");
    let answers = answer_effect(&state).expect("AnswerAsk");
    assert_eq!(answers.get("free").cloned(), Some(vec!["hi".to_string()]));
}

#[test]
fn submitting_active_ask_promotes_the_queued_question() {
    let (mut state, pane, _key) = asking(vec![question("q", false, &["A"])]);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.push_ask(AskState::new(
            key_for(pane),
            "call-2".into(),
            vec![question("q2", false, &["B"])],
        ));
    }
    assert_eq!(panel(&state, pane).call_id, "call-1");
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .ask_total_count(),
        2
    );

    // 单选立即提交：活动项关闭，排队项自动补位。
    press(&mut state, LxInput::Enter);
    assert_eq!(panel(&state, pane).call_id, "call-2");
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.ask_queue.len(),
        0
    );
}

#[test]
fn external_tab_routes_keys_to_ask_before_the_list() {
    use crate::app::state::{TaskPage, TaskTab};

    let (mut state, pane, _key) = asking(vec![question("q", false, &["A"])]);
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });

    // Enter 回答提问，而不是被 External 列表吞掉、更不会关闭页面。
    press(&mut state, LxInput::Enter);
    assert!(answer_effect(&state).is_some(), "Enter 必须作答");
    assert!(!ask_present(&state, pane));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .task
            .as_ref()
            .is_some_and(|page| page.tab == TaskTab::External),
        "作答后仍停留在 External 页"
    );
}

#[test]
fn external_tab_esc_shadows_the_list_close_and_only_cancels_the_ask() {
    use crate::app::state::{TaskPage, TaskTab};

    let (mut state, pane, _key) = asking(vec![question("q", false, &["A"])]);
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..TaskPage::default()
    });

    press(&mut state, LxInput::Escape);
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.task.is_some(),
        "Esc 不能关闭 External 页"
    );
    assert!(ask_present(&state, pane), "首次 Esc 只待命取消");
}

#[test]
fn processes_tab_keeps_list_priority_and_does_not_answer_hidden_asks() {
    use crate::app::state::{TaskPage, TaskTab};

    let (mut state, pane, _key) = asking(vec![question("q", false, &["A"])]);
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.lx.task = Some(TaskPage {
        tab: TaskTab::Processes,
        ..TaskPage::default()
    });

    press(&mut state, LxInput::Enter);
    assert!(answer_effect(&state).is_none(), "后台页不抢提问焦点");
    assert!(ask_present(&state, pane), "隐藏的提问仍挂起");
}

#[test]
fn esc_on_external_ask_cancels_only_the_external_elicitation_and_promotes_next() {
    use crate::app::effects::Effect;

    let (mut state, pane, _key) = asking(vec![question("q", false, &["A", "B"])]);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.ask = Some(
            AskState::new(
                key_for(pane),
                "extask:ext1:1".into(),
                vec![question("pick", false, &["A", "B"])],
            )
            .with_source("opencode · Worker"),
        );
        target.lx.push_ask(
            AskState::new(
                key_for(pane),
                "extask:ext1:2".into(),
                vec![question("free", false, &[])],
            )
            .with_source("opencode · Worker"),
        );
    }

    // 列表态外部提问按 Esc：只发出 CancelExternalAsk 并弹出队列下一项，不取消主轮次。
    press(&mut state, LxInput::Escape);
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::CancelExternalAsk { call_id, .. } if call_id == "extask:ext1:1"
        )),
        "应发出 CancelExternalAsk: {:?}",
        state.effects
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::CancelChatStream { .. })),
        "取消外部提问不得打断主 Agent 轮次"
    );
    assert_eq!(panel(&state, pane).call_id, "extask:ext1:2");
    assert!(
        panel(&state, pane).editing,
        "队列下一项为 0 选项题自动进入编辑态"
    );

    // 0 选项自由文本外部提问按 Esc 也直接取消本次 elicitation。
    state.effects.clear();
    press(&mut state, LxInput::Escape);
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::CancelExternalAsk { call_id, .. } if call_id == "extask:ext1:2"
        )),
        "0 选项外部提问 Esc 应取消 elicitation: {:?}",
        state.effects
    );
    assert!(!ask_present(&state, pane));
}

#[test]
fn optional_question_allows_submit_and_warns_only_for_required_question() {
    // q0 可选，q1 必填：只答 q1 即可提交；两题都跳过时应跳回 q1（首个未答必填题）。
    let (mut state, pane, key) = asking(vec![
        question("q0", false, &["A"]),
        question("q1", false, &["B"]),
    ]);
    state.pane_mut_anywhere(pane).expect("pane").lx.ask = Some(
        AskState::new(
            key.clone(),
            "call-opt".into(),
            vec![question("q0", false, &["A"]), question("q1", false, &["B"])],
        )
        .with_required(vec![false, true]),
    );
    assert!(crate::app::update::apply_ask_click(
        &mut state,
        pane,
        AskHit::Tab(2)
    ));
    press(&mut state, LxInput::Enter);
    assert!(ask_present(&state, pane));
    assert_eq!(
        toast_message(&state, pane).as_deref(),
        Some(crate::ui::text::agent::ASK_TOAST_ANSWER_REQUIRED)
    );
    assert_eq!(
        panel(&state, pane).current,
        1,
        "提示后应跳到首个未答必填题 q1，而非可选题 q0"
    );

    press(&mut state, LxInput::Enter);
    assert!(panel(&state, pane).is_confirm());
    press(&mut state, LxInput::Enter);
    assert!(!ask_present(&state, pane), "跳过可选题 q0 后允许提交");
    let answers = answer_effect(&state).expect("AnswerAsk");
    assert_eq!(answers.get("q0"), Some(&Vec::<String>::new()));
    assert_eq!(answers.get("q1"), Some(&vec!["B".to_string()]));
}

#[test]
fn zero_option_required_empty_enter_stays_editing_while_optional_submits_and_advances() {
    // 1. 必填单题自由文本：空回车保持编辑态并弹出提示。
    let (mut state, pane, _key) = asking(vec![question("free_req", false, &[])]);
    press(&mut state, LxInput::Enter);
    assert!(ask_present(&state, pane));
    assert!(panel(&state, pane).editing, "必填 0 选项题空回车保持编辑态");
    assert!(answer_effect(&state).is_none());
    assert_eq!(
        toast_message(&state, pane).as_deref(),
        Some(crate::ui::text::agent::ASK_TOAST_ANSWER_REQUIRED)
    );

    // 2. 可选单题自由文本：空回车直接提交空答案。
    let (mut state, pane, key) = asking(vec![question("free_opt", false, &[])]);
    state.pane_mut_anywhere(pane).expect("pane").lx.ask = Some(
        AskState::new(
            key,
            "call-opt-free".into(),
            vec![question("free_opt", false, &[])],
        )
        .with_required(vec![false]),
    );
    press(&mut state, LxInput::Enter);
    assert!(!ask_present(&state, pane), "可选单题空回车直接提交");
    let answers = answer_effect(&state).expect("AnswerAsk");
    assert_eq!(answers.get("free_opt"), Some(&Vec::<String>::new()));

    // 3. 多题中可选 0 选项题：空回车直接前进到下一题。
    let (mut state, pane, key) = asking(vec![
        question("free_opt", false, &[]),
        question("pick", false, &["X"]),
    ]);
    state.pane_mut_anywhere(pane).expect("pane").lx.ask = Some(
        AskState::new(
            key,
            "call-multi-opt".into(),
            vec![
                question("free_opt", false, &[]),
                question("pick", false, &["X"]),
            ],
        )
        .with_required(vec![false, true]),
    );
    press(&mut state, LxInput::Enter);
    let ask = panel(&state, pane);
    assert_eq!(ask.current, 1, "可选 0 选项题空回车应前进到第 2 题");
    assert!(!ask.editing);
}

#[test]
fn zero_option_up_stays_in_edit_mode_and_native_esc_arms_then_cancels() {
    let (mut state, pane, _key) = asking(vec![question("free", false, &[])]);
    assert!(panel(&state, pane).editing);

    // 首行按 Up 绝不退出编辑态。
    press(&mut state, LxInput::Up);
    assert!(panel(&state, pane).editing, "0 选项题首行 Up 保持编辑态");

    // 多行文本先上移到首行，再按 Up 仍保持编辑态。
    press(&mut state, LxInput::Char('a'));
    press(&mut state, LxInput::EnterFolder);
    press(&mut state, LxInput::Char('b'));
    assert_eq!(
        panel(&state, pane).editor().expect("ed").cursor_visual().0,
        1
    );
    press(&mut state, LxInput::Up);
    assert_eq!(
        panel(&state, pane).editor().expect("ed").cursor_visual().0,
        0
    );
    assert!(panel(&state, pane).editing);
    press(&mut state, LxInput::Up);
    assert!(panel(&state, pane).editing);

    // 原生单题自由文本 Esc 走双击停止（不退化成无光标死态）。
    press(&mut state, LxInput::Escape);
    assert!(panel(&state, pane).editing, "首次 Esc 待命，不退回死列表态");
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .stop_armed_at
            .is_some()
    );
    press(&mut state, LxInput::Escape);
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, crate::app::effects::Effect::CancelChatStream { .. })),
        "第二次 Esc 取消主轮流"
    );
}

use crate::app::effects::Effect;

#[test]
fn async_submit_emits_answer_async_effect_without_clock_compensation() {
    let mut state = ready_state("草稿 abc");
    let pane = focus_pane(&state);
    let key = key_for(pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(key.session.clone());
        target.lx.chat.turn_started_at_ms = Some(crate::db::now_ms() - 10_000);
        target.lx.ask = Some(AskState::new_async(
            key.clone(),
            "call-async".into(),
            vec![question("q", false, &["A", "B"])],
        ));
    }
    let before = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .turn_started_at_ms;
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .ask
            .as_ref()
            .is_none_or(|ask| ask.call_id != "call-async"),
        "单题单选回车后异步面板离开活动槽"
    );
    let (call_id, answers) = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::AnswerAsyncAsk {
                call_id,
                submission,
                ..
            } => Some((call_id.clone(), submission.answers.clone())),
            _ => None,
        })
        .expect("AnswerAsyncAsk");
    assert_eq!(call_id, "call-async");
    assert_eq!(answers.get("q"), Some(&vec!["A".to_string()]));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .turn_started_at_ms,
        before,
        "异步等待不补偿主轮计时"
    );
}

#[test]
fn esc_collapses_async_question_back_to_queue_keeping_draft() {
    let mut state = ready_state("草稿 abc");
    let pane = focus_pane(&state);
    let key = key_for(pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(key.session.clone());
        target.lx.ask = Some(AskState::new_async(
            key.clone(),
            "call-async".into(),
            vec![question("q", false, &["A"])],
        ));
    }
    let input_before = state.pane_anywhere(pane).expect("pane").lx.input.clone();
    press(&mut state, LxInput::Escape);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.ask.is_none(), "Esc 收起异步面板");
    assert_eq!(
        target.lx.async_asks.front().map(|ask| ask.call_id.as_str()),
        Some("call-async"),
        "异步题回到队列队首"
    );
    assert_eq!(target.lx.input, input_before, "草稿全程不动");
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::CancelChatStream { .. })),
        "Esc 收起异步题不得取消主轮"
    );
}

#[test]
fn empty_enter_expands_pending_async_question() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    let key = key_for(pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(key.session.clone());
        target
            .lx
            .push_async_ask(AskState::new_async(
                key.clone(),
                "call-async".into(),
                vec![question("q", false, &["A"])],
            ))
            .expect("push");
    }
    press(&mut state, LxInput::Enter);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.ask.is_some(), "空输入 Enter 展开异步题");
    assert!(target.lx.async_asks.is_empty());
}

#[test]
fn ctrl_d_dismisses_active_async_question_without_cancelling_turn() {
    let mut state = ready_state("draft");
    let pane = focus_pane(&state);
    let key = key_for(pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(key.session.clone());
        target.lx.ask = Some(AskState::new_async(
            key.clone(),
            "call-async".into(),
            vec![question("q", false, &["A"])],
        ));
    }
    press(&mut state, LxInput::StopProcess);
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::DismissAsyncAsk { call_id, .. } if call_id == "call-async")),
        "Ctrl+D 发出 DismissAsyncAsk"
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::CancelChatStream { .. })),
        "显式取消异步题不打断主轮"
    );
}

#[test]
fn shift_right_opens_async_question_preserving_draft_and_shift_left_collapses() {
    let mut state = ready_state("keep my draft");
    let pane = focus_pane(&state);
    let key = key_for(pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(key.session.clone());
        target
            .lx
            .push_async_ask(AskState::new_async(
                key.clone(),
                "async-1".into(),
                vec![question("q1", false, &["A", "B"])],
            ))
            .expect("push 1");
        target
            .lx
            .push_async_ask(AskState::new_async(
                key.clone(),
                "async-2".into(),
                vec![question("q2", false, &["X", "Y"])],
            ))
            .expect("push 2");
    }
    // 输入框有草稿但无文本选区时，Shift+Right 直接打开队首异步题且不改草稿。
    press(&mut state, LxInput::SelectRight);
    {
        let target = state.pane_anywhere(pane).expect("pane");
        assert_eq!(
            target.lx.ask.as_ref().map(|a| a.call_id.as_str()),
            Some("async-1"),
            "Shift+Right 打开队首异步题"
        );
        assert_eq!(target.lx.input, "keep my draft", "草稿完整保留");
    }
    // 面板展开态按 Shift+Right 切到下一条待答异步题。
    press(&mut state, LxInput::SelectRight);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.lx.ask.as_ref())
            .map(|a| a.call_id.as_str()),
        Some("async-2"),
        "Shift+Right 轮转到下一条异步题"
    );
    // 面板展开态存在多条异步题时，Shift+Left 反向切回上一条异步题，Esc 收起回输入框。
    press(&mut state, LxInput::SelectLeft);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.lx.ask.as_ref())
            .map(|a| a.call_id.as_str()),
        Some("async-1"),
        "多条异步题时 Shift+Left 切回上一条"
    );
    press(&mut state, LxInput::Escape);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.ask.is_none(), "Esc 收起异步面板");
    assert_eq!(
        target.lx.async_asks.front().map(|a| a.call_id.as_str()),
        Some("async-1"),
        "收起的异步题回到队列队首"
    );
    assert_eq!(target.lx.input, "keep my draft");
}

#[test]
fn shift_right_preserves_active_text_selection_instead_of_opening_async_question() {
    let mut state = ready_state("hello");
    let pane = focus_pane(&state);
    let key = key_for(pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(key.session.clone());
        target.lx.cursor = 1;
        target
            .lx
            .push_async_ask(AskState::new_async(
                key.clone(),
                "async-sel".into(),
                vec![question("q", false, &["A"])],
            ))
            .expect("push");
    }
    // 先用 Shift+Left 建立输入框选区，随后 Shift+Right 应继续调整选区而不是突然打开异步题。
    press(&mut state, LxInput::SelectLeft);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .has_text_selection()
    );
    press(&mut state, LxInput::SelectRight);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        target.lx.ask.is_none(),
        "有激活文本选区时不抢占 Shift+Right"
    );
    assert_eq!(target.lx.async_asks.len(), 1);
}

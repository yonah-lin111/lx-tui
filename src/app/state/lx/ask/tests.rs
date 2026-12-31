//! ask 面板状态迁移：单选/多选/手写规则与草稿不变量。

use super::*;
use crate::chat::tools::ask::AskOption;

fn key() -> RequestKey {
    RequestKey {
        pane: crate::tiling::PaneId::alloc(),
        session: "s".into(),
        generation: 1,
    }
}

fn option(label: &str) -> AskOption {
    AskOption {
        label: label.into(),
        description: format!("{label} 的说明"),
        preview: None,
    }
}

fn question(id: &str, multi_select: bool, labels: &[&str]) -> AskQuestion {
    AskQuestion {
        id: id.into(),
        header: id.into(),
        question: format!("{id}?"),
        multi_select,
        options: labels.iter().map(|label| option(label)).collect(),
    }
}

fn state(questions: Vec<AskQuestion>) -> AskState {
    AskState::new(key(), "call".into(), questions)
}

#[test]
fn single_select_is_exclusive_and_clears_custom_text() {
    let mut ask = state(vec![question("q", false, &["A", "B"])]);
    assert!(ask.choose(0));
    assert_eq!(ask.current_answers(), vec!["A".to_string()]);
    // 再选另一项：单选只保留一个答案。
    ask.choose(1);
    assert_eq!(ask.current_answers(), vec!["B".to_string()]);
    // 手写文本会把单选勾选清掉，反之亦然。
    assert!(ask.begin_edit());
    ask.editor_mut().expect("editor").insert_str("自己写");
    assert!(ask.commit_edit());
    assert_eq!(ask.current_answers(), vec!["自己写".to_string()]);
    assert!(ask.selected[0].is_empty(), "单选下提交手写必须清空勾选");
    ask.choose(0);
    assert_eq!(
        ask.current_answers(),
        vec!["A".to_string()],
        "单选下勾选必须清空手写"
    );
    assert!(!ask.custom_on[0]);
}

#[test]
fn multi_select_toggles_and_coexists_with_custom_text() {
    let mut ask = state(vec![question("q", true, &["A", "B", "C"])]);
    ask.choose(2);
    ask.choose(0);
    assert_eq!(
        ask.current_answers(),
        vec!["C".to_string(), "A".to_string()],
        "多选按勾选顺序，不按选项下标"
    );
    // 再点同一项取消。
    ask.choose(2);
    assert_eq!(ask.current_answers(), vec!["A".to_string()]);
    // 手写追加在最后。
    ask.begin_edit();
    ask.editor_mut().expect("editor").insert_str("补充");
    ask.commit_edit();
    assert_eq!(
        ask.current_answers(),
        vec!["A".to_string(), "补充".to_string()]
    );
    assert_eq!(ask.selected[0], vec![0], "多选下勾选与手写共存");
}

#[test]
fn other_row_enters_edit_and_empty_text_is_not_an_answer() {
    let mut ask = state(vec![question("q", false, &["A"])]);
    assert_eq!(ask.other_row(), 1);
    assert!(ask.choose(1), "「其他」行进入编辑态");
    assert!(ask.editing);
    assert!(!ask.commit_edit(), "空文本不算作答");
    assert!(ask.current_answers().is_empty());
    assert!(ask.begin_edit());
    assert!(ask.cancel_edit(), "Esc 只退出编辑");
    assert!(!ask.editing);
    assert!(!ask.commit_edit(), "已退出编辑时提交无动作");
}

#[test]
fn zero_option_question_only_has_the_other_row() {
    let mut ask = state(vec![question("q", false, &[])]);
    assert_eq!(ask.row_count(), 1);
    assert_eq!(ask.other_row(), 0);
    assert!(!ask.move_highlight(-1), "已到顶");
    assert!(!ask.move_highlight(1), "无下一行可移动");
}

#[test]
fn tab_style_and_row_count_never_include_a_submit_button() {
    // 单题单选：没有 tab，选中即提交。
    let single = state(vec![question("q", false, &["A", "B"])]);
    assert!(single.is_single_select_only());
    assert_eq!(single.tab_len(), 1);
    assert!(!single.is_confirm());
    assert_eq!(single.row_count(), 3, "2 选项 + Other");

    // 单题多选：题目 + Submit 两个 tab，但列表内无提交按钮（切到 Submit tab 按回车提交）。
    let multi = state(vec![question("q", true, &["A", "B"])]);
    assert!(!multi.is_single_select_only());
    assert_eq!(multi.tab_len(), 2);
    assert_eq!(multi.other_row(), 2);
    assert_eq!(multi.row_count(), 3, "2 选项 + Other（无提交按钮行）");

    // 多题：每题一个 tab，末尾是 Submit 汇总；汇总 tab 只展示回顾行。
    let mut flow = state(vec![
        question("a", false, &["A1", "A2"]),
        question("b", false, &["B1"]),
    ]);
    assert_eq!(flow.tab_len(), 3, "两题 + Submit");
    assert!(flow.next_step());
    assert_eq!(flow.current, 1);
    assert!(flow.next_step());
    assert!(flow.is_confirm(), "末题前进到 Submit 汇总");
    assert_eq!(flow.row_count(), 0, "汇总 tab 没有可高亮项");
}

#[test]
fn goto_tab_switches_between_questions_and_the_submit_tab() {
    let mut ask = state(vec![
        question("a", false, &["A1"]),
        question("b", false, &["B1"]),
    ]);
    assert!(ask.begin_edit());
    assert!(ask.goto_tab(9), "越界 tab 进入 Submit 汇总");
    assert!(ask.is_confirm());
    assert!(!ask.editing, "切 tab 退出编辑态");
    assert!(!ask.goto_tab(9), "已在汇总 tab");
    assert!(ask.goto_tab(0));
    assert!(!ask.is_confirm());
    assert_eq!(ask.current, 0);
    assert!(!ask.goto_tab(0), "同题不产生变化");
}

#[test]
fn navigation_cycles_tabs_and_wraps_the_highlight() {
    let mut ask = state(vec![
        question("a", false, &["A1", "A2"]),
        question("b", true, &["B1"]),
    ]);
    ask.choose(1);
    assert!(ask.next_step());
    ask.choose(0);
    assert_eq!(ask.current, 1);
    assert!(ask.next_step(), "末题前进到 Submit 汇总");
    assert!(ask.is_confirm());
    assert!(ask.next_step(), "汇总循环回第一题");
    assert_eq!(ask.current, 0);
    assert!(!ask.is_confirm());
    assert_eq!(
        ask.current_answers(),
        vec!["A2".to_string()],
        "切题保留各题已选状态"
    );
    // `Shift+Tab`：第一题后退回到汇总，再后退落到末题。
    assert!(ask.prev_step());
    assert!(ask.is_confirm());
    assert!(ask.prev_step());
    assert_eq!(ask.current, 1);
    // 高亮循环：顶/底互相绕回（当前题是第 2 题）。
    ask.highlight[1] = 0;
    assert!(ask.move_highlight(-1));
    assert_eq!(ask.highlight[1], ask.row_count() - 1);
    assert!(ask.move_highlight(1));
    assert_eq!(ask.highlight[1], 0);
}

#[test]
fn started_at_is_recorded_and_compensated_into_the_turn_clock() {
    let ask = state(vec![question("q", false, &["A"])]);
    let now = crate::db::now_ms();
    assert!(
        (now - ask.started_at_ms).abs() < 5_000,
        "创建面板必须记录挂起起点"
    );
    let mut chat = crate::app::state::LxChat::new();
    chat.turn_started_at_ms = Some(now);
    ask.compensate_turn_clock(&mut chat);
    let started = chat.turn_started_at_ms.expect("起点仍在");
    assert!(started >= now, "补偿后起点不早于提问开始");
}

#[test]
fn page_scroll_moves_the_unified_window_and_clamps() {
    let mut ask = state(vec![question("q", true, &["A", "B"])]);
    assert!(!ask.scroll_page(1), "还没有几何时不产生位移");

    ask.sync_list_window(0, 20, 5);
    assert!(ask.scroll_page(1), "PageDown 前进一屏");
    assert_eq!(ask.viewport(), Some(5));
    assert!(ask.scroll_window(-1));
    assert_eq!(ask.viewport(), Some(4));
    assert!(ask.scroll_page(9), "一次大滚动钳到上限");
    assert_eq!(ask.viewport(), Some(15));
    assert_eq!(ask.highlight[0], 0, "滚动绝不动高亮");

    // 窗口跟随高亮（无显式视口）时，滚动从上一帧的窗口起点继续。
    ask.viewport = None;
    ask.sync_list_window(3, 20, 5);
    assert!(ask.scroll_window(1));
    assert_eq!(ask.viewport(), Some(4));

    // 内容装得下时翻页无效，也不会留下虚假视口。
    ask.viewport = None;
    ask.sync_list_window(0, 4, 8);
    assert!(!ask.scroll_page(1));
    assert_eq!(ask.viewport(), None);
}

#[test]
fn custom_editor_keeps_leading_bang_as_content() {
    // `!` 是答案的一部分：不能被吸成 Shell 模式（全角 `！` 更不能被改成半角）。
    let mut ask = state(vec![question("q", true, &["A"])]);
    ask.begin_edit();
    let editor = ask.editor_mut().expect("editor");
    for ch in "！重要".chars() {
        editor.insert_char(ch);
    }
    assert_eq!(editor.text(), "！重要", "文本逐字保留");
    assert_eq!(
        editor.visual_rows().len(),
        1,
        "视觉行按原始缓冲计算，与 text() 同源"
    );
    assert!(ask.commit_edit());
    assert_eq!(ask.answers_at(0), vec!["！重要".to_string()]);
}

#[test]
fn answer_editing_never_touches_the_prompt_draft() {
    let mut lx = Lx::new();
    lx.insert_str("草稿不能动");
    let draft = lx.input.clone();
    let cursor = lx.cursor;
    // 面板入口：只写 `lx.ask`，不碰 `input`。
    lx.ask = Some(state(vec![question("q", true, &["A"])]));
    {
        let ask = lx.ask.as_mut().expect("ask");
        ask.choose(0);
        ask.begin_edit();
        ask.editor_mut().expect("editor").insert_str("手写答案");
        ask.commit_edit();
        ask.next_step();
        ask.cancel_edit();
    }
    assert_eq!(lx.input, draft, "作答全程不许改草稿");
    assert_eq!(lx.cursor, cursor, "作答全程不许移动草稿光标");
    // 清空面板也不改草稿。
    lx.ask = None;
    assert_eq!(lx.input, draft);
    assert_eq!(lx.cursor, cursor);
}

#[test]
fn ask_editor_selection_and_editing() {
    let mut editor = AskEditor::new();
    editor.insert_str("custom answer");
    assert_eq!(editor.text(), "custom answer");

    // 选区
    editor.begin_text_selection(0, 7);
    editor.drag_text_selection(0, 13);
    assert!(editor.has_text_selection());
    assert_eq!(editor.selected_text().as_deref(), Some("answer"));

    // 键入替换
    editor.insert_char('!');
    assert_eq!(editor.text(), "custom !");
    assert!(!editor.has_text_selection());

    // 快捷键: delete_to_line_end
    editor.home();
    editor.move_right(); // 光标在 1
    editor.delete_to_line_end();
    assert_eq!(editor.text(), "c");

    // delete_to_line_start
    editor.insert_str("omplete");
    editor.delete_to_line_start();
    assert_eq!(editor.text(), "");
}

#[test]
fn ask_editor_selection_overflow_preserves_text_and_undo() {
    let mut editor = AskEditor::new();
    let text = "a".repeat(MAX_ASK_CUSTOM_BYTES);
    assert!(editor.insert_str(&text));
    assert_eq!(editor.text().len(), MAX_ASK_CUSTOM_BYTES);

    // 选中前 10 字节，尝试粘贴 20 字节（总长将超出上限）
    editor.begin_text_selection(0, 0);
    editor.drag_text_selection(0, 10);
    assert!(editor.has_text_selection());
    let overflow = "b".repeat(20);
    assert!(!editor.insert_str(&overflow), "超限必须整次拒绝");
    assert_eq!(
        editor.text().len(),
        MAX_ASK_CUSTOM_BYTES,
        "超限拒绝后原选区文字必须完好保留"
    );

    // 粘贴 10 字节正好替换
    let exact = "b".repeat(10);
    assert!(editor.insert_str(&exact));
    assert_eq!(editor.text().len(), MAX_ASK_CUSTOM_BYTES);
    assert!(editor.text().starts_with("bbbbbbbbbb"));

    // 撤销一步恢复原状
    editor.undo();
    assert!(editor.text().starts_with("aaaaaaaaaa"));
}

#[test]
fn ask_editor_maintains_three_row_sliding_scroll_window() {
    let mut editor = AskEditor::new();
    editor.insert_str("line0\nline1\nline2\nline3");
    assert_eq!(editor.visual_rows().len(), 4);
    assert_eq!(
        editor.scroll(),
        1,
        "4 行时滑动窗口起点应为 1（显示 1..=3 行）"
    );

    // 点击当前可见顶行（row 1）：光标落在 row 1，但窗口起点保持 1 不跳回 0。
    editor.begin_text_selection(1, 0);
    assert_eq!(editor.cursor_visual().0, 1);
    assert_eq!(editor.scroll(), 1, "点击可见顶行不得导致窗口跳回第 0 行");

    // 继续上移到 row 0 时窗口才滚回 0。
    editor.move_up();
    assert_eq!(editor.cursor_visual().0, 0);
    assert_eq!(editor.scroll(), 0);
}

#[test]
fn begin_edit_choose_and_set_highlight_clear_viewport_and_selection() {
    let mut ask = state(vec![question("q", true, &["A", "B"])]);
    ask.sync_list_window(0, 20, 5);
    assert!(ask.scroll_page(1));
    assert_eq!(ask.viewport(), Some(5));

    // set_highlight 即使下标未变也必须清掉滚轮留下的显式视口。
    assert!(ask.set_highlight(0));
    assert_eq!(ask.viewport(), None);

    assert!(ask.scroll_page(1));
    assert_eq!(ask.viewport(), Some(5));
    assert!(ask.choose(1));
    assert_eq!(ask.viewport(), None);

    assert!(ask.scroll_page(1));
    assert_eq!(ask.viewport(), Some(5));
    assert!(ask.begin_edit());
    assert_eq!(ask.viewport(), None);

    // 编辑态产生选区后，commit_edit / cancel_edit / begin_edit 均会清除残留选区。
    let editor = ask.editor_mut().expect("editor");
    editor.insert_str("hello world");
    editor.begin_text_selection(0, 0);
    editor.drag_text_selection(0, 5);
    assert!(editor.has_text_selection());
    assert!(ask.commit_edit());
    assert!(!ask.editor().expect("editor").has_text_selection());

    assert!(ask.begin_edit());
    let editor = ask.editor_mut().expect("editor");
    editor.begin_text_selection(0, 0);
    editor.drag_text_selection(0, 5);
    assert!(editor.has_text_selection());
    assert!(ask.cancel_edit());
    assert!(!ask.editor().expect("editor").has_text_selection());
}

#[test]
fn sync_list_window_adjusts_editor_width_for_scrollbar() {
    let mut ask = state(vec![question("q", false, &["A", "B"])]);
    ask.resize_editor(50, 3);
    assert_eq!(ask.editor().expect("editor").width(), 50);

    // 列表溢出时右侧让出 1 列滚动条，编辑器折行宽度同步减 1。
    assert!(ask.sync_list_window(0, 12, 6));
    assert_eq!(ask.editor().expect("editor").width(), 49);

    // 列表不再溢出时恢复基准宽度。
    assert!(ask.sync_list_window(0, 6, 6));
    assert_eq!(ask.editor().expect("editor").width(), 50);
}

fn state_with(call_id: &str, questions: Vec<AskQuestion>) -> AskState {
    AskState::new(key(), call_id.into(), questions)
}

#[test]
fn zero_option_single_question_starts_in_edit_mode_and_commits_text() {
    let mut ask = state(vec![question("free", false, &[])]);
    assert!(ask.editing, "0 选项题进入即编辑，无需先命中 Other");
    assert!(!ask.is_single_select_only(), "0 选项不算单选");
    assert!(ask.is_single_free_text());
    assert_eq!(ask.tab_len(), 1, "单题纯自由文本没有 tab");
    assert_eq!(ask.row_count(), 1);
    assert_eq!(ask.other_row(), 0);
    assert_eq!(ask.highlight[0], 0);
    assert!(ask.editor().expect("editor").text().is_empty());

    ask.editor_mut().expect("editor").insert_str("自由回答");
    assert!(ask.commit_edit());
    assert!(!ask.editing);
    assert_eq!(ask.answers_at(0), vec!["自由回答".to_string()]);
    assert!(ask.all_answered());
}

#[test]
fn zero_option_question_auto_edits_when_navigated_to() {
    let mut ask = state(vec![
        question("a", false, &["A1"]),
        question("free", false, &[]),
    ]);
    assert!(!ask.editing);
    assert!(ask.next_step());
    assert_eq!(ask.current, 1);
    assert!(ask.editing, "切到 0 选项题自动进入编辑态");
    // 回到有选项的题必须退出编辑态。
    assert!(ask.prev_step());
    assert_eq!(ask.current, 0);
    assert!(!ask.editing);
}

#[test]
fn source_header_defaults_to_none_and_carries_external_label() {
    let plain = state(vec![question("q", false, &["A"])]);
    assert_eq!(plain.source, None, "主 Agent 提问没有来源头");
    let external = state(vec![question("q", false, &["A"])]).with_source("opencode · fix parser");
    assert_eq!(external.source.as_deref(), Some("opencode · fix parser"));
}

#[test]
fn ask_queue_is_fifo_and_promotes_after_pop_and_removal() {
    let mut lx = Lx::new();
    assert_eq!(lx.ask_total_count(), 0);
    lx.push_ask(state_with("c1", vec![question("a", false, &["A"])]));
    assert_eq!(lx.ask.as_ref().map(|ask| ask.call_id.as_str()), Some("c1"));
    lx.push_ask(state_with("c2", vec![question("b", false, &["B"])]));
    lx.push_ask(state_with("c3", vec![question("c", false, &["C"])]));
    assert_eq!(lx.ask_total_count(), 3, "活动 + 排队总数");
    assert_eq!(lx.ask_queue.len(), 2);

    // 取走活动项后队首自动补位。
    let popped = lx.pop_active_ask().expect("活动项");
    assert_eq!(popped.call_id, "c1");
    assert_eq!(lx.ask.as_ref().map(|ask| ask.call_id.as_str()), Some("c2"));

    // 按前缀摘除队尾项不影响活动项。
    let removed = lx.remove_asks_by_prefix("c3");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].call_id, "c3");
    assert_eq!(lx.ask_total_count(), 1);
    assert_eq!(lx.ask.as_ref().map(|ask| ask.call_id.as_str()), Some("c2"));

    // 摘除活动项时提升队首；没有排队项则活动槽清空。
    lx.push_ask(state_with("c4", vec![question("d", false, &["D"])]));
    let removed = lx.remove_asks_by_prefix("c2");
    assert_eq!(removed.len(), 1);
    assert_eq!(lx.ask.as_ref().map(|ask| ask.call_id.as_str()), Some("c4"));
    lx.remove_asks_by_prefix("c4");
    assert!(lx.ask.is_none());
    assert_eq!(lx.ask_total_count(), 0);

    // promote 只在活动槽为空时补位。
    lx.push_ask(state_with("c5", vec![question("e", false, &["E"])]));
    lx.push_ask(state_with("c6", vec![question("f", false, &["F"])]));
    assert!(!lx.promote_next_ask(), "已有活动项不提升");
    lx.ask = None;
    assert!(lx.promote_next_ask());
    assert_eq!(lx.ask.as_ref().map(|ask| ask.call_id.as_str()), Some("c6"));
    assert!(!lx.promote_next_ask(), "队列已空");

    lx.push_ask(state_with("c7", vec![question("g", false, &["G"])]));
    lx.clear_all_asks();
    assert!(lx.ask.is_none());
    assert_eq!(lx.ask_total_count(), 0);
}

#[test]
fn with_required_normalizes_length_and_all_answered_skips_optional_fields() {
    let mut ask = state(vec![
        question("opt", false, &["A"]),
        question("req1", false, &["B"]),
        question("req2", false, &["C"]),
    ])
    .with_required(vec![false, true]);
    assert!(!ask.is_required(0));
    assert!(ask.is_required(1));
    assert!(ask.is_required(2), "缺省补 true");

    // 截断多余长度。
    let truncated = state(vec![question("only", false, &["A"])]).with_required(vec![false, true]);
    assert_eq!(truncated.required, vec![false]);

    // 跳过可选第 0 题，仅作答必填第 1/2 题即可提交。
    assert!(!ask.all_answered());
    ask.goto_tab(1);
    ask.choose(0);
    assert!(!ask.all_answered());
    ask.goto_tab(2);
    ask.choose(0);
    assert!(ask.all_answered());
}

#[test]
fn zero_option_commit_edit_keeps_required_editing_and_accepts_optional_empty() {
    let mut required_ask = state(vec![question("free_req", false, &[])]);
    assert!(required_ask.editing);
    assert!(!required_ask.commit_edit());
    assert!(required_ask.editing, "必填 0 选项题空确认必须保持编辑态");
    assert!(!required_ask.custom_on[0]);

    let mut optional_ask = state(vec![question("free_opt", false, &[])]).with_required(vec![false]);
    assert!(optional_ask.editing);
    assert!(optional_ask.commit_edit(), "可选 0 选项题空确认直接放行");
    assert!(!optional_ask.editing);
    assert!(!optional_ask.custom_on[0]);
    assert!(optional_ask.answers_at(0).is_empty());
    assert!(optional_ask.all_answered());
}

#[test]
fn is_question_answered_tracks_selected_multi_and_custom_answers() {
    let mut ask = state(vec![
        question("single", false, &["A", "B"]),
        question("multi", true, &["X", "Y"]),
        question("custom", false, &["P"]),
    ]);
    assert!(!ask.is_question_answered(0));
    assert!(!ask.is_question_answered(1));
    assert!(!ask.is_question_answered(2));

    // 单选勾选后为已答。
    ask.choose(1);
    assert!(ask.is_question_answered(0));

    // 多选勾选与取消勾选同步反映。
    ask.goto_tab(1);
    ask.choose(0);
    assert!(ask.is_question_answered(1));
    ask.choose(0);
    assert!(!ask.is_question_answered(1));

    // 纯空白草稿不计为已答，非空提交后才计为已答。
    ask.goto_tab(2);
    ask.begin_edit();
    ask.editor_mut().expect("editor").insert_str("   ");
    let _ = ask.commit_edit();
    assert!(!ask.is_question_answered(2));

    ask.begin_edit();
    ask.editor_mut().expect("editor").insert_str("custom value");
    assert!(ask.commit_edit());
    assert!(ask.is_question_answered(2));
}

#[test]
fn async_ask_queue_is_separate_bounded_and_clears_with_all_asks() {
    let mut lx = Lx::new();
    let ask = AskState::new_async(
        key(),
        "call-async".into(),
        vec![question("q", false, &["A"])],
    );
    assert!(ask.async_mode);
    assert_eq!(ask.question_ref.as_deref(), Some("call-async"));
    assert!(lx.push_async_ask(ask).is_ok());
    assert!(lx.ask.is_none(), "异步题不抢占同步活动槽");
    for index in 1..AskState::MAX_PENDING_ASYNC_ASKS {
        let ask = AskState::new_async(
            key(),
            format!("call-{index}"),
            vec![question("q", false, &["A"])],
        );
        assert!(lx.push_async_ask(ask).is_ok());
    }
    let extra = AskState::new_async(key(), "call-5".into(), vec![question("q", false, &["A"])]);
    assert_eq!(lx.push_async_ask(extra), Err(AskAsyncPushError::TooMany));
    assert_eq!(lx.async_asks.len(), AskState::MAX_PENDING_ASYNC_ASKS);
    assert!(lx.promote_next_async_ask());
    assert_eq!(
        lx.ask.as_ref().map(|ask| ask.call_id.as_str()),
        Some("call-async")
    );
    assert!(lx.collapse_active_async_ask());
    assert_eq!(
        lx.async_asks.front().map(|ask| ask.call_id.as_str()),
        Some("call-async")
    );
    lx.clear_all_asks();
    assert!(lx.async_asks.is_empty(), "clear_all_asks 同步清空异步题");
    assert!(lx.ask.is_none());
}

#[test]
fn confirm_focus_navigation_and_note_text_preservation() {
    let mut ask = state(vec![
        question("a", false, &["A"]),
        question("b", true, &["B"]),
    ]);
    assert!(ask.goto_tab(9), "越界 tab 进入 Submit 汇总");
    assert!(ask.is_confirm());
    assert_eq!(ask.confirm_focus, ConfirmFocus::SubmitButton);

    assert!(ask.move_confirm_focus(-1));
    assert_eq!(ask.confirm_focus, ConfirmFocus::OverallNote);
    assert!(ask.move_confirm_focus(-1));
    assert_eq!(ask.confirm_focus, ConfirmFocus::QuestionNote(1));
    assert!(ask.move_confirm_focus(-1));
    assert_eq!(ask.confirm_focus, ConfirmFocus::QuestionNote(0));
    assert!(!ask.move_confirm_focus(-1), "已在首槽位，边界钳制");

    assert!(ask.begin_confirm_edit(ConfirmFocus::QuestionNote(0)));
    assert!(ask.editing);
    ask.editor_mut().expect("editor").insert_str("keep api");
    assert!(ask.commit_edit());
    assert!(!ask.editing);
    assert_eq!(ask.question_notes[0].text(), "keep api");

    assert!(ask.begin_confirm_edit(ConfirmFocus::OverallNote));
    ask.editor_mut().expect("editor").insert_str("minimal diff");
    assert!(ask.cancel_edit());
    assert!(!ask.editing);
    assert_eq!(ask.overall_note.text(), "minimal diff");

    assert!(ask.goto_tab(0));
    assert!(ask.goto_tab(9));
    assert_eq!(ask.confirm_focus, ConfirmFocus::SubmitButton);
    assert_eq!(
        ask.question_notes[0].text(),
        "keep api",
        "切回题目再回来保留备注"
    );
    assert_eq!(ask.overall_note.text(), "minimal diff");
    assert!(
        !ask.begin_confirm_edit(ConfirmFocus::SubmitButton),
        "按钮不可编辑"
    );
}

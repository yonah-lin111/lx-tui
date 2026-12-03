//! Prompt 底部 Todo 栏正文选区取词测试：连接符排除、软折行拼接、硬换行与 CJK 宽字符安全。

use super::{TodoBarSelection, TodoTextPos, cell_slice, selection_text, snap_col, unit_text_range};
use crate::app::prompt::geometry::{BoundTodoLayout, BoundTodoRow};
use crate::app::selection::SelectionUnit;
use crate::db::PromptTodoBinding;
use crate::db::todo::{TodoPriority, TodoStatus};

fn rows_layout(rows: Vec<(&str, bool)>) -> BoundTodoLayout {
    BoundTodoLayout {
        rows: rows
            .into_iter()
            .map(|(text, hard_break)| BoundTodoRow::Item {
                text: text.into(),
                status: TodoStatus::Todo,
                priority: None,
                grouped: false,
                branch: "",
                hard_break,
                item_index: 0,
                prefix_offset: None,
            })
            .collect(),
    }
}

fn selection(anchor: (usize, u16), cursor: (usize, u16)) -> TodoBarSelection {
    let mut selection = TodoBarSelection::begin(
        PromptTodoBinding::Item("todo-1".into()),
        TodoTextPos::new(anchor.0, anchor.1),
    );
    selection.drag(TodoTextPos::new(cursor.0, cursor.1));
    selection
}

#[test]
fn begin_sets_dragging_and_finish_keeps_range_and_text() {
    let layout = rows_layout(vec![("Ship feature", true)]);
    let mut picked = TodoBarSelection::begin(
        PromptTodoBinding::Item("todo-1".into()),
        TodoTextPos::new(0, 0),
    );
    assert!(picked.is_dragging());
    picked.drag(TodoTextPos::new(0, 3));
    assert!(picked.is_dragging());

    picked.finish();
    assert!(!picked.is_dragging());
    assert_eq!(
        picked.range(),
        Some((TodoTextPos::new(0, 0), TodoTextPos::new(0, 3)))
    );
    assert_eq!(selection_text(&layout, &picked).as_deref(), Some("Ship"));
}

#[test]
fn single_row_selection_copies_only_text_columns() {
    let layout = rows_layout(vec![("Ship feature", true)]);
    let picked = selection((0, 0), (0, 3));
    assert_eq!(selection_text(&layout, &picked).as_deref(), Some("Ship"));
}

#[test]
fn single_click_yields_no_range_and_no_text() {
    let layout = rows_layout(vec![("Ship feature", true)]);
    let picked = selection((0, 2), (0, 2));
    assert_eq!(picked.range(), None);
    assert_eq!(selection_text(&layout, &picked), None);
}

#[test]
fn soft_wrapped_rows_join_without_newline() {
    let layout = rows_layout(vec![("alpha beta", false), ("gamma", false)]);
    let picked = selection((0, 0), (1, 4));
    assert_eq!(
        selection_text(&layout, &picked).as_deref(),
        Some("alpha betagamma")
    );
}

#[test]
fn hard_break_and_group_members_join_with_newline() {
    let layout = rows_layout(vec![("first line", true), ("second line", true)]);
    let picked = selection((0, 0), (1, 10));
    assert_eq!(
        selection_text(&layout, &picked).as_deref(),
        Some("first line\nsecond line")
    );

    let mut group = rows_layout(vec![("step one", true), ("step two", true)]);
    if let Some(BoundTodoRow::Item {
        priority,
        grouped,
        branch,
        ..
    }) = group.rows.first_mut()
    {
        *priority = Some(TodoPriority::P0);
        *grouped = true;
        *branch = "";
    }
    if let Some(BoundTodoRow::Item {
        priority,
        grouped,
        branch,
        ..
    }) = group.rows.get_mut(1)
    {
        *priority = Some(TodoPriority::P1);
        *grouped = true;
        *branch = "└─ ";
    }
    let picked = selection((0, 0), (1, 7));
    assert_eq!(
        selection_text(&group, &picked).as_deref(),
        Some("step one\nstep two"),
        "连接符与优先级不在 rows 文本内，天然不会被复制"
    );
}

#[test]
fn multi_row_range_uses_full_middle_rows() {
    let layout = rows_layout(vec![
        ("head", true),
        ("middle line", false),
        ("tail", false),
    ]);
    let picked = selection((0, 2), (2, 2));
    assert_eq!(
        selection_text(&layout, &picked).as_deref(),
        Some("admiddle linetai")
    );
}

#[test]
fn cjk_columns_snap_to_char_start_and_never_split_wide_glyphs() {
    assert_eq!(snap_col("修复中文", 0), 0);
    assert_eq!(snap_col("修复中文", 1), 0, "宽字符右侧续格吸附到首列");
    assert_eq!(snap_col("修复中文", 2), 2);
    assert_eq!(snap_col("修复中文", 99), 8, "越过行尾时取行尾列");

    let text = "a修复b";
    assert_eq!(cell_slice(text, 0, 0), "a");
    assert_eq!(cell_slice(text, 1, 2), "修", "整字参与，不返回半个字符");
    assert_eq!(cell_slice(text, 2, 3), "复");
    assert_eq!(cell_slice(text, 1, 99), "修复b");
}

#[test]
fn cjk_selection_keeps_display_width_bounds() {
    let layout = rows_layout(vec![("中文任务", true)]);
    let picked = selection((0, 0), (0, 4));
    assert_eq!(selection_text(&layout, &picked).as_deref(), Some("中文任"));
}

#[test]
fn empty_rows_do_not_emit_spurious_newlines() {
    let layout = rows_layout(vec![("alpha", true), ("", true), ("beta", true)]);
    let picked = selection((0, 0), (2, 4));
    assert_eq!(
        selection_text(&layout, &picked).as_deref(),
        Some("alpha\n\nbeta")
    );

    let only_blank = rows_layout(vec![("", true)]);
    assert_eq!(
        selection_text(&only_blank, &selection((0, 0), (0, 1))),
        None
    );
}

#[test]
fn begin_range_and_drag_range_preserve_origin_word_and_single_char_range() {
    let binding = PromptTodoBinding::Item("todo-word".into());

    // 1. begin_range 归一化反转端点，单字词（start == end）的 Word/Line 选区 range() 必须为 Some。
    let single = TodoBarSelection::begin_range(
        binding.clone(),
        TodoTextPos::new(0, 0),
        TodoTextPos::new(0, 0),
        SelectionUnit::Word,
    );
    assert_eq!(single.unit(), SelectionUnit::Word);
    assert_eq!(
        single.range(),
        Some((TodoTextPos::new(0, 0), TodoTextPos::new(0, 0)))
    );
    let single_layout = rows_layout(vec![("中", true)]);
    assert_eq!(
        selection_text(&single_layout, &single).as_deref(),
        Some("中")
    );

    let reversed = TodoBarSelection::begin_range(
        binding.clone(),
        TodoTextPos::new(1, 5),
        TodoTextPos::new(0, 2),
        SelectionUnit::Line,
    );
    assert_eq!(
        reversed.origin(),
        (TodoTextPos::new(0, 2), TodoTextPos::new(1, 5))
    );
    assert_eq!(
        reversed.range(),
        Some((TodoTextPos::new(0, 2), TodoTextPos::new(1, 5)))
    );

    // 2. Word 拖拽双向保留初始 origin 词区间。
    let layout = rows_layout(vec![("alpha beta gamma", true)]);
    let mut word_sel = TodoBarSelection::begin_range(
        binding,
        TodoTextPos::new(0, 6),
        TodoTextPos::new(0, 9),
        SelectionUnit::Word,
    );
    // 向左拖到 "alpha"：保留右侧 "beta" 结尾 (0, 9)。
    word_sel.drag_range(TodoTextPos::new(0, 0), TodoTextPos::new(0, 4));
    assert_eq!(
        word_sel.range(),
        Some((TodoTextPos::new(0, 0), TodoTextPos::new(0, 9)))
    );
    assert_eq!(
        selection_text(&layout, &word_sel).as_deref(),
        Some("alpha beta")
    );
    // 再向右拖到 "gamma"：左侧回收到 origin.0 (0, 6)，保留初始词并向右侧延伸。
    word_sel.drag_range(TodoTextPos::new(0, 11), TodoTextPos::new(0, 15));
    assert_eq!(
        word_sel.range(),
        Some((TodoTextPos::new(0, 6), TodoTextPos::new(0, 15)))
    );
    assert_eq!(
        selection_text(&layout, &word_sel).as_deref(),
        Some("beta gamma")
    );
    // drag(pos) 委托给 drag_range(pos, pos)。
    word_sel.drag(TodoTextPos::new(0, 7));
    assert_eq!(
        word_sel.range(),
        Some((TodoTextPos::new(0, 6), TodoTextPos::new(0, 9)))
    );
    assert_eq!(selection_text(&layout, &word_sel).as_deref(), Some("beta"));
}

#[test]
fn unit_text_range_covers_english_cjk_punct_single_char_and_clamps_drag() {
    let layout = rows_layout(vec![
        ("hello foo_bar_123 你好世界...!", true),
        ("a", true),
        ("中", true),
        ("", true),
    ]);

    let eng = unit_text_range(&layout, TodoTextPos::new(0, 8), SelectionUnit::Word).expect("eng");
    let eng_sel = TodoBarSelection::begin_range(
        PromptTodoBinding::Item("t".into()),
        eng.0,
        eng.1,
        SelectionUnit::Word,
    );
    assert_eq!(
        selection_text(&layout, &eng_sel).as_deref(),
        Some("foo_bar_123")
    );

    // 点击宽字符右侧续格（"好" 占 20..=21，点击 21）仍能准确命中整段 CJK 词。
    let cjk = unit_text_range(&layout, TodoTextPos::new(0, 21), SelectionUnit::Word).expect("cjk");
    let cjk_sel = TodoBarSelection::begin_range(
        PromptTodoBinding::Item("t".into()),
        cjk.0,
        cjk.1,
        SelectionUnit::Word,
    );
    assert_eq!(
        selection_text(&layout, &cjk_sel).as_deref(),
        Some("你好世界")
    );

    let punct =
        unit_text_range(&layout, TodoTextPos::new(0, 27), SelectionUnit::Word).expect("punct");
    let punct_sel = TodoBarSelection::begin_range(
        PromptTodoBinding::Item("t".into()),
        punct.0,
        punct.1,
        SelectionUnit::Word,
    );
    assert_eq!(selection_text(&layout, &punct_sel).as_deref(), Some("...!"));

    let space =
        unit_text_range(&layout, TodoTextPos::new(0, 5), SelectionUnit::Word).expect("space");
    let space_sel = TodoBarSelection::begin_range(
        PromptTodoBinding::Item("t".into()),
        space.0,
        space.1,
        SelectionUnit::Word,
    );
    assert_eq!(selection_text(&layout, &space_sel).as_deref(), Some(" "));

    // 越界列钳制到行尾最后一个 token（供拖拽越界使用）。
    let clamped =
        unit_text_range(&layout, TodoTextPos::new(0, 99), SelectionUnit::Word).expect("clamped");
    assert_eq!(clamped, punct);

    // 单字符词（ASCII / CJK）。
    for (row, expected) in [(1usize, "a"), (2usize, "中")] {
        let range =
            unit_text_range(&layout, TodoTextPos::new(row, 0), SelectionUnit::Word).expect("char");
        let sel = TodoBarSelection::begin_range(
            PromptTodoBinding::Item("t".into()),
            range.0,
            range.1,
            SelectionUnit::Word,
        );
        assert_eq!(selection_text(&layout, &sel).as_deref(), Some(expected));
    }

    // 空行和 Missing 行无词/行范围。
    assert_eq!(
        unit_text_range(&layout, TodoTextPos::new(3, 0), SelectionUnit::Word),
        None
    );
    assert_eq!(
        unit_text_range(&layout, TodoTextPos::new(3, 0), SelectionUnit::Line),
        None
    );
    let missing = BoundTodoLayout {
        rows: vec![BoundTodoRow::Missing],
    };
    assert_eq!(
        unit_text_range(&missing, TodoTextPos::new(0, 0), SelectionUnit::Character),
        None
    );
    assert_eq!(
        unit_text_range(&missing, TodoTextPos::new(0, 0), SelectionUnit::Word),
        None
    );
    assert_eq!(
        unit_text_range(&missing, TodoTextPos::new(0, 0), SelectionUnit::Line),
        None
    );
}

#[test]
fn unit_text_range_line_spans_soft_wraps_and_excludes_group_connectors() {
    let layout = BoundTodoLayout {
        rows: vec![
            BoundTodoRow::Item {
                text: "alpha ".into(),
                status: TodoStatus::Todo,
                priority: Some(TodoPriority::P0),
                grouped: true,
                branch: "",
                hard_break: true,
                item_index: 0,
                prefix_offset: Some(0),
            },
            BoundTodoRow::Item {
                text: "beta".into(),
                status: TodoStatus::Todo,
                priority: None,
                grouped: true,
                branch: "│  ",
                hard_break: false,
                item_index: 0,
                prefix_offset: Some(6),
            },
            BoundTodoRow::Item {
                text: "中文".into(),
                status: TodoStatus::Todo,
                priority: Some(TodoPriority::P1),
                grouped: true,
                branch: "├─ ",
                hard_break: true,
                item_index: 1,
                prefix_offset: Some(0),
            },
            BoundTodoRow::Item {
                text: "a".into(),
                status: TodoStatus::Done,
                priority: Some(TodoPriority::P2),
                grouped: true,
                branch: "└─ ",
                hard_break: true,
                item_index: 2,
                prefix_offset: Some(0),
            },
        ],
    };

    // 三击软折行首行或续行都选中整个逻辑行，且不包含 `P0 ` / `│  `。
    let from_head =
        unit_text_range(&layout, TodoTextPos::new(0, 2), SelectionUnit::Line).expect("head");
    let from_cont =
        unit_text_range(&layout, TodoTextPos::new(1, 1), SelectionUnit::Line).expect("cont");
    assert_eq!(from_head, (TodoTextPos::new(0, 0), TodoTextPos::new(1, 3)));
    assert_eq!(from_cont, from_head);
    let mut line_sel = TodoBarSelection::begin_range(
        PromptTodoBinding::Group("g".into()),
        from_cont.0,
        from_cont.1,
        SelectionUnit::Line,
    );
    assert_eq!(
        selection_text(&layout, &line_sel).as_deref(),
        Some("alpha beta")
    );

    // 按组员整行向下拖选：以 `\n` 拼接组员正文，连接符永不混入。
    let row2 = unit_text_range(&layout, TodoTextPos::new(2, 0), SelectionUnit::Line).expect("row2");
    assert_eq!(row2, (TodoTextPos::new(2, 0), TodoTextPos::new(2, 2)));
    line_sel.drag_range(row2.0, row2.1);
    assert_eq!(
        selection_text(&layout, &line_sel).as_deref(),
        Some("alpha beta\n中文")
    );

    // 单字符行 "a" 也必须正确高亮与复制。
    let row3 = unit_text_range(&layout, TodoTextPos::new(3, 0), SelectionUnit::Line).expect("row3");
    assert_eq!(row3, (TodoTextPos::new(3, 0), TodoTextPos::new(3, 0)));
    let single_line = TodoBarSelection::begin_range(
        PromptTodoBinding::Group("g".into()),
        row3.0,
        row3.1,
        SelectionUnit::Line,
    );
    assert_eq!(selection_text(&layout, &single_line).as_deref(), Some("a"));
}

#[test]
fn selection_text_strips_leading_trailing_newlines_and_ghost_newline_selection() {
    // 1. 从 row 0 行尾留白（col=3）拖到 row 1 "def" 的前两字符：无前导 `\n`。
    let two_rows = rows_layout(vec![("abc", true), ("def", true)]);
    assert_eq!(
        selection_text(&two_rows, &selection((0, 3), (1, 1))).as_deref(),
        Some("de")
    );

    // 2. 从 row 0 行尾留白拖到空行 row 1：不得返回 `Some("\n")` 幽灵选区。
    let trailing_blank = rows_layout(vec![("abc", true), ("", true)]);
    assert_eq!(
        selection_text(&trailing_blank, &selection((0, 3), (1, 0))),
        None
    );

    // 3. 选中非空 row 0 再拖到尾随空行 row 1：不产生尾随 `\n`。
    assert_eq!(
        selection_text(&trailing_blank, &selection((0, 0), (1, 0))).as_deref(),
        Some("abc")
    );

    // 4. 中间真实空行仍保留双换行 `"abc\n\ndef"`。
    let middle_blank = rows_layout(vec![("abc", true), ("", true), ("def", true)]);
    assert_eq!(
        selection_text(&middle_blank, &selection((0, 0), (2, 2))).as_deref(),
        Some("abc\n\ndef")
    );
}

#[test]
fn cell_slice_attaches_combining_marks_and_variation_selectors_to_base_char() {
    // 1. NFD 组合音标 `"cafe\u{0301} ok"`：双击词保留组合符，单选相邻空格不混入组合符，三击保留整行。
    let nfd = rows_layout(vec![("cafe\u{0301} ok", true)]);
    let word = unit_text_range(&nfd, TodoTextPos::new(0, 1), SelectionUnit::Word).expect("word");
    let word_sel = TodoBarSelection::begin_range(
        PromptTodoBinding::Item("nfd".into()),
        word.0,
        word.1,
        SelectionUnit::Word,
    );
    assert_eq!(
        selection_text(&nfd, &word_sel).as_deref(),
        Some("cafe\u{0301}")
    );
    assert_eq!(cell_slice("cafe\u{0301} ok", 4, 4), " ");
    let line = unit_text_range(&nfd, TodoTextPos::new(0, 0), SelectionUnit::Line).expect("line");
    let line_sel = TodoBarSelection::begin_range(
        PromptTodoBinding::Item("nfd".into()),
        line.0,
        line.1,
        SelectionUnit::Line,
    );
    assert_eq!(
        selection_text(&nfd, &line_sel).as_deref(),
        Some("cafe\u{0301} ok")
    );

    // 2. Emoji 变体选择符 `"⚠\u{FE0F} fix"`：双击符号保留 `U+FE0F`，单选空格不污染，三击保留整行。
    let emoji = rows_layout(vec![("⚠\u{FE0F} fix", true)]);
    let sym = unit_text_range(&emoji, TodoTextPos::new(0, 0), SelectionUnit::Word).expect("sym");
    let sym_sel = TodoBarSelection::begin_range(
        PromptTodoBinding::Item("emoji".into()),
        sym.0,
        sym.1,
        SelectionUnit::Word,
    );
    assert_eq!(
        selection_text(&emoji, &sym_sel).as_deref(),
        Some("⚠\u{FE0F}")
    );
    assert_eq!(cell_slice("⚠\u{FE0F} fix", 1, 1), " ");
    let emoji_line =
        unit_text_range(&emoji, TodoTextPos::new(0, 0), SelectionUnit::Line).expect("line");
    let emoji_line_sel = TodoBarSelection::begin_range(
        PromptTodoBinding::Item("emoji".into()),
        emoji_line.0,
        emoji_line.1,
        SelectionUnit::Line,
    );
    assert_eq!(
        selection_text(&emoji, &emoji_line_sel).as_deref(),
        Some("⚠\u{FE0F} fix")
    );
}

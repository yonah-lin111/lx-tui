//! 单元测试；仅测试构建编译。
use super::*;

fn node(text: &str) -> Node {
    Node::text(text, style::text())
}

#[test]
fn prefixes_follow_node_boundaries_and_wrap() {
    let long = "x".repeat(20);
    let sections = vec![Section::fixed(vec![node(&long), node("tail")])];
    let layout = layout(&sections, 12);
    // 内容宽 7 列：第一节点折 3 行，第二节点 1 行。
    assert_eq!(layout.rows.len(), 4);
    assert_eq!(layout.rows[0].prefix, text::agent::TREE_BRANCH);
    assert_eq!(layout.rows[1].prefix, text::agent::TREE_BAR);
    assert_eq!(layout.rows[2].prefix, text::agent::TREE_BAR);
    assert_eq!(layout.rows[3].prefix, text::agent::TREE_LEAF);
}

#[test]
fn last_node_continuation_is_padded() {
    // 最后一个节点收起后，续行用等宽空白，不再画竖线或重复收口符。
    let sections = vec![Section::fixed(vec![node("head"), node(&"y".repeat(20))])];
    let layout = layout(&sections, 12);
    let prefixes: Vec<&str> = layout.rows.iter().map(|row| row.prefix).collect();
    assert_eq!(prefixes[0], text::agent::TREE_BRANCH);
    assert_eq!(prefixes[1], text::agent::TREE_LEAF);
    assert_eq!(prefixes[2], text::agent::TREE_PAD);
    assert_eq!(prefixes[3], text::agent::TREE_PAD);
}

#[test]
fn multi_line_node_uses_one_connector() {
    let block = Node::block(vec![
        vec![Segment::new("first", style::text())],
        vec![Segment::new("second", style::text())],
    ]);
    let sections = vec![Section::fixed(vec![node("head"), block])];
    let layout = layout(&sections, 40);
    assert_eq!(layout.rows.len(), 3);
    assert_eq!(layout.rows[0].prefix, text::agent::TREE_BRANCH);
    assert_eq!(layout.rows[1].prefix, text::agent::TREE_LEAF);
    assert_eq!(layout.rows[2].prefix, text::agent::TREE_PAD);
}

#[test]
fn folded_section_reports_exact_hidden_lines_and_keeps_head_tail() {
    let nodes = vec![node("a"), node("b"), node("c"), node("d"), node("e")];
    let sections = vec![Section::new(nodes, Some(Preview::head_tail(2, 1)))];
    let layout = layout(&sections, 40);
    assert_eq!(layout.total, 5);
    assert_eq!(layout.hidden, 2);
    let flat = layout.segments();
    let text: Vec<String> = flat
        .iter()
        .map(|row| row.iter().map(|s| s.text.as_str()).collect())
        .collect();
    assert!(text[0].contains('a') && text[1].contains('b'));
    assert!(text[2].contains('e'), "尾部保留最后一行：{text:?}");
    assert!(text[3].contains("… 2 more lines"), "{text:?}");
    assert!(
        text[3].starts_with(text::agent::TREE_PAD),
        "折叠提示是续行，不单独收口：{text:?}"
    );
}

#[test]
fn narrow_width_drops_the_tree_but_keeps_content() {
    let sections = vec![Section::fixed(vec![node("abc")])];
    let layout = layout(&sections, 4);
    assert_eq!(layout.rows.len(), 1);
    assert!(layout.rows[0].prefix.is_empty());
    assert_eq!(layout.rows[0].segments[0].text, "abc");
}

#[test]
fn empty_section_still_produces_one_leaf_row() {
    let sections = vec![Section::fixed(vec![Node::new(Vec::new())])];
    let layout = layout(&sections, 40);
    assert_eq!(layout.rows.len(), 1);
    assert_eq!(layout.rows[0].prefix, text::agent::TREE_LEAF);
}

#[test]
fn tail_slice_marks_first_visible_line_of_wrapped_node() {
    let tail_block = Node::block(vec![
        vec![Segment::new("hidden head of tail node", style::text())],
        vec![Segment::new("visible tail line", style::text())],
    ]);
    let sections = vec![Section::new(
        vec![node("first"), tail_block],
        Some(Preview::head_tail(1, 1)),
    )];
    let layout = layout(&sections, 40);
    assert_eq!(layout.node_rows, vec![0, 1]);
    assert_eq!(layout.rows[1].prefix, text::agent::TREE_LEAF);
}

#[test]
fn group_connector_nests_child_nodes_under_first_node() {
    let result_block = Node::block(vec![
        vec![Segment::new("Title: Ratatui", style::text())],
        vec![Segment::new("URL: https://ratatui.rs/", style::text())],
    ]);
    let sections = vec![
        Section::fixed(vec![node("\"rust tui\"")]),
        Section::new(vec![result_block], Some(Preview::head(1))),
    ];
    let mut non_last = layout(&sections, 60);
    apply_group_connector(&mut non_last.rows, false);
    let non_last_prefixes: Vec<&str> = non_last.rows.iter().map(|row| row.prefix).collect();
    assert_eq!(
        non_last_prefixes,
        vec![
            text::agent::TREE_BRANCH,
            text::agent::TREE_NESTED_BRANCH_LEAF,
            text::agent::TREE_NESTED_BRANCH_PAD,
        ]
    );

    let mut last = layout(&sections, 60);
    apply_group_connector(&mut last.rows, true);
    let last_prefixes: Vec<&str> = last.rows.iter().map(|row| row.prefix).collect();
    assert_eq!(
        last_prefixes,
        vec![
            text::agent::TREE_LEAF,
            text::agent::TREE_NESTED_LEAF_LEAF,
            text::agent::TREE_NESTED_LEAF_PAD,
        ]
    );
}

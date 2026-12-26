//! `diagnostics` 单元测试：最接近片段定位、0.4 阈值、12 行 / 160 字符限制与多命中预览。

use std::path::Path;

use super::*;

#[test]
fn closest_mismatch_finds_best_window_with_real_line_numbers() {
    let mut lines: Vec<String> = (1..=30).map(|i| format!("// filler {i}")).collect();
    lines[14] = "fn compute_total(items: &[Item]) -> usize {".into();
    lines[15] = "    let mut total = 0;".into();
    lines[16] = "    for item in items {".into();
    lines[17] = "        total += item.actual_value;".into();
    lines[18] = "    }".into();
    lines[19] = "    total".into();
    lines[20] = "}".into();

    let expected = vec![
        "fn compute_total(items: &[Item]) -> usize {".into(),
        "    let mut total = 0;".into(),
        "    for item in items {".into(),
        "        total += item.wrong_value;".into(),
        "    }".into(),
    ];

    let msg = format_closest_mismatch(&lines, &expected, Path::new("src/calc.rs"))
        .expect("should find closest match");
    assert!(
        msg.contains("closest match in src/calc.rs around lines 14-20 (actual file content):"),
        "{msg}"
    );
    assert!(msg.contains("  15: fn compute_total"), "{msg}");
    assert!(
        msg.contains("  18:         total += item.actual_value;"),
        "{msg}"
    );
}

#[test]
fn closest_mismatch_respects_similarity_threshold_and_blank_only_input() {
    let lines = vec![
        "alpha".into(),
        "beta".into(),
        "gamma".into(),
        "delta".into(),
        "epsilon".into(),
    ];
    // 1/5 = 0.2 < 0.4 -> None
    let low = vec![
        "one".into(),
        "two".into(),
        "three".into(),
        "four".into(),
        "epsilon".into(),
    ];
    assert!(format_closest_mismatch(&lines, &low, Path::new("a.txt")).is_none());

    // 2/5 = 0.4 >= 0.4 -> Some
    let threshold = vec![
        "alpha".into(),
        "beta".into(),
        "three".into(),
        "four".into(),
        "five".into(),
    ];
    assert!(format_closest_mismatch(&lines, &threshold, Path::new("a.txt")).is_some());

    // 全空白 expected -> None
    let blanks = vec!["".into(), "   ".into()];
    assert!(format_closest_mismatch(&lines, &blanks, Path::new("a.txt")).is_none());
}

#[test]
fn closest_mismatch_caps_at_twelve_lines_and_160_chars() {
    let long = "x".repeat(220);
    let lines: Vec<String> = (1..=25)
        .map(|i| {
            if i == 5 {
                format!("{long}_{i}")
            } else {
                format!("line_{i}")
            }
        })
        .collect();
    let expected: Vec<String> = (5..=20).map(|i| format!("line_{i}")).collect();
    let msg = format_closest_mismatch(&lines, &expected, Path::new("big.rs"))
        .expect("should match lines 5-20");
    let shown: Vec<&str> = msg.lines().skip(1).collect();
    assert_eq!(shown.len(), 12, "must cap at 12 actual lines:\n{msg}");
    let long_line = msg
        .lines()
        .find(|l| l.trim_start().starts_with("5:"))
        .expect("line 5");
    let content = long_line.split_once(": ").expect("colon").1;
    assert_eq!(content.chars().count(), 160, "clipped line: {content}");
    assert!(content.ends_with('…'));
}

#[test]
fn multi_match_preview_formats_up_to_five_hits() {
    let lines: Vec<String> = (1..=10).map(|i| format!("    item_{i}();")).collect();
    let preview = format_multi_match_preview(&lines, &[0, 2, 4, 6, 8, 9]);
    assert!(preview.contains("  line 1: item_1();"), "{preview}");
    assert!(preview.contains("  line 9: item_9();"), "{preview}");
    assert!(!preview.contains("line 10:"), "{preview}");
    assert!(preview.contains("… (1 more matches)"), "{preview}");
}

#[test]
fn closest_mismatch_flags_lines_containing_literal_tab() {
    let lines = vec![
        "fn demo() {".to_string(),
        "    let s = \"a\\r\\n\ttab\";".to_string(),
        "    println!(\"{s}\");".to_string(),
        "}".to_string(),
    ];
    let expected = vec![
        "fn demo() {".to_string(),
        "    let s = \"a\\r\\n\\ttab\";".to_string(),
        "    println!(\"{s}\");".to_string(),
    ];
    let msg = format_closest_mismatch(&lines, &expected, Path::new("tests/mini_taskq.rs"))
        .expect("closest match");
    assert!(
        msg.contains("Note: line(s) 2 contain literal TAB (\\t);"),
        "{msg}"
    );
    assert!(
        !msg.contains("literal CR"),
        "TAB-only line should not claim literal CR: {msg}"
    );
}

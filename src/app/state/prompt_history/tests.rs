//! 全局 prompt 历史的状态测试：仅相邻去重、上限 50 裁剪、TrackedSpans 平移校验与载入顺序。

use super::{
    DRAFT_RETENTION_MIN_CHARS, PROMPT_HISTORY_LIMIT, PROMPT_HISTORY_MAX_BYTES, PromptHistory,
    PromptHistoryEntry,
};
use crate::app::markdown::{TrackedSpanKind, TrackedSpans};

#[test]
fn constants_match_opencode_v2() {
    assert_eq!(PROMPT_HISTORY_LIMIT, 50);
    assert_eq!(DRAFT_RETENTION_MIN_CHARS, 20);
}

#[test]
fn record_appends_in_order() {
    let mut history = PromptHistory::new();
    assert!(history.is_empty());
    assert!(history.record("first"));
    assert!(history.record("second"));
    assert_eq!(
        history.entries(),
        &[
            PromptHistoryEntry::plain("first"),
            PromptHistoryEntry::plain("second")
        ]
    );
    assert_eq!(history.get(0).map(|e| e.text.as_str()), Some("first"));
    assert_eq!(history.get(1).map(|e| e.text.as_str()), Some("second"));
    assert_eq!(history.get(2), None);
    assert_eq!(history.len(), 2);
}

#[test]
fn record_trims_whitespace_and_shifts_spans() {
    let mut history = PromptHistory::new();
    let raw = "  check @src/main.rs please \n";
    let mut spans = TrackedSpans::default();
    let start = raw.find("@src/main.rs").expect("mention");
    let end = start + "@src/main.rs".len();
    spans.insert(start..end, TrackedSpanKind::FileMention, raw);
    assert!(!spans.is_empty());

    let recorded = history.record_entry(raw, &spans).expect("recorded");
    assert_eq!(recorded.text, "check @src/main.rs please");
    assert_eq!(recorded.spans.as_slice().len(), 1);
    let shifted = &recorded.spans.as_slice()[0];
    assert_eq!(&recorded.text[shifted.range.clone()], "@src/main.rs");
    assert_eq!(shifted.kind, TrackedSpanKind::FileMention);
}

#[test]
fn record_ignores_blank_and_oversized() {
    let mut history = PromptHistory::new();
    assert!(!history.record(""));
    assert!(!history.record("   \n\t "));
    assert!(history.is_empty());
    let oversized = "x".repeat(PROMPT_HISTORY_MAX_BYTES + 1);
    assert!(!history.record(&oversized));
    assert!(history.is_empty());
    // 恰好等于上限仍然可以记录。
    let at_limit = "y".repeat(PROMPT_HISTORY_MAX_BYTES);
    assert!(history.record(&at_limit));
    assert_eq!(history.len(), 1);
}

#[test]
fn record_skips_consecutive_duplicate_and_keeps_non_consecutive_duplicate() {
    let mut history = PromptHistory::new();
    assert!(history.record("alpha"));
    // 相邻完全相同：跳过。
    assert!(!history.record("alpha"));
    assert!(history.record("beta"));
    // 非相邻重复：保留（对齐 opencode-v2 `isDuplicateEntry`）。
    assert!(history.record("alpha"));
    assert_eq!(
        history.entries(),
        &[
            PromptHistoryEntry::plain("alpha"),
            PromptHistoryEntry::plain("beta"),
            PromptHistoryEntry::plain("alpha"),
        ]
    );
    assert_eq!(history.len(), 3);
}

#[test]
fn record_does_not_dedup_same_text_with_different_spans() {
    let mut history = PromptHistory::new();
    let text = "@src/main.rs";
    assert!(history.record(text));
    let mut spans = TrackedSpans::default();
    spans.insert(0..text.len(), TrackedSpanKind::FileMention, text);
    // 文本相同但 spans 不同：不视为相邻重复。
    assert!(history.record_entry(text, &spans).is_some());
    assert_eq!(history.len(), 2);
    // 再次写入完全相同的 (text, spans)：跳过。
    assert!(history.record_entry(text, &spans).is_none());
    assert_eq!(history.len(), 2);
}

#[test]
fn record_caps_to_limit_dropping_oldest() {
    let mut history = PromptHistory::new();
    for index in 0..PROMPT_HISTORY_LIMIT + 5 {
        history.record(&format!("prompt {index}"));
    }
    assert_eq!(history.len(), PROMPT_HISTORY_LIMIT);
    // 最旧的 5 条被丢弃，末尾仍是最新一条。
    assert_eq!(history.get(0).map(|e| e.text.as_str()), Some("prompt 5"));
    assert_eq!(
        history
            .get(PROMPT_HISTORY_LIMIT - 1)
            .map(|e| e.text.as_str()),
        Some(format!("prompt {}", PROMPT_HISTORY_LIMIT + 4).as_str())
    );
}

#[test]
fn replace_all_keeps_input_order_and_consecutive_dedup() {
    let mut history = PromptHistory::new();
    history.record("stale");
    history.replace_all(vec![
        PromptHistoryEntry::plain("old"),
        PromptHistoryEntry::plain("old"),
        PromptHistoryEntry::plain("  spaced  "),
        PromptHistoryEntry::plain(""),
        PromptHistoryEntry::plain("new"),
        PromptHistoryEntry::plain("old"),
    ]);
    // 空白被丢弃；仅相邻重复合并，非相邻 "old" 保留。
    assert_eq!(
        history.entries(),
        &[
            PromptHistoryEntry::plain("old"),
            PromptHistoryEntry::plain("spaced"),
            PromptHistoryEntry::plain("new"),
            PromptHistoryEntry::plain("old"),
        ]
    );
}

#[test]
fn replace_all_with_empty_clears() {
    let mut history = PromptHistory::new();
    history.record("something");
    history.replace_all(Vec::new());
    assert!(history.is_empty());
}

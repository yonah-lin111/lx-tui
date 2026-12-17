//! 单元测试；仅测试构建编译。
use super::*;

fn record(id: i64, round_index: u32, status: PreviewStatus) -> PreviewItemRecord {
    PreviewItemRecord {
        id,
        session_id: "sess-1".into(),
        call_id: format!("call-{id}"),
        format: "grill_me".into(),
        round_index,
        title: "Review".into(),
        payload_json: "{}".into(),
        answers_json: None,
        status,
        created_at_ms: id * 1000,
        submitted_at_ms: None,
    }
}

#[test]
fn empty_records_return_none() {
    assert_eq!(format_preview_records(&[]), None);
}

#[test]
fn keeps_all_pending_and_only_latest_terminal() {
    let records = vec![
        record(1, 1, PreviewStatus::Submitted),
        record(2, 2, PreviewStatus::Cancelled),
        record(3, 3, PreviewStatus::Pending),
    ];
    let xml = format_preview_records(&records).expect("preview block");
    assert!(xml.contains("<previews>"));
    assert!(xml.contains("round=3 format=grill_me status=pending"));
    assert!(xml.contains("round=2 format=grill_me status=cancelled"));
    assert!(
        !xml.contains("round=1"),
        "older terminal rounds must not accumulate: {xml}"
    );
}

#[test]
fn submitted_only_records_return_none() {
    let records = vec![record(1, 1, PreviewStatus::Submitted)];
    assert_eq!(
        format_preview_records(&records),
        None,
        "normal submitted preview is already returned via <preview-result>"
    );
}

#[test]
fn single_cancelled_round_informs_model_not_to_wait() {
    let records = vec![record(5, 1, PreviewStatus::Cancelled)];
    let xml = format_preview_records(&records).expect("cancelled block");
    assert!(xml.contains("status=cancelled"));
    assert!(xml.contains("do not wait for submission"));
}

use super::*;

#[test]
fn parses_valid_grill_me_round_and_formats_submission() {
    let args = r#"{
        "format": "grill_me",
        "title": "Architecture Frontier",
        "questions": [
            {
                "id": "Q1",
                "title": "Persistence scope",
                "body": "Persist preview rounds in SQLite or memory?",
                "recommended": "Persist in SQLite bound to session_id",
                "example": "Survives restart and session resume",
                "options": ["SQLite", "Memory only"]
            },
            {
                "id": "Q2",
                "title": "Arrival UX",
                "body": "Show badge only or steal focus?",
                "recommended": "Badge only"
            }
        ]
    }"#;

    let payload = parse_arguments(args).expect("valid payload");
    let PreviewPayload::GrillMe(round) = payload;
    assert_eq!(round.title, "Architecture Frontier");
    assert_eq!(round.questions.len(), 2);
    assert_eq!(round.questions[0].options, vec!["SQLite", "Memory only"]);
    assert!(round.questions[1].example.is_none());

    let sub = PreviewSubmission {
        format: FORMAT_GRILL_ME.to_string(),
        round_index: 1,
        answers: vec![
            GrillMeAnswer {
                id: "Q1".to_string(),
                accepted_recommended: true,
                answer: "Persist in SQLite bound to session_id".to_string(),
            },
            GrillMeAnswer {
                id: "Q2".to_string(),
                accepted_recommended: false,
                answer: "Badge only, plus clickable tool card".to_string(),
            },
        ],
        notes: None,
    };
    let text = format_wakeup_report(&sub);
    assert!(text.contains("<preview-result round=\"1\" format=\"grill_me\" status=\"submitted\">"));
    assert!(text.contains("- Q1 [accepted recommended]: Persist in SQLite"));
    assert!(text.contains("- Q2: Badge only, plus clickable tool card"));
    assert!(!text.contains("<notes>"));
}

#[test]
fn rejects_unknown_format_duplicate_ids_and_unknown_fields() {
    let err = parse_arguments(r#"{"format":"unknown","questions":[]}"#).expect_err("bad format");
    assert!(err.message.contains("unsupported preview format"));

    let dup = r#"{
        "format": "grill_me",
        "questions": [
            {"id":"Q1","title":"t1","body":"b1","recommended":"r1"},
            {"id":"Q1","title":"t2","body":"b2","recommended":"r2"}
        ]
    }"#;
    let err = parse_arguments(dup).expect_err("dup id");
    assert!(err.message.contains("duplicate id"));

    let extra = r#"{
        "format": "grill_me",
        "extra": 123,
        "questions": [{"id":"Q1","title":"t1","body":"b1","recommended":"r1"}]
    }"#;
    let err = parse_arguments(extra).expect_err("unknown field");
    assert!(err.message.contains("unknown field"));
}

#[test]
fn format_report_for_ui_renders_numbered_titles_and_indented_multiline_answers() {
    let qs = vec![
        GrillMeQuestion {
            id: "Q1".to_string(),
            title: "Storage Engine".to_string(),
            body: "Choose DB".to_string(),
            recommended: "SQLite".to_string(),
            example: None,
            options: Vec::new(),
        },
        GrillMeQuestion {
            id: "Q2".to_string(),
            title: "Rewind Policy".to_string(),
            body: "How to handle rewind".to_string(),
            recommended: "Unlock".to_string(),
            example: None,
            options: Vec::new(),
        },
    ];
    let sub = PreviewSubmission {
        format: FORMAT_GRILL_ME.to_string(),
        round_index: 1,
        answers: vec![
            GrillMeAnswer {
                id: "Q1".to_string(),
                accepted_recommended: true,
                answer: "SQLite".to_string(),
            },
            GrillMeAnswer {
                id: "Q2".to_string(),
                accepted_recommended: false,
                answer: "Line one\nLine two".to_string(),
            },
        ],
        notes: None,
    };
    let ui = format_report_for_ui(&sub, Some(&qs));
    assert!(!ui.contains("submitted and locked read-only"));
    assert!(ui.contains("1. **Storage Engine**\n   ✓ SQLite *(Recommended)*"));
    assert!(ui.contains("2. **Rewind Policy**\n   ✓ Line one\n     Line two"));
    assert!(!ui.contains("Additional notes"));
}

#[test]
fn submission_notes_is_backward_compatible_and_formatted_in_wakeup_and_ui() {
    // 旧版无 `notes` 字段的 JSON 必须平滑反序列化为 `notes: None`。
    let legacy_json = r#"{"format":"grill_me","round_index":2,"answers":[{"id":"Q1","accepted_recommended":true,"answer":"A"}]}"#;
    let legacy: PreviewSubmission = serde_json::from_str(legacy_json).expect("legacy json");
    assert_eq!(legacy.notes, None);
    let reserialized = serde_json::to_string(&legacy).expect("serialize");
    assert!(!reserialized.contains("\"notes\""));

    // 携带多行补充说明时，唤醒报告与 UI 卡片均应准确呈现。
    let sub = PreviewSubmission {
        format: FORMAT_GRILL_ME.to_string(),
        round_index: 2,
        answers: vec![GrillMeAnswer {
            id: "Q1".to_string(),
            accepted_recommended: true,
            answer: "SQLite".to_string(),
        }],
        notes: Some("Keep zero schema migration.\nAlso update Web Skills tab.".to_string()),
    };
    let wakeup = format_wakeup_report(&sub);
    assert!(
        wakeup.contains("<notes>\nKeep zero schema migration.\nAlso update Web Skills tab.\n</notes>\n</preview-result>")
    );
    let ui = format_report_for_ui(&sub, None);
    assert!(
        ui.contains("**Additional notes**\n   Keep zero schema migration.\n   Also update Web Skills tab.")
    );
}

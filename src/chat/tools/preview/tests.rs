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
    };
    let text = format_for_model(&sub);
    assert!(text.contains("Preview round 1 (grill_me) submitted and locked read-only:"));
    assert!(text.contains("- Q1 [accepted recommended]: Persist in SQLite"));
    assert!(text.contains("- Q2: Badge only, plus clickable tool card"));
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

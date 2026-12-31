//! `ask` 参数校验与结果构造的纯函数测试。

use super::*;

/// 构造合法参数（单题、两选项）。
fn valid_json() -> String {
    serde_json::json!({
        "questions": [{
            "id": "layout",
            "header": "布局",
            "question": "侧栏用哪种布局？",
            "options": [
                {"label": "双栏", "description": "左侧列表、右侧正文。"},
                {"label": "单栏", "description": "全宽正文，切换靠快捷键。"}
            ]
        }]
    })
    .to_string()
}

/// 解析并断言成功。
fn parse_ok(json: &str) -> Vec<AskQuestion> {
    parse_arguments(json).expect("arguments must parse")
}

/// 解析并断言失败（返回错误文案）。
fn parse_err(json: &str) -> String {
    parse_arguments(json)
        .expect_err("arguments must be rejected")
        .message
}

/// 构造恰好 `bytes` 字节的 preview（用于测试字节上限）。
fn preview_of_bytes(bytes: usize) -> String {
    "x".repeat(bytes)
}

/// 单题 JSON：可指定题号相关字段。
fn question_json(id: &str, header: &str, question: &str, options: serde_json::Value) -> String {
    serde_json::json!({
        "questions": [{
            "id": id,
            "header": header,
            "question": question,
            "options": options,
        }]
    })
    .to_string()
}

// ===== 合法解析 =====

#[test]
fn parses_a_single_question_with_options() {
    let questions = parse_ok(&valid_json());
    assert_eq!(questions.len(), 1);
    let question = &questions[0];
    assert_eq!(question.id, "layout");
    assert_eq!(question.header, "布局");
    assert!(!question.multi_select);
    assert_eq!(question.options.len(), 2);
    assert_eq!(question.options[0].label, "双栏");
    assert_eq!(question.options[0].description, "左侧列表、右侧正文。");
    assert_eq!(question.options[0].preview, None);
}

#[test]
fn options_may_be_absent_or_empty_for_free_form_questions() {
    let absent = r#"{"questions":[{"id":"q","header":"问","question":"说说看？"}]}"#;
    assert!(parse_ok(absent)[0].options.is_empty());
    let empty = question_json("q", "问", "说说看？", serde_json::json!([]));
    assert!(parse_ok(&empty)[0].options.is_empty());
}

#[test]
fn accepts_one_and_four_options_and_three_questions() {
    for count in [1, 4] {
        let options: Vec<serde_json::Value> = (0..count)
            .map(
                |index| serde_json::json!({"label": format!("选项{index}"), "description": "说明"}),
            )
            .collect();
        let json = question_json("q", "问", "选哪个？", serde_json::json!(options));
        assert_eq!(parse_ok(&json)[0].options.len(), count);
    }
    let questions: Vec<serde_json::Value> = (0..MAX_ASK_QUESTIONS)
        .map(|index| {
            serde_json::json!({
                "id": format!("q{index}"),
                "header": "问",
                "question": "选哪个？",
            })
        })
        .collect();
    let json = serde_json::json!({"questions": questions}).to_string();
    assert_eq!(parse_ok(&json).len(), MAX_ASK_QUESTIONS);
}

#[test]
fn multi_select_and_preview_are_preserved_verbatim() {
    let preview = "┌──┐\n│  │\n└──┘";
    let json = serde_json::json!({
        "questions": [{
            "id": "q",
            "header": "问",
            "question": "选哪个？",
            "multi_select": true,
            "options": [{"label": "A", "description": "说明", "preview": preview}]
        }]
    })
    .to_string();
    let question = &parse_ok(&json)[0];
    assert!(question.multi_select);
    assert_eq!(question.options[0].preview.as_deref(), Some(preview));
}

#[test]
fn tabs_and_newlines_are_accepted_but_other_control_characters_are_not() {
    let allowed = question_json("q", "问", "第一行\n第二行\t制表", serde_json::json!([]));
    assert!(parse_ok(&allowed)[0].question.contains('\t'));

    let rejected = question_json("q", "问", "有\u{7}铃声", serde_json::json!([]));
    let message = parse_err(&rejected);
    assert!(message.contains("control character"), "{message}");
}

#[test]
fn wide_characters_fit_the_character_limits() {
    // 12 个宽字符恰好等于 header 上限（按字符而非字节计）。
    let header: String = "宽".repeat(MAX_ASK_HEADER_CHARS);
    let json = question_json("q", &header, "问", serde_json::json!([]));
    assert_eq!(
        parse_ok(&json)[0].header.chars().count(),
        MAX_ASK_HEADER_CHARS
    );
}

// ===== 拒绝规则 =====

#[test]
fn rejects_non_object_and_missing_questions() {
    assert!(parse_err("[]").contains("must be a JSON object"));
    assert!(parse_err("{}").contains("missing required argument 'questions'"));
    assert!(parse_err("{not json").contains("not valid JSON"));
    assert!(parse_err("   ").contains("must be a JSON object"));
}

#[test]
fn rejects_unknown_top_level_field() {
    let json = serde_json::json!({"questions": [], "extra": 1}).to_string();
    let message = parse_err(&json);
    assert!(message.contains("unknown argument 'extra'"), "{message}");
}

#[test]
fn rejects_empty_and_oversized_question_lists() {
    let expected = format!("ask requires 1 to {MAX_ASK_QUESTIONS} questions");
    assert!(parse_err(r#"{"questions":[]}"#).contains(&expected));

    let questions: Vec<serde_json::Value> = (0..=MAX_ASK_QUESTIONS)
        .map(|index| {
            serde_json::json!({"id": format!("q{index}"), "header": "问", "question": "问"})
        })
        .collect();
    let json = serde_json::json!({"questions": questions}).to_string();
    assert!(parse_err(&json).contains(&expected));
}

#[test]
fn rejects_non_array_questions_and_non_object_entries() {
    assert!(parse_err(r#"{"questions":"x"}"#).contains("'questions' must be an array"));
    let json = serde_json::json!({"questions": ["x"]}).to_string();
    assert!(parse_err(&json).contains("question 1 must be an object"));
}

#[test]
fn rejects_missing_required_question_fields() {
    for field in ["header", "question"] {
        let mut entry = serde_json::json!({
            "id": "q",
            "header": "问",
            "question": "问？",
        });
        entry.as_object_mut().expect("object").remove(field);
        let json = serde_json::json!({"questions": [entry]}).to_string();
        let message = parse_err(&json);
        assert!(
            message.contains(&format!("missing required field \"{field}\"")),
            "{message}"
        );
    }
}

#[test]
fn optional_id_and_option_description_are_accepted_and_auto_resolved() {
    // 复现 sess-18f334f23c485c28-37f：省略 description、省略 id 或显式传 null 均应合法。
    let json = serde_json::json!({
        "questions": [
            {
                "header": "策略",
                "question": "选择方案？",
                "options": [
                    {"label": "尽快执行并接受中等风险"},
                    {"label": "稳妥推进并优先保证可回滚", "description": null, "preview": null}
                ]
            },
            {
                "id": "q2",
                "header": "保留 id",
                "question": "显式占用 q2？",
                "multi_select": null,
                "options": null
            },
            {
                "id": "   ",
                "header": "空白 id",
                "question": "自动跳过已占用的 q2？",
                "options": []
            }
        ]
    })
    .to_string();
    let parsed = parse_ok(&json);
    assert_eq!(parsed.len(), 3);
    assert_eq!(parsed[0].id, "q1");
    assert_eq!(parsed[0].options[0].description, "");
    assert_eq!(parsed[0].options[1].description, "");
    assert_eq!(parsed[0].options[1].preview, None);
    assert_eq!(parsed[1].id, "q2");
    assert!(!parsed[1].multi_select);
    assert!(parsed[1].options.is_empty());
    assert_eq!(parsed[2].id, "q3");
}

#[test]
fn rejects_wrong_types_and_unknown_question_fields() {
    let json = serde_json::json!({"questions": [{"id": 1, "header": "问", "question": "问？"}]})
        .to_string();
    assert!(parse_err(&json).contains("\"id\" must be a string"));

    let json = serde_json::json!({
        "questions": [{"id": "q", "header": "问", "question": "问？", "extra": true}]
    })
    .to_string();
    assert!(parse_err(&json).contains("unknown field 'extra'"));

    let json = serde_json::json!({
        "questions": [{"id": "q", "header": "问", "question": "问？", "multi_select": "yes"}]
    })
    .to_string();
    assert!(parse_err(&json).contains("\"multi_select\" must be a boolean"));
}

#[test]
fn rejects_bad_option_shapes() {
    let json = serde_json::json!({
        "questions": [{"id": "q", "header": "问", "question": "问？", "options": "x"}]
    })
    .to_string();
    assert!(parse_err(&json).contains("\"options\" must be an array"));

    let json = serde_json::json!({
        "questions": [{"id": "q", "header": "问", "question": "问？", "options": [1]}]
    })
    .to_string();
    assert!(parse_err(&json).contains("option 1 must be an object"));

    let json = serde_json::json!({
        "questions": [{"id": "q", "header": "问", "question": "问？",
                       "options": [{"label": "A", "description": 123}]}]
    })
    .to_string();
    assert!(parse_err(&json).contains("\"description\" must be a string"));

    let json = serde_json::json!({
        "questions": [{"id": "q", "header": "问", "question": "问？",
                       "options": [{"label": "A", "description": "d", "extra": 1}]}]
    })
    .to_string();
    assert!(parse_err(&json).contains("unknown field 'extra'"));

    let preview_not_string = serde_json::json!({
        "questions": [{"id": "q", "header": "问", "question": "问？",
                       "options": [{"label": "A", "description": "d", "preview": 1}]}]
    })
    .to_string();
    assert!(parse_err(&preview_not_string).contains("\"preview\" must be a string"));
}

#[test]
fn rejects_more_than_four_options() {
    let options: Vec<serde_json::Value> = (0..=MAX_ASK_OPTIONS)
        .map(|index| serde_json::json!({"label": format!("O{index}"), "description": "d"}))
        .collect();
    let json = question_json("q", "问", "问？", serde_json::json!(options));
    assert!(parse_err(&json).contains("at most 4 options"));
}

#[test]
fn rejects_duplicate_and_malformed_ids() {
    let json = serde_json::json!({
        "questions": [
            {"id": "same", "header": "一", "question": "问？"},
            {"id": "same", "header": "二", "question": "问？"}
        ]
    })
    .to_string();
    assert!(parse_err(&json).contains("duplicate question id \"same\""));

    for ok_id in ["Q1", "with-dash", "snake_case_2"] {
        let json = question_json(ok_id, "问", "问？", serde_json::json!([]));
        assert_eq!(parse_ok(&json)[0].id, ok_id);
    }
    for bad in ["空格", "bad/id", "a b"] {
        let json = question_json(bad, "问", "问？", serde_json::json!([]));
        let message = parse_err(&json);
        assert!(
            message.contains("ASCII letters, digits, underscores, or hyphens"),
            "{bad}: {message}"
        );
    }
}

#[test]
fn rejects_duplicate_option_labels_case_sensitively() {
    let json = serde_json::json!({
        "questions": [{"id": "q", "header": "问", "question": "问？",
            "options": [
                {"label": "A", "description": "d"},
                {"label": "A", "description": "d"}
            ]}]
    })
    .to_string();
    assert!(parse_err(&json).contains("duplicate option label \"A\""));

    // 大小写敏感：`A` 与 `a` 是两个不同标签。
    let json = serde_json::json!({
        "questions": [{"id": "q", "header": "问", "question": "问？",
            "options": [
                {"label": "A", "description": "d"},
                {"label": "a", "description": "d"}
            ]}]
    })
    .to_string();
    assert_eq!(parse_ok(&json)[0].options.len(), 2);
}

#[test]
fn character_limits_are_enforced_at_the_boundary() {
    let exact_header: String = "h".repeat(MAX_ASK_HEADER_CHARS);
    let over_header: String = "h".repeat(MAX_ASK_HEADER_CHARS + 1);
    let json = question_json("q", &exact_header, "问？", serde_json::json!([]));
    parse_ok(&json);
    let json = question_json("q", &over_header, "问？", serde_json::json!([]));
    let message = parse_err(&json);
    assert!(
        message.contains(&format!(
            "\"header\" is longer than {MAX_ASK_HEADER_CHARS} characters"
        )),
        "{message}"
    );

    let exact_question: String = "q".repeat(MAX_ASK_QUESTION_CHARS);
    let over_question: String = "q".repeat(MAX_ASK_QUESTION_CHARS + 1);
    let json = question_json("q", "问", &exact_question, serde_json::json!([]));
    parse_ok(&json);
    let json = question_json("q", "问", &over_question, serde_json::json!([]));
    assert!(parse_err(&json).contains(&format!(
        "\"question\" is longer than {MAX_ASK_QUESTION_CHARS} characters"
    )));

    let exact_label: String = "l".repeat(MAX_ASK_LABEL_CHARS);
    let over_label: String = "l".repeat(MAX_ASK_LABEL_CHARS + 1);
    let options = serde_json::json!([{"label": exact_label, "description": "d"}]);
    let json = question_json("q", "问", "问？", options);
    parse_ok(&json);
    let options = serde_json::json!([{"label": over_label, "description": "d"}]);
    let json = question_json("q", "问", "问？", options);
    assert!(parse_err(&json).contains(&format!(
        "\"label\" is longer than {MAX_ASK_LABEL_CHARS} characters"
    )));

    let exact_desc: String = "d".repeat(MAX_ASK_DESC_CHARS);
    let over_desc: String = "d".repeat(MAX_ASK_DESC_CHARS + 1);
    let options = serde_json::json!([{"label": "A", "description": exact_desc}]);
    let json = question_json("q", "问", "问？", options);
    parse_ok(&json);
    let options = serde_json::json!([{"label": "A", "description": over_desc}]);
    let json = question_json("q", "问", "问？", options);
    assert!(parse_err(&json).contains(&format!(
        "\"description\" is longer than {MAX_ASK_DESC_CHARS} characters"
    )));

    let exact_id: String = "i".repeat(MAX_ASK_ID_CHARS);
    let over_id: String = "i".repeat(MAX_ASK_ID_CHARS + 1);
    let json = question_json(&exact_id, "问", "问？", serde_json::json!([]));
    parse_ok(&json);
    let json = question_json(&over_id, "问", "问？", serde_json::json!([]));
    assert!(parse_err(&json).contains(&format!(
        "\"id\" is longer than {MAX_ASK_ID_CHARS} characters"
    )));
}

#[test]
fn accepts_natural_chinese_headers_descriptions_and_four_questions() {
    let header_14 = "子代理并行完成唤醒策略选择配置"; // 14 个中文字符（旧上限 12 会误拒）
    let desc_260 = "保留当前会话上下文并按照已审定的设计文档路径逐步实施改造，确保每一步都编写对应的单元测试和回归用例进行验证。".repeat(5);
    assert!(header_14.chars().count() > 12 && header_14.chars().count() <= MAX_ASK_HEADER_CHARS);
    assert!(desc_260.chars().count() > 200 && desc_260.chars().count() <= MAX_ASK_DESC_CHARS);
    let questions: Vec<serde_json::Value> = (0..4)
        .map(|index| {
            serde_json::json!({
                "id": format!("q_{index}"),
                "header": header_14,
                "question": "请确认本模块的实现细节与验收口径？",
                "options": [
                    { "label": "按推荐方案执行 (Recommended)", "description": desc_260 }
                ]
            })
        })
        .collect();
    let parsed = parse_ok(&serde_json::json!({"questions": questions}).to_string());
    assert_eq!(parsed.len(), 4);
    assert_eq!(parsed[0].header, header_14);
}

#[test]
fn preview_limits_are_enforced() {
    // 恰好 MAX_ASK_PREVIEW_BYTES 字节合法，+1 拒绝；不对行数或单行长度硬拦截。
    let exact = preview_of_bytes(MAX_ASK_PREVIEW_BYTES);
    assert_eq!(exact.len(), MAX_ASK_PREVIEW_BYTES);
    let options = serde_json::json!([{"label": "A", "description": "d", "preview": exact}]);
    parse_ok(&question_json("q", "问", "问？", options));
    let over = preview_of_bytes(MAX_ASK_PREVIEW_BYTES + 1);
    let options = serde_json::json!([{"label": "A", "description": "d", "preview": over}]);
    let message = parse_err(&question_json("q", "问", "问？", options));
    assert!(
        message.contains(&format!("preview exceeds {MAX_ASK_PREVIEW_BYTES} bytes")),
        "{message}"
    );

    // 超过旧 80 行或单行超 500 字符的 Markdown 预览只要在字节上限内必须放行。
    let many_lines = vec!["- item"; 120].join("\n");
    let options = serde_json::json!([{"label": "A", "preview": many_lines}]);
    parse_ok(&question_json("q", "问", "问？", options));
    let long_single_line = "x".repeat(700);
    let options = serde_json::json!([{"label": "A", "preview": long_single_line}]);
    parse_ok(&question_json("q", "问", "问？", options));
}

#[test]
fn preview_total_bytes_are_capped_across_the_whole_call() {
    // 每题 4 个选项、每条 preview 约 5 KiB：单条合法，16 条合计约 80 KiB 超 64 KiB。
    let preview = "x".repeat(5 * 1024);
    let options: Vec<serde_json::Value> = (0..MAX_ASK_OPTIONS)
        .map(|index| {
            serde_json::json!({"label": format!("O{index}"), "description": "d", "preview": preview})
        })
        .collect();
    let questions: Vec<serde_json::Value> = (0..MAX_ASK_QUESTIONS)
        .map(|index| {
            serde_json::json!({
                "id": format!("q{index}"),
                "header": "问",
                "question": "问？",
                "options": options,
            })
        })
        .collect();
    let json = serde_json::json!({"questions": questions}).to_string();
    let message = parse_err(&json);
    assert!(
        message.contains(&format!("{MAX_ASK_PREVIEW_TOTAL_BYTES} bytes in total")),
        "{message}"
    );
}

#[test]
fn oversized_question_text_is_rejected_before_scanning_characters() {
    // 1 MiB 输入：长度检查立即拒绝（不逐字符扫描），并给出稳定文案。
    let huge = "q".repeat(1024 * 1024);
    let json = question_json("q", "问", &huge, serde_json::json!([]));
    let message = parse_err(&json);
    assert!(message.contains(&format!(
        "\"question\" is longer than {MAX_ASK_QUESTION_CHARS} characters"
    )));
}

// ===== answered_result =====

fn question(id: &str, header: &str) -> AskQuestion {
    AskQuestion {
        id: id.to_string(),
        header: header.to_string(),
        question: format!("{header}的问题？"),
        multi_select: false,
        options: Vec::new(),
    }
}

#[test]
fn answered_result_follows_question_order() {
    let questions = vec![question("a", "一"), question("b", "二")];
    let mut answers = AskAnswers::new();
    answers.insert("b".into(), vec!["B".into()]);
    answers.insert("a".into(), vec!["A".into()]);
    let submission = AskSubmission::from_answers(answers);
    let ToolExecutionResult::Ask(result) = answered_result(&questions, &submission) else {
        panic!("expected ask result");
    };
    let questions = result.questions;
    assert_eq!(
        questions.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    assert_eq!(questions[0].answers, vec!["A"]);
    assert_eq!(questions[1].answers, vec!["B"]);
    assert_eq!(questions[0].header, "一");
    assert_eq!(questions[0].question, "一的问题？");
    assert!(result.overall_note.is_none());
}

#[test]
fn answered_result_dedupes_keeping_first_occurrence() {
    let questions = vec![question("a", "一")];
    let mut answers = AskAnswers::new();
    answers.insert("a".into(), vec!["A".into(), "B".into(), "A".into()]);
    let submission = AskSubmission::from_answers(answers);
    let ToolExecutionResult::Ask(result) = answered_result(&questions, &submission) else {
        panic!("expected ask result");
    };
    assert_eq!(result.questions[0].answers, vec!["A", "B"]);
}

#[test]
fn answered_result_keeps_custom_text_last() {
    let questions = vec![question("a", "一")];
    let mut answers = AskAnswers::new();
    // 客户端约定：勾选项在前，手写文本在最后。
    answers.insert(
        "a".into(),
        vec!["A".into(), "自己写一版".into(), "B".into()],
    );
    let submission = AskSubmission::from_answers(answers);
    let ToolExecutionResult::Ask(result) = answered_result(&questions, &submission) else {
        panic!("expected ask result");
    };
    assert_eq!(
        result.questions[0].answers.last().map(String::as_str),
        Some("B")
    );
    assert_eq!(
        result.questions[0].answers.len(),
        3,
        "手写文本原样保留，不参与重排"
    );
}

#[test]
fn answered_result_missing_id_is_empty_not_fabricated() {
    let questions = vec![question("a", "一")];
    let submission = AskSubmission::default();
    let ToolExecutionResult::Ask(result) = answered_result(&questions, &submission) else {
        panic!("expected ask result");
    };
    assert!(result.questions[0].answers.is_empty());
}

#[test]
fn answered_result_carries_trimmed_notes_and_overall_note() {
    let questions = vec![question("a", "一"), question("b", "二")];
    let mut answers = AskAnswers::new();
    answers.insert("a".into(), vec!["A".into()]);
    answers.insert("b".into(), vec!["B".into()]);
    let mut notes = std::collections::BTreeMap::new();
    notes.insert("a".to_string(), "  keep API  ".to_string());
    notes.insert("b".to_string(), "   ".to_string());
    let submission = AskSubmission {
        answers,
        notes,
        overall_note: Some("  prioritize minimal diff  ".into()),
    };
    let ToolExecutionResult::Ask(result) = answered_result(&questions, &submission) else {
        panic!("expected ask result");
    };
    assert_eq!(result.questions[0].note.as_deref(), Some("keep API"));
    assert!(result.questions[1].note.is_none());
    assert_eq!(
        result.overall_note.as_deref(),
        Some("prioritize minimal diff")
    );
}

// ===== ask_async =====

#[test]
fn parse_async_arguments_shares_ask_validation() {
    let questions = parse_async_arguments(&valid_json()).expect("async arguments parse");
    assert_eq!(questions.len(), 1);
    assert!(parse_async_arguments(r#"{"questions":[]}"#).is_err());
    assert!(parse_async_arguments("not json").is_err());
    assert!(parse_async_arguments(r#"{"questions":[{"header":"h"}]}"#).is_err());
}

#[test]
fn async_accepted_result_formats_accepted_and_keeps_questions_in_storage() {
    let questions = parse_async_arguments(&valid_json()).expect("parse");
    let result = async_accepted_result(&questions, "call-async-1");
    assert_eq!(
        crate::chat::tools::format_for_model(&result),
        "{\"accepted\":true}"
    );
    let json = crate::chat::tools::to_result_json(&result).expect("result json");
    let value: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert_eq!(value["tool"], "ask_async");
    assert_eq!(value["accepted"], true);
    assert_eq!(value["call_id"], "call-async-1");
    assert_eq!(value["questions"][0]["id"], "layout");
    assert_eq!(value["questions"][0]["answers"], serde_json::json!([]));
}

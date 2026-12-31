//! `WorkMode`、Plan 绑定文档路径校验与提案参数解析单元测试。

use super::*;

#[test]
fn work_mode_parse_rejects_unknown_values() {
    assert_eq!(WorkMode::parse("build"), Some(WorkMode::Build));
    assert_eq!(WorkMode::parse("plan"), Some(WorkMode::Plan));
    assert_eq!(WorkMode::parse("  plan  "), Some(WorkMode::Plan));
    assert_eq!(WorkMode::parse(""), None);
    assert_eq!(WorkMode::parse("Build"), None);
    assert_eq!(WorkMode::parse("auto"), None);
}

#[test]
fn request_build_rejects_approved_field_and_requires_body() {
    let err = parse_request_build_args(r#"{"title":"Ship","proposal":"Plan","approved":true}"#)
        .expect_err("must reject approved field");
    assert!(err.contains("unknown request_build field"));

    let err = parse_request_build_args(r#"{"title":"Ship"}"#)
        .expect_err("must require proposal or files");
    assert!(err.contains("proposal") || err.contains("files"));

    let parsed = parse_request_build_args(
        r#"{"title":"Plan v2","files":["docs/feature/x/design.md","docs/feature/x/task.md"]}"#,
    )
    .expect("valid request_build");
    assert_eq!(parsed.title, "Plan v2");
    assert_eq!(
        parsed.files,
        vec!["docs/feature/x/design.md", "docs/feature/x/task.md"]
    );
}

#[test]
fn bound_doc_normalization_rejects_traversal_code_and_protected_files() {
    assert_eq!(
        normalize_plan_doc_relative("docs/feature/a/design.md").expect("valid"),
        "docs/feature/a/design.md"
    );
    assert!(normalize_plan_doc_relative("../outside.md").is_err());
    assert!(normalize_plan_doc_relative("/abs/path.md").is_err());
    assert!(normalize_plan_doc_relative("AGENTS.md").is_err());
    assert!(normalize_plan_doc_relative("src/main.rs").is_err());
    assert!(normalize_plan_doc_relative(".git/config.md").is_err());
    assert!(normalize_plan_doc_relative("scripts/run.sh").is_err());
}

#[test]
fn verify_bound_documents_and_plan_path_gate_enforce_exact_files() {
    let root = std::env::temp_dir().join(format!("lx-work-mode-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let doc_dir = root.join("docs/feature/demo");
    std::fs::create_dir_all(&doc_dir).expect("mkdir");
    let bound = vec![
        "docs/feature/demo/design.md".to_string(),
        "docs/feature/demo/task.md".to_string(),
    ];

    // 尚未创建时也允许写入绑定路径，但拒绝其他文件（如 src/lib.rs 或另一篇 .md）。
    assert!(is_path_allowed_in_plan(
        &root,
        Path::new("docs/feature/demo/design.md"),
        &bound
    ));
    assert!(!is_path_allowed_in_plan(
        &root,
        Path::new("src/lib.rs"),
        &bound
    ));
    assert!(!is_path_allowed_in_plan(
        &root,
        Path::new("docs/feature/other/design.md"),
        &bound
    ));

    // 缺少任一绑定文件或文件为空时，verify_bound_documents 必须拒绝。
    assert!(verify_bound_documents(&root, &bound).is_err());
    std::fs::write(doc_dir.join("design.md"), "# Design\n").expect("write design");
    std::fs::write(doc_dir.join("task.md"), "   \n").expect("write empty task");
    assert!(verify_bound_documents(&root, &bound).is_err());

    std::fs::write(doc_dir.join("task.md"), "# Task\n- [ ] step 1\n").expect("write task");
    let v1 = verify_bound_documents(&root, &bound).expect("verified v1");
    assert_eq!(v1.len(), 2);
    let body_v1 = ReviewBody::Documents { files: v1 };

    // 修改 task.md 后内容版本必须变化，确保旧批准失效。
    std::fs::write(
        doc_dir.join("task.md"),
        "# Task\n- [ ] step 1\n- [ ] step 2\n",
    )
    .expect("revise task");
    let v2 = verify_bound_documents(&root, &bound).expect("verified v2");
    let body_v2 = ReviewBody::Documents { files: v2 };
    assert_ne!(body_v1.content_version(), body_v2.content_version());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn render_plan_mode_context_and_merge_bound_docs_cover_empty_and_bound_states() {
    let empty_ctx = render_plan_mode_context(&[]);
    assert!(empty_ctx.contains("<plan_mode>"));
    assert!(empty_ctx.contains("Bound writable plan documents: none."));
    assert!(empty_ctx.contains("enter_plan"));
    assert!(empty_ctx.contains("request_build"));

    let bound = vec![
        "docs/feature/smoke-plan/design.md".to_string(),
        "docs/feature/smoke-plan/task.md".to_string(),
    ];
    let bound_ctx = render_plan_mode_context(&bound);
    assert!(bound_ctx.contains("docs/feature/smoke-plan/design.md"));
    assert!(bound_ctx.contains("docs/feature/smoke-plan/task.md"));
    assert!(bound_ctx.contains("ONLY files you may write or edit"));

    let merged = merge_bound_docs(
        &["docs/feature/smoke-plan/design.md".into()],
        &[
            "docs/feature/smoke-plan/design.md".into(),
            "docs/feature/smoke-plan/task.md".into(),
        ],
    )
    .expect("merge dedupes");
    assert_eq!(merged, bound);

    let too_many: Vec<String> = (0..=MAX_BOUND_PLAN_DOCS)
        .map(|i| format!("docs/p{i}.md"))
        .collect();
    assert!(merge_bound_docs(&[], &too_many).is_err());
}

#[test]
fn build_approved_execution_prompt_includes_docs_proposal_and_custom_message() {
    let docs_body = ReviewBody::Documents {
        files: vec![
            ReviewedFile {
                path: "docs/feature/demo/design.md".into(),
                sha256: "aaa".into(),
                bytes: 100,
            },
            ReviewedFile {
                path: "docs/feature/demo/task.md".into(),
                sha256: "bbb".into(),
                bytes: 200,
            },
        ],
    };
    let compacted_prompt = build_approved_execution_prompt(
        "Demo plan",
        &docs_body,
        "1234567890abcdef",
        Some("Start with Phase 1"),
        true,
    );
    assert!(compacted_prompt.starts_with("<build_approved "));
    assert!(compacted_prompt.ends_with("</build_approved>"));
    assert!(compacted_prompt.contains("Approved after compacting context."));
    assert!(compacted_prompt.contains("Reviewed plan title: Demo plan (v:12345678)"));
    assert!(compacted_prompt.contains("- docs/feature/demo/design.md"));
    assert!(compacted_prompt.contains("- docs/feature/demo/task.md"));
    assert!(compacted_prompt.contains("Additional user instructions:\nStart with Phase 1"));

    let parsed = parse_build_approved_prompt(&compacted_prompt).expect("parse compacted");
    assert!(parsed.compacted);
    assert_eq!(parsed.version.as_deref(), Some("12345678"));
    assert_eq!(parsed.title.as_deref(), Some("Demo plan"));
    assert_eq!(
        parsed.docs,
        vec!["docs/feature/demo/design.md", "docs/feature/demo/task.md"]
    );
    assert_eq!(parsed.user_note.as_deref(), Some("Start with Phase 1"));
    assert!(!parsed.prompt_body.contains("<build_approved"));

    let proposal_body = ReviewBody::Proposal {
        text: "Step 1: edit src/lib.rs\nStep 2: run tests".into(),
    };
    let direct_prompt =
        build_approved_execution_prompt("Inline plan", &proposal_body, "deadbeefcafe", None, false);
    assert!(is_build_approved_prompt(&direct_prompt));
    assert!(
        direct_prompt
            .contains("Approved. Proceed with implementing the reviewed plan in Build mode.")
    );
    assert!(direct_prompt.contains("Reviewed plan proposal:\nStep 1: edit src/lib.rs"));
    assert!(!direct_prompt.contains("Additional user instructions"));

    let parsed_direct = parse_build_approved_prompt(&direct_prompt).expect("parse direct");
    assert!(!parsed_direct.compacted);
    assert_eq!(parsed_direct.version.as_deref(), Some("deadbeef"));
    assert_eq!(parsed_direct.title.as_deref(), Some("Inline plan"));
    assert!(parsed_direct.docs.is_empty());
    assert_eq!(parsed_direct.user_note, None);
    assert!(!is_build_approved_prompt("Approved. Regular user text."));
}

#[test]
fn build_review_panel_dynamically_orders_compact_option_by_context_usage() {
    use crate::app::state::lx::work_mode::{
        BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT, BuildReviewOptionKind, BuildReviewPanel,
    };

    let req = BuildReviewRequest {
        request_id: "rev-1".into(),
        session_id: "sess-1".into(),
        epoch: 1,
        title: "Feature plan".into(),
        body: ReviewBody::Proposal {
            text: "Implement feature".into(),
        },
        content_version: "12345678abcdef".into(),
    };

    // None 与 < 40%：Approve 排第 1，Compact 排第 2。
    let panel_none = BuildReviewPanel::for_review_with_usage(req.clone(), None);
    assert_eq!(
        panel_none.options[0].kind,
        BuildReviewOptionKind::ApproveAndBuild
    );
    assert_eq!(
        panel_none.options[1].kind,
        BuildReviewOptionKind::CompactAndBuild
    );
    assert_eq!(panel_none.options[1].label, "Compact context and build");

    let panel_low = BuildReviewPanel::for_review_with_usage(
        req.clone(),
        Some(BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT - 1),
    );
    assert_eq!(
        panel_low.options[0].kind,
        BuildReviewOptionKind::ApproveAndBuild
    );
    assert_eq!(
        panel_low.options[1].kind,
        BuildReviewOptionKind::CompactAndBuild
    );
    assert_eq!(
        panel_low.options[1].label,
        "Compact context (39% used) and build"
    );

    // >= 40%：Compact 动态置顶第 1（默认高亮），Approve 排第 2，Switch to Build only 排第 3，StayInPlan 排第 4。
    let panel_threshold =
        BuildReviewPanel::for_review_with_usage(req, Some(BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT));
    assert_eq!(panel_threshold.options.len(), 4);
    assert_eq!(
        panel_threshold.options[0].kind,
        BuildReviewOptionKind::CompactAndBuild
    );
    assert_eq!(
        panel_threshold.options[1].kind,
        BuildReviewOptionKind::ApproveAndBuild
    );
    assert_eq!(
        panel_threshold.options[2].kind,
        BuildReviewOptionKind::ReturnToBuildEmpty
    );
    assert_eq!(
        panel_threshold.options[3].kind,
        BuildReviewOptionKind::StayInPlan
    );
    assert_eq!(
        panel_threshold.options[0].label,
        "Compact context (40% used) and build"
    );
}

#[test]
fn plan_context_panel_and_execution_prompt_support_qa_without_formal_review() {
    use crate::app::state::lx::work_mode::{
        BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT, BuildReviewOptionKind, BuildReviewPanel,
    };

    let low = BuildReviewPanel::for_plan_context_with_usage(&[], Some(25));
    assert!(!low.is_empty_plan());
    assert_eq!(low.options.len(), 4);
    assert_eq!(
        low.options[0].kind,
        BuildReviewOptionKind::BuildFromPlanContext
    );
    assert_eq!(
        low.options[1].kind,
        BuildReviewOptionKind::CompactAndBuildFromPlanContext
    );
    assert_eq!(
        low.options[2].kind,
        BuildReviewOptionKind::ReturnToBuildEmpty
    );
    assert_eq!(low.options[3].kind, BuildReviewOptionKind::StayInPlan);

    let docs = vec!["docs/feature/demo/design.md".to_string()];
    let high = BuildReviewPanel::for_plan_context_with_usage(
        &docs,
        Some(BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT),
    );
    assert_eq!(
        high.options[0].kind,
        BuildReviewOptionKind::CompactAndBuildFromPlanContext
    );
    assert_eq!(
        high.options[1].kind,
        BuildReviewOptionKind::BuildFromPlanContext
    );
    assert!(high.header_meta.contains("unsubmitted"));
    assert!(
        high.context_lines
            .iter()
            .any(|(_, v)| v.contains("docs/feature/demo/design.md"))
    );

    let empty = BuildReviewPanel::for_empty_plan();
    assert!(empty.is_empty_plan());
    assert_eq!(empty.options.len(), 2);

    let prompt = build_plan_context_execution_prompt(&docs, Some("Prioritize core parser"), true);
    let parsed = parse_build_approved_prompt(&prompt).expect("parses as build_approved card");
    assert!(parsed.compacted);
    assert_eq!(parsed.docs, docs);
    assert_eq!(parsed.user_note.as_deref(), Some("Prioritize core parser"));
}

#[test]
fn render_plan_review_superseded_context_wraps_system_tag() {
    let ctx = render_plan_review_superseded_context("Refactor plan");
    assert!(ctx.starts_with("<plan_review_superseded>"));
    assert!(ctx.ends_with("</plan_review_superseded>"));
    assert!(ctx.contains("Refactor plan"));
    assert!(ctx.contains("request_build"));

    let plan_ctx = render_plan_mode_context(&[]);
    assert!(plan_ctx.contains("update_todo"));
    assert!(plan_ctx.contains("disabled in Plan mode"));
    assert!(plan_ctx.contains("Q&A discussion converges"));
    assert!(plan_ctx.contains("proactively call `request_build`"));
    assert!(plan_ctx.contains(
        "Plan mode disables `exec_command` and `write_stdin`, even for read-only commands."
    ));
    assert!(plan_ctx.contains("`inspect_command`"));

    // 当 inspect_command 在设置中被禁用时，Allowed actions 不再推荐 inspect_command。
    let mut cfg = crate::config::plan_mode::PlanModeConfig::default();
    cfg.enabled_builtin_tools.remove("inspect_command");
    let snap = crate::mcp::McpToolSnapshot::default();
    let disabled_ctx = render_plan_mode_context_with_tools(&[], &cfg, &snap);
    let allowed_line = disabled_ctx
        .lines()
        .find(|line| line.starts_with("Allowed actions:"))
        .expect("allowed actions line");
    assert!(
        !allowed_line.contains("inspect_command"),
        "disabled inspect_command must not be recommended: {allowed_line}"
    );
}

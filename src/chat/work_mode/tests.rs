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

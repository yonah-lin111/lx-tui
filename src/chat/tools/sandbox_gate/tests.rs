//! `chat::tools::sandbox_gate` 测试：模式、边界、保护路径与写工具集成。

use std::path::{Path, PathBuf};

use super::*;
use crate::chat::sandbox::SandboxPlan;
use crate::chat::tools::types::ToolExecutionResult;
use crate::config::sandbox::{SandboxMode, SandboxSettings};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-gate-{}-{label}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    crate::platform::sandbox::roots::normalize_path(
        &std::fs::canonicalize(&dir).expect("canonical temp dir"),
    )
}

fn ctx(dir: &Path, mode: SandboxMode) -> ToolContext {
    let settings = SandboxSettings {
        mode,
        ..SandboxSettings::default()
    };
    let plan = SandboxPlan::for_turn(&settings, dir);
    ToolContext::new(dir.to_path_buf()).with_sandbox(plan.policy_view())
}

#[test]
fn read_only_rejects_all_writes() {
    let dir = temp_dir("readonly");
    let ctx = ctx(&dir, SandboxMode::ReadOnly);
    let failure = ensure_writable(&ctx, &[&dir.join("x.txt")]).expect_err("denied");
    assert_eq!(
        failure.code,
        crate::chat::tools::ToolErrorCode::SandboxDenied
    );
    assert!(failure.message.contains("read-only"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn workspace_write_allows_inside_and_rejects_outside() {
    let dir = temp_dir("workspace");
    let ctx = ctx(&dir, SandboxMode::WorkspaceWrite);
    ensure_writable(&ctx, &[&dir.join("a").join("b.txt")]).expect("inside");
    // `$HOME` 通常不在 cwd/TMPDIR//tmp 之内。
    if let Some(home) = std::env::var_os("HOME") {
        let outside = PathBuf::from(home).join("lx-sandbox-gate-outside.txt");
        let failure = ensure_writable(&ctx, &[&outside]).expect_err("outside rejected");
        assert_eq!(
            failure.code,
            crate::chat::tools::ToolErrorCode::SandboxDenied
        );
        assert!(
            failure.message.contains("outside the writable roots")
                && failure.message.contains("change_directory"),
            "unexpected outside error message: {}",
            failure.message
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn protected_git_path_is_rejected_but_sibling_prefix_is_not() {
    let dir = temp_dir("protected");
    std::fs::create_dir_all(dir.join(".git")).expect("git dir");
    let ctx = ctx(&dir, SandboxMode::WorkspaceWrite);
    let failure = ensure_writable(&ctx, &[&dir.join(".git").join("config")]).expect_err("denied");
    assert!(failure.message.contains("read-only"));
    ensure_writable(&ctx, &[&dir.join(".gitlab").join("x")]).expect("not protected");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn parent_escape_is_rejected() {
    let dir = temp_dir("escape");
    let ctx = ctx(&dir, SandboxMode::WorkspaceWrite);
    assert!(ensure_writable(&ctx, &[&dir.join("..").join("x")]).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn symlink_pointing_outside_is_rejected_after_resolution() {
    let base = temp_dir("symlink");
    let root = base.join("ws");
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let outside = home.join("lx-sandbox-symlink-target");
    std::fs::create_dir_all(&root).expect("root");
    std::fs::create_dir_all(&outside).expect("outside");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");
        let ctx = ctx(&root, SandboxMode::WorkspaceWrite);
        let target = root.join("link").join("x.txt");
        let resolved =
            crate::platform::sandbox::roots::resolve_write_target(&target).expect("resolve");
        assert!(ensure_writable_resolved(&ctx, &target, &resolved).is_err());
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn write_tool_respects_read_only_mode() {
    let dir = temp_dir("write-tool");
    let ctx = ctx(&dir, SandboxMode::ReadOnly);
    let target = dir.join("blocked.txt");
    let arguments = serde_json::json!({
        "path": target,
        "content": "x",
    })
    .to_string();
    let result = crate::chat::tools::execute(&ctx, "write", &arguments);
    match result {
        ToolExecutionResult::Failed { code, .. } => {
            assert_eq!(code, crate::chat::tools::ToolErrorCode::SandboxDenied);
        }
        other => panic!("expected failure, got {other:?}"),
    }
    assert!(!target.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn deny_glob_blocks_writes_inside_the_workspace() {
    let dir = temp_dir("deny-glob");
    std::fs::create_dir_all(dir.join("nested")).expect("nested");
    let settings = SandboxSettings::default();
    let plan = SandboxPlan::for_turn(&settings, &dir).with_override(
        &crate::chat::sandbox::SandboxOverride::Additional {
            network: None,
            file_system: Some(crate::chat::sandbox::FileSystemRequest {
                deny: vec![format!("{}/**/*.env", dir.display())],
                ..crate::chat::sandbox::FileSystemRequest::default()
            }),
        },
    );
    let ctx = ToolContext::new(dir.clone()).with_sandbox(plan.policy_view());
    assert!(ensure_writable(&ctx, &[&dir.join("nested/app.env")]).is_err());
    ensure_writable(&ctx, &[&dir.join("nested/app.txt")]).expect("sibling");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn read_carveout_blocks_writes() {
    let dir = temp_dir("carveout");
    std::fs::create_dir_all(dir.join("sealed")).expect("sealed");
    let settings = SandboxSettings::default();
    let plan = SandboxPlan::for_turn(&settings, &dir).with_override(
        &crate::chat::sandbox::SandboxOverride::Additional {
            network: None,
            file_system: Some(crate::chat::sandbox::FileSystemRequest {
                read: vec![dir.join("sealed").display().to_string()],
                ..crate::chat::sandbox::FileSystemRequest::default()
            }),
        },
    );
    let ctx = ToolContext::new(dir.clone()).with_sandbox(plan.policy_view());
    assert!(ensure_writable(&ctx, &[&dir.join("sealed/x.txt")]).is_err());
    ensure_writable(&ctx, &[&dir.join("open.txt")]).expect("outside carveout");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn write_tool_allows_a_new_file_inside_the_workspace() {
    let dir = temp_dir("write-allow");
    let ctx = ctx(&dir, SandboxMode::WorkspaceWrite);
    let target = dir.join("notes").join("new.txt");
    std::fs::create_dir_all(dir.join("notes")).expect("parent");
    let arguments = serde_json::json!({
        "path": target,
        "content": "x",
    })
    .to_string();
    let result = crate::chat::tools::execute(&ctx, "write", &arguments);
    assert!(
        matches!(result, ToolExecutionResult::Write { .. }),
        "result: {result:?}"
    );
    assert!(target.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn symlink_inside_protected_git_dir_is_rejected_by_write_and_edit() {
    let dir = temp_dir("git-link");
    std::fs::create_dir_all(dir.join(".git")).expect("git dir");
    let ok = dir.join("ok.txt");
    std::fs::write(&ok, "alpha\n").expect("seed ok");
    let git_link = dir.join(".git/link");
    std::os::unix::fs::symlink("../ok.txt", &git_link).expect("symlink");

    let ctx = ctx(&dir, SandboxMode::WorkspaceWrite);
    let write_args = serde_json::json!({
        "path": git_link.display().to_string(),
        "content": "hacked\n"
    })
    .to_string();
    let write_res = crate::chat::tools::execute(&ctx, "write", &write_args);
    assert_eq!(
        write_res.error_code(),
        Some(crate::chat::tools::ToolErrorCode::SandboxDenied),
        "write through .git/link must be denied: {write_res:?}"
    );

    let update_patch =
        "*** Begin Patch\n*** Update File: .git/link\n@@\n-alpha\n+hacked\n*** End Patch";
    let update_res = crate::chat::tools::execute(
        &ctx,
        "edit",
        &serde_json::json!({ "patch": update_patch }).to_string(),
    );
    assert_eq!(
        update_res.error_code(),
        Some(crate::chat::tools::ToolErrorCode::SandboxDenied),
        "edit Update on .git/link must be denied: {update_res:?}"
    );

    let delete_patch = "*** Begin Patch\n*** Delete File: .git/link\n*** End Patch";
    let delete_res = crate::chat::tools::execute(
        &ctx,
        "edit",
        &serde_json::json!({ "patch": delete_patch }).to_string(),
    );
    assert_eq!(
        delete_res.error_code(),
        Some(crate::chat::tools::ToolErrorCode::SandboxDenied),
        "edit Delete on .git/link must be denied: {delete_res:?}"
    );

    let move_patch = "*** Begin Patch\n*** Update File: .git/link\n*** Move to: moved.txt\n@@\n-alpha\n+alpha\n*** End Patch";
    let move_res = crate::chat::tools::execute(
        &ctx,
        "edit",
        &serde_json::json!({ "patch": move_patch }).to_string(),
    );
    assert_eq!(
        move_res.error_code(),
        Some(crate::chat::tools::ToolErrorCode::SandboxDenied),
        "edit Move on .git/link must be denied: {move_res:?}"
    );

    assert!(
        std::fs::symlink_metadata(&git_link).is_ok(),
        ".git/link must remain untouched"
    );
    assert!(!dir.join("moved.txt").exists());
    assert_eq!(std::fs::read_to_string(&ok).expect("ok intact"), "alpha\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn danger_full_access_requires_cwd_match_and_guides_change_directory() {
    let dir = temp_dir("danger-cwd");
    let ctx = ctx(&dir, SandboxMode::DangerFullAccess);
    ensure_writable(&ctx, &[&dir.join("inside.txt")]).expect("inside cwd allowed");
    assert!(
        ensure_writable(&ctx, &[&dir.join("..").join("escape.txt")]).is_err(),
        "parent escape must be rejected even in danger-full-access"
    );
    if let Some(home) = std::env::var_os("HOME") {
        let outside = PathBuf::from(home).join("lx-danger-outside-probe.txt");
        let failure = ensure_writable(&ctx, &[&outside]).expect_err("outside cwd must be denied");
        assert_eq!(
            failure.code,
            crate::chat::tools::ToolErrorCode::SandboxDenied
        );
        assert!(
            failure
                .message
                .contains("outside the current working directory")
                && failure.message.contains("change_directory"),
            "unexpected error message: {}",
            failure.message
        );
        let write_args = serde_json::json!({
            "path": outside,
            "content": "blocked\n",
        })
        .to_string();
        let result = crate::chat::tools::execute(&ctx, "write", &write_args);
        assert_eq!(
            result.error_code(),
            Some(crate::chat::tools::ToolErrorCode::SandboxDenied)
        );
        assert!(!outside.exists());
    }
    let _ = std::fs::remove_dir_all(dir);
}

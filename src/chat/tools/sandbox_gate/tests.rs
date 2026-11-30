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

struct NonTempDir {
    path: PathBuf,
}

impl NonTempDir {
    fn new(label: &str) -> Option<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let path = home.join(format!(
            ".lx-test-gate-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).ok()?;
        Some(Self { path })
    }
}

impl Drop for NonTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn workspace_write_and_danger_full_access_block_nested_worktree_and_extra_roots_without_cd() {
    let Some(base) = NonTempDir::new("nested-extra") else {
        return;
    };
    let main_repo = base.path.join("repo");
    let wt = main_repo.join(".worktrees/feat-x");
    let extra = base.path.join("extra-root");
    std::fs::create_dir_all(main_repo.join(".git")).expect("main .git");
    std::fs::create_dir_all(main_repo.join("src")).expect("main src");
    std::fs::create_dir_all(wt.join("src")).expect("wt src");
    std::fs::write(wt.join(".git"), "gitdir: ../../.git/worktrees/feat-x\n").expect("wt .git");
    std::fs::create_dir_all(&extra).expect("extra");

    let wt_canon = crate::chat::tools::cwd::canonical_or_self(&wt);
    let extra_canon = crate::chat::tools::cwd::canonical_or_self(&extra);
    let main_canon = crate::chat::tools::cwd::canonical_or_self(&main_repo);

    for mode in [SandboxMode::WorkspaceWrite, SandboxMode::DangerFullAccess] {
        let settings = SandboxSettings {
            mode,
            writable_roots: vec![extra_canon.clone()],
            ..SandboxSettings::default()
        };
        let plan = SandboxPlan::for_turn(&settings, &main_canon);
        let context = ToolContext::new(main_canon.clone()).with_sandbox(plan.policy_view());

        // 1. 当前 checkout 内文件放行。
        ensure_writable(&context, &[&main_canon.join("src/ok.rs")]).expect("inside checkout");

        // 2. 系统临时目录豁免放行。
        let tmp_probe = std::env::temp_dir().join("lx-gate-temp-exempt.txt");
        ensure_writable(&context, &[&tmp_probe]).expect("temp exempt");

        // 3. 嵌套 worktree 未切目录时必须拦截，并携带 suggested_root。
        let wt_err = ensure_writable(&context, &[&wt_canon.join("src/new.rs")])
            .expect_err("nested worktree blocked");
        assert_eq!(wt_err.code, ToolErrorCode::SandboxDenied);
        assert!(
            wt_err.message.contains(&wt_canon.display().to_string())
                && wt_err.message.contains("change_directory"),
            "{}",
            wt_err.message
        );

        // 4. 配置在 extra writable_roots 中的外部目录同样不得绕过 change_directory。
        let extra_err = ensure_writable(&context, &[&extra_canon.join("outside.rs")])
            .expect_err("extra root blocked without cd");
        assert_eq!(extra_err.code, ToolErrorCode::SandboxDenied);
        assert!(
            extra_err
                .message
                .contains(&extra_canon.display().to_string())
                && extra_err.message.contains("change_directory"),
            "{}",
            extra_err.message
        );
    }
}

#[cfg(unix)]
#[test]
fn external_symlink_respects_writable_roots_and_avoids_cwd_bounce() {
    let Some(base) = NonTempDir::new("symlink-no-bounce") else {
        return;
    };
    let repo = base.path.join("repo");
    let outside = base.path.join("outside");
    std::fs::create_dir_all(repo.join(".git")).expect("repo .git");
    std::fs::create_dir_all(&outside).expect("outside");
    let repo = crate::chat::tools::cwd::canonical_or_self(&repo);
    let outside = crate::chat::tools::cwd::canonical_or_self(&outside);

    let outside_file = outside.join("x.txt");
    std::fs::write(&outside_file, "seed\n").expect("seed outside");
    let link_file = repo.join("link.txt");
    std::os::unix::fs::symlink(&outside_file, &link_file).expect("symlink file");
    let link_dir = repo.join("link_dir");
    std::os::unix::fs::symlink(&outside, &link_dir).expect("symlink dir");

    // 1. `outside` 加入显式 `writable_roots`：
    //    - `cwd = repo` 时写 `repo/link.txt`（符号链接目标在已授权 `outside`）直接放行，不再要求切到 `outside` 后又弹回 `repo`；
    //    - `cwd = outside` 时直接写 `outside/x.txt` 与 `repo/link_dir/y.txt` 成功，写 `repo/link.txt` 干净提示切换回 `repo`。
    let settings_with_extra = SandboxSettings {
        mode: SandboxMode::WorkspaceWrite,
        writable_roots: vec![outside.clone()],
        ..SandboxSettings::default()
    };
    let repo_plan = SandboxPlan::for_turn(&settings_with_extra, &repo);
    let repo_ctx = ToolContext::new(repo.clone()).with_sandbox(repo_plan.policy_view());
    ensure_writable(&repo_ctx, &[&link_file]).expect("explicit writable_root symlink allowed");

    let dir_target = link_dir.join("y.txt");
    let dir_err =
        ensure_writable(&repo_ctx, &[&dir_target]).expect_err("dir symlink switches to outside");
    assert_eq!(dir_err.code, ToolErrorCode::SandboxDenied);
    assert!(
        dir_err.message.contains(&outside.display().to_string()),
        "{}",
        dir_err.message
    );

    let outside_plan = SandboxPlan::for_turn(&settings_with_extra, &outside);
    let outside_ctx = ToolContext::new(outside.clone()).with_sandbox(outside_plan.policy_view());
    ensure_writable(&outside_ctx, &[&outside_file]).expect("direct write inside outside succeeds");
    ensure_writable(&outside_ctx, &[&dir_target]).expect("dir symlink inside outside succeeds");

    let back_err = ensure_writable(&outside_ctx, &[&link_file])
        .expect_err("logical target in repo asks to switch to repo");
    assert_eq!(back_err.code, ToolErrorCode::SandboxDenied);
    assert!(
        back_err
            .message
            .contains(&format!("workspace \"{}\"", repo.display())),
        "{}",
        back_err.message
    );
    assert!(
        !back_err
            .message
            .contains(&format!("workspace \"{}\"", outside.display())),
        "{}",
        back_err.message
    );

    // 2. 未将 `outside` 加入 `writable_roots` 时，WorkspaceWrite 与 DangerFullAccess 仍必须拒绝越权写符号链接目标。
    for mode in [SandboxMode::WorkspaceWrite, SandboxMode::DangerFullAccess] {
        let unauth_ctx = ctx(&repo, mode);
        let denied = ensure_writable(&unauth_ctx, &[&link_file])
            .expect_err("unauthorized external symlink must be rejected");
        assert_eq!(denied.code, ToolErrorCode::SandboxDenied);
        if mode == SandboxMode::DangerFullAccess {
            assert!(
                denied
                    .message
                    .contains("outside the current working directory")
                    && denied.message.contains(&outside_file.display().to_string()),
                "{}",
                denied.message
            );
        } else {
            assert!(
                denied.message.contains(&outside_file.display().to_string()),
                "{}",
                denied.message
            );
        }
    }
}

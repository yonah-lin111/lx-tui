//! `change_directory` 工具参数解析、目录解析与 D3 分层授权单测。

use std::path::{Path, PathBuf};

use super::*;
use crate::chat::tools::test_support::Fixture;

#[test]
fn parse_args_accepts_valid_with_and_without_reason() {
    let with_reason =
        parse_change_directory_args(r#"{"directory":" ../repo ","reason":" edit target "}"#)
            .expect("valid with reason");
    assert_eq!(
        with_reason,
        ChangeDirectoryArgs {
            directory: "../repo".to_string(),
            reason: Some("edit target".to_string()),
        }
    );

    let without_reason =
        parse_change_directory_args(r#"{"directory":"/tmp"}"#).expect("valid without reason");
    assert_eq!(
        without_reason,
        ChangeDirectoryArgs {
            directory: "/tmp".to_string(),
            reason: None,
        }
    );

    let null_reason =
        parse_change_directory_args(r#"{"directory":"/tmp","reason":null}"#).expect("null reason");
    assert_eq!(null_reason.reason, None);

    let blank_reason = parse_change_directory_args(r#"{"directory":"/tmp","reason":"   "}"#)
        .expect("blank reason");
    assert_eq!(blank_reason.reason, None);
}

#[test]
fn parse_args_rejects_missing_empty_unknown_and_invalid_types() {
    let missing = parse_change_directory_args(r#"{}"#).expect_err("missing directory");
    assert_eq!(missing.code, ToolErrorCode::InvalidArguments);

    let empty = parse_change_directory_args(r#"{"directory":"   "}"#).expect_err("empty directory");
    assert_eq!(empty.code, ToolErrorCode::InvalidArguments);

    let unknown = parse_change_directory_args(r#"{"directory":"/tmp","extra":true}"#)
        .expect_err("unknown field");
    assert_eq!(unknown.code, ToolErrorCode::InvalidArguments);
    assert!(unknown.message.contains("extra"));

    let bad_reason = parse_change_directory_args(r#"{"directory":"/tmp","reason":123}"#)
        .expect_err("bad reason");
    assert_eq!(bad_reason.code, ToolErrorCode::InvalidArguments);

    let bad_dir_type =
        parse_change_directory_args(r#"{"directory":42}"#).expect_err("bad directory type");
    assert_eq!(bad_dir_type.code, ToolErrorCode::InvalidArguments);

    let non_object = parse_change_directory_args(r#"["/tmp"]"#).expect_err("non object");
    assert_eq!(non_object.code, ToolErrorCode::InvalidArguments);
}

#[test]
fn resolve_target_directory_handles_relative_absolute_and_errors() {
    let fix = Fixture::new("cwd-resolve");
    let sub = fix.join("alpha/beta");
    std::fs::create_dir_all(&sub).expect("create sub");
    let file = fix.write("alpha/file.txt", "hello");

    let resolved_rel = resolve_target_directory(fix.path(), "alpha/beta").expect("relative");
    assert_eq!(resolved_rel, canonical_or_self(&sub));

    let resolved_parent = resolve_target_directory(&sub, "../beta").expect("relative with dotdot");
    assert_eq!(resolved_parent, canonical_or_self(&sub));

    let resolved_abs =
        resolve_target_directory(fix.path(), &sub.to_string_lossy()).expect("absolute");
    assert_eq!(resolved_abs, canonical_or_self(&sub));

    let empty_err = resolve_target_directory(fix.path(), "   ").expect_err("empty");
    assert_eq!(empty_err.code, ToolErrorCode::InvalidArguments);

    let missing_err =
        resolve_target_directory(fix.path(), "does-not-exist").expect_err("not found");
    assert_eq!(missing_err.code, ToolErrorCode::NotFound);

    let file_err =
        resolve_target_directory(fix.path(), &file.to_string_lossy()).expect_err("not a dir");
    assert_eq!(file_err.code, ToolErrorCode::InvalidArguments);
}

#[test]
fn resolve_target_directory_expands_tilde_when_home_exists() {
    let Some(home) = crate::platform::home_dir() else {
        return;
    };
    let fix = Fixture::new("cwd-tilde");
    if home.is_dir() {
        let resolved = resolve_target_directory(fix.path(), "~").expect("tilde home");
        assert_eq!(resolved, canonical_or_self(&home));
    }

    let missing = resolve_target_directory(fix.path(), "~/__lx_nonexistent_dir_test__")
        .expect_err("tilde missing");
    assert_eq!(missing.code, ToolErrorCode::NotFound);
    assert!(missing.message.contains("__lx_nonexistent_dir_test__"));
}

#[cfg(unix)]
#[test]
fn resolve_target_directory_resolves_symlinks() {
    let fix = Fixture::new("cwd-symlink");
    let real_dir = fix.join("real");
    std::fs::create_dir_all(&real_dir).expect("create real");
    let link = fix.join("alias");
    std::os::unix::fs::symlink(&real_dir, &link).expect("symlink");

    let resolved = resolve_target_directory(fix.path(), "alias").expect("resolve symlink");
    assert_eq!(resolved, canonical_or_self(&real_dir));
}

fn base_ctx<'a>(current: &'a Path, startup: Option<&'a Path>) -> CwdAuthContext<'a> {
    CwdAuthContext {
        current_cwd: current,
        startup_cwd: startup,
        sibling_worktrees: &[],
        session_approved_dirs: &[],
        extra_writable_roots: &[],
        sandbox_mode: SandboxMode::WorkspaceWrite,
        sandbox_allow_all: false,
    }
}

#[test]
fn classify_cwd_target_covers_all_d3_rules() {
    let fix = Fixture::new("cwd-classify");
    let startup = fix.join("startup");
    let startup_sub = startup.join("crates/core");
    let worktree = fix.join("wt-feature");
    let worktree_sub = worktree.join("src");
    let approved = fix.join("approved");
    let approved_sub = approved.join("nested");
    let extra_root = fix.join("extra");
    let extra_sub = extra_root.join("pkg");
    let external = fix.join("external");
    let prefix_trap = fix.join("startup_sibling");

    for dir in [
        &startup_sub,
        &worktree_sub,
        &approved_sub,
        &extra_sub,
        &external,
        &prefix_trap,
    ] {
        std::fs::create_dir_all(dir).expect("create dir");
    }

    // 1. Unchanged
    let ctx = base_ctx(&startup, Some(&startup));
    assert_eq!(
        classify_cwd_target(&startup, &ctx),
        CwdAuthorization::Unchanged
    );

    // 2. DangerFullAccess
    let mut danger_ctx = base_ctx(&startup, Some(&startup));
    danger_ctx.sandbox_mode = SandboxMode::DangerFullAccess;
    assert_eq!(
        classify_cwd_target(&external, &danger_ctx),
        CwdAuthorization::AutoAllowed
    );

    // 3. sandbox_allow_all
    let mut allow_all_ctx = base_ctx(&startup, Some(&startup));
    allow_all_ctx.sandbox_allow_all = true;
    assert_eq!(
        classify_cwd_target(&external, &allow_all_ctx),
        CwdAuthorization::AutoAllowed
    );

    // 4. startup_cwd subtree (and prefix-trap rejection)
    assert_eq!(
        classify_cwd_target(&startup_sub, &ctx),
        CwdAuthorization::AutoAllowed
    );
    assert_eq!(
        classify_cwd_target(&prefix_trap, &ctx),
        CwdAuthorization::RequiresApproval
    );

    // 5. sibling_worktrees
    let worktrees = vec![worktree.clone()];
    let mut wt_ctx = base_ctx(&startup, Some(&startup));
    wt_ctx.sibling_worktrees = &worktrees;
    assert_eq!(
        classify_cwd_target(&worktree, &wt_ctx),
        CwdAuthorization::AutoAllowed
    );
    assert_eq!(
        classify_cwd_target(&worktree_sub, &wt_ctx),
        CwdAuthorization::AutoAllowed
    );

    // 6. session_approved_dirs
    let approved_dirs = vec![approved.clone()];
    let mut approved_ctx = base_ctx(&startup, Some(&startup));
    approved_ctx.session_approved_dirs = &approved_dirs;
    assert_eq!(
        classify_cwd_target(&approved_sub, &approved_ctx),
        CwdAuthorization::AutoAllowed
    );

    // 7. extra_writable_roots
    let extra_roots = vec![extra_root.clone()];
    let mut extra_ctx = base_ctx(&startup, Some(&startup));
    extra_ctx.extra_writable_roots = &extra_roots;
    assert_eq!(
        classify_cwd_target(&extra_sub, &extra_ctx),
        CwdAuthorization::AutoAllowed
    );

    // 8. External directory requires approval
    assert_eq!(
        classify_cwd_target(&external, &ctx),
        CwdAuthorization::RequiresApproval
    );
}

#[cfg(unix)]
#[test]
fn classify_cwd_target_normalizes_symlink_aliases() {
    let fix = Fixture::new("cwd-classify-symlink");
    let startup = fix.join("startup");
    let startup_sub = startup.join("sub");
    let external = fix.join("external");
    std::fs::create_dir_all(&startup_sub).expect("create startup_sub");
    std::fs::create_dir_all(&external).expect("create external");

    // 外部路径符号链接指向 startup 内部 -> Unchanged / AutoAllowed
    let link_to_startup = fix.join("link_to_startup");
    std::os::unix::fs::symlink(&startup, &link_to_startup).expect("symlink startup");
    let link_to_sub = fix.join("link_to_sub");
    std::os::unix::fs::symlink(&startup_sub, &link_to_sub).expect("symlink sub");

    // startup 内部符号链接指向外部目录 -> 必须识别为外部 RequiresApproval
    let link_inside_startup_to_external = startup.join("escape");
    std::os::unix::fs::symlink(&external, &link_inside_startup_to_external)
        .expect("symlink escape");

    let ctx = base_ctx(&startup, Some(&startup));
    assert_eq!(
        classify_cwd_target(&link_to_startup, &ctx),
        CwdAuthorization::Unchanged
    );
    assert_eq!(
        classify_cwd_target(&link_to_sub, &ctx),
        CwdAuthorization::AutoAllowed
    );
    assert_eq!(
        classify_cwd_target(&link_inside_startup_to_external, &ctx),
        CwdAuthorization::RequiresApproval
    );
}

#[test]
fn abbreviate_home_replaces_home_prefix_without_component_false_positives() {
    let home = PathBuf::from("/Users/alice");
    assert_eq!(abbreviate_home_with(&home, Some(&home)), "~");
    assert_eq!(
        abbreviate_home_with(Path::new("/Users/alice/projects/lx-tui"), Some(&home)),
        "~/projects/lx-tui"
    );
    assert_eq!(
        abbreviate_home_with(Path::new("/Users/alice_other/repo"), Some(&home)),
        "/Users/alice_other/repo"
    );
    assert_eq!(
        abbreviate_home_with(Path::new("/var/log"), None),
        "/var/log"
    );

    if let Some(real_home) = crate::platform::home_dir() {
        assert_eq!(abbreviate_home(&real_home), "~");
        assert_eq!(
            abbreviate_home(&real_home.join("work/app")),
            format!("~/{}", Path::new("work/app").display())
        );
    }
}

#[test]
fn paths_same_handles_canonical_and_symlinks() {
    let fix = Fixture::new("cwd-paths-same");
    let a = fix.join("dir_a");
    let b = fix.join("dir_b");
    std::fs::create_dir_all(&a).expect("create a");
    std::fs::create_dir_all(&b).expect("create b");

    let uncanonical = a.join("..").join("dir_a");
    assert!(paths_same(&a, &uncanonical));
    assert!(!paths_same(&a, &b));

    #[cfg(unix)]
    {
        let link = fix.join("link_a");
        std::os::unix::fs::symlink(&a, &link).expect("symlink a");
        assert!(paths_same(&a, &link));
        assert!(!paths_same(&b, &link));
    }
}

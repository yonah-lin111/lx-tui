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

struct NonTempFixture {
    root: PathBuf,
}

impl NonTempFixture {
    fn new(label: &str) -> Option<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let root = home.join(format!(
            ".lx-test-cwd-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).ok()?;
        Some(Self { root })
    }

    fn join(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
}

impl Drop for NonTempFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn find_git_checkout_root_handles_main_repo_worktree_file_and_nonexistent_subdirs() {
    let fix = Fixture::new("cwd-git-root");
    let main_repo = fix.join("repo");
    let src_dir = main_repo.join("src");
    let wt = main_repo.join(".worktrees/feat-a");
    let wt_src = wt.join("crates/core");
    let non_git = fix.join("plain");
    std::fs::create_dir_all(main_repo.join(".git")).expect("main .git");
    std::fs::create_dir_all(&src_dir).expect("src");
    std::fs::create_dir_all(&wt_src).expect("wt_src");
    std::fs::write(wt.join(".git"), "gitdir: ../../.git/worktrees/feat-a\n").expect("wt .git file");
    std::fs::create_dir_all(&non_git).expect("non_git");

    assert_eq!(
        find_git_checkout_root(&main_repo.join("src/new_dir/sub/file.rs")),
        Some(canonical_or_self(&main_repo))
    );
    assert_eq!(
        find_git_checkout_root(&wt.join("new_dir/sub/file.rs")),
        Some(canonical_or_self(&wt))
    );
    assert_eq!(
        find_git_checkout_root(&wt_src.join("lib.rs")),
        Some(canonical_or_self(&wt))
    );
    assert_eq!(find_git_checkout_root(&non_git.join("a.txt")), None);
}

#[test]
fn check_write_workspace_boundary_covers_all_workspace_and_temp_cases() {
    let Some(non_tmp) = NonTempFixture::new("boundary") else {
        return;
    };
    let main_repo = non_tmp.join("lx-tui");
    let main_src = main_repo.join("src");
    let wt_fix = main_repo.join(".worktrees/fix");
    let wt_src = wt_fix.join("src");
    let external_git = non_tmp.join("other-project");
    let external_plain = non_tmp.join("plain-b");
    std::fs::create_dir_all(main_repo.join(".git")).expect("main .git");
    std::fs::create_dir_all(&main_src).expect("main_src");
    std::fs::create_dir_all(&wt_src).expect("wt_src");
    std::fs::write(wt_fix.join(".git"), "gitdir: ../../.git/worktrees/fix\n").expect("wt .git");
    std::fs::create_dir_all(external_git.join(".git")).expect("ext .git");
    std::fs::create_dir_all(&external_plain).expect("external_plain");

    // 1. 主仓库内写普通文件 -> InsideActiveWorkspace
    assert_eq!(
        check_write_workspace_boundary(&main_repo, &main_repo.join("src/a.rs")),
        WorkspaceWriteCheck::InsideActiveWorkspace
    );
    assert_eq!(
        check_write_workspace_boundary(&main_src, &main_repo.join("src/a.rs")),
        WorkspaceWriteCheck::InsideActiveWorkspace
    );

    // 2. 主仓库内写 `.worktrees/fix/new-dir/sub/a.rs`（含不存在子目录）-> NeedsSwitch(nested)
    assert_eq!(
        check_write_workspace_boundary(&main_repo, &wt_fix.join("new-dir/sub/a.rs")),
        WorkspaceWriteCheck::NeedsSwitch {
            suggested_root: canonical_or_self(&wt_fix),
            nested_git_checkout: true,
        }
    );

    // 3. worktree 内写主仓库文件 -> NeedsSwitch(main_repo)
    assert_eq!(
        check_write_workspace_boundary(&wt_fix, &main_repo.join("src/a.rs")),
        WorkspaceWriteCheck::NeedsSwitch {
            suggested_root: canonical_or_self(&main_repo),
            nested_git_checkout: false,
        }
    );

    // 4. 主仓库写外部 git 仓库 -> NeedsSwitch(other-project)
    assert_eq!(
        check_write_workspace_boundary(&main_repo, &external_git.join("foo.rs")),
        WorkspaceWriteCheck::NeedsSwitch {
            suggested_root: canonical_or_self(&external_git),
            nested_git_checkout: false,
        }
    );

    // 5. 写系统临时目录（含不存在嵌套路径）-> ExemptTempDir
    let tmp_target = std::env::temp_dir().join("lx-boundary-exempt/sub/foo.txt");
    assert_eq!(
        check_write_workspace_boundary(&main_repo, &tmp_target),
        WorkspaceWriteCheck::ExemptTempDir
    );
    assert!(is_system_temp_path(&tmp_target));

    // 6. 写外部非 git 目录的新建嵌套子目录 -> NeedsSwitch(nearest_existing_parent)
    assert_eq!(
        check_write_workspace_boundary(&main_repo, &external_plain.join("new-sub/deep/a.rs")),
        WorkspaceWriteCheck::NeedsSwitch {
            suggested_root: canonical_or_self(&external_plain),
            nested_git_checkout: false,
        }
    );

    // 7. 非 git 目录内嵌套独立 git 仓库 -> NeedsSwitch(nested)
    let plain_a = non_tmp.join("plain-a");
    let nested_repo = plain_a.join("nested-repo");
    std::fs::create_dir_all(nested_repo.join(".git")).expect("nested .git");
    assert_eq!(
        check_write_workspace_boundary(&plain_a, &nested_repo.join("a.rs")),
        WorkspaceWriteCheck::NeedsSwitch {
            suggested_root: canonical_or_self(&nested_repo),
            nested_git_checkout: true,
        }
    );

    // 8. 即使 cwd 位于系统临时目录内，嵌套独立 git checkout 仍必须判定为 NeedsSwitch
    let tmp_fix = Fixture::new("tmp-nested-git");
    let tmp_repo = tmp_fix.join("repo");
    let tmp_wt = tmp_repo.join(".worktrees/fix");
    std::fs::create_dir_all(tmp_repo.join(".git")).expect("tmp .git");
    std::fs::create_dir_all(&tmp_wt).expect("tmp wt");
    std::fs::write(tmp_wt.join(".git"), "gitdir: ../../.git/worktrees/fix\n").expect("tmp wt .git");
    assert_eq!(
        check_write_workspace_boundary(&tmp_repo, &tmp_wt.join("src/a.rs")),
        WorkspaceWriteCheck::NeedsSwitch {
            suggested_root: canonical_or_self(&tmp_wt),
            nested_git_checkout: true,
        }
    );
}

#[test]
fn extract_and_relocate_write_or_edit_arguments_keep_physical_targets_aligned() {
    let fix = Fixture::new("cwd-relocate");
    let old_cwd = fix.join("repo");
    let new_cwd = old_cwd.join(".worktrees/fix");
    std::fs::create_dir_all(new_cwd.join("src")).expect("create new_cwd/src");

    // 1. write 相对路径重定位
    let write_args = serde_json::json!({
        "path": ".worktrees/fix/src/app.rs",
        "content": "fn main() {}\n",
        "read_version": "v1"
    })
    .to_string();
    let targets =
        extract_write_or_edit_targets("write", &write_args, &old_cwd).expect("write targets");
    assert_eq!(targets, vec![old_cwd.join(".worktrees/fix/src/app.rs")]);
    let relocated_write =
        relocate_write_or_edit_arguments("write", &write_args, &old_cwd, &new_cwd)
            .expect("relocated write");
    let write_val: serde_json::Value = serde_json::from_str(&relocated_write).expect("json");
    assert_eq!(write_val["path"], "src/app.rs");
    assert_eq!(write_val["content"], "fn main() {}\n");
    assert_eq!(write_val["read_version"], "v1");

    // 2. edit 含 Add / Update / Move to / Delete 及 read_versions 键同步重定位
    let edit_args = serde_json::json!({
        "patch": "*** Begin Patch\n*** Update File: .worktrees/fix/src/old.rs\n*** Move to: .worktrees/fix/src/new.rs\n@@\n-a\n+b\n*** Add File: ./.worktrees/fix/src/added.rs\n+hi\n*** Delete File: .worktrees/fix/src/gone.rs\n*** End Patch",
        "read_versions": {
            ".worktrees/fix/src/old.rs": "ver-old",
            ".worktrees/fix/src/gone.rs": "ver-gone"
        }
    })
    .to_string();
    let edit_targets =
        extract_write_or_edit_targets("edit", &edit_args, &old_cwd).expect("edit targets");
    assert_eq!(
        edit_targets,
        vec![
            old_cwd.join(".worktrees/fix/src/old.rs"),
            old_cwd.join(".worktrees/fix/src/new.rs"),
            old_cwd.join(".worktrees/fix/src/added.rs"),
            old_cwd.join(".worktrees/fix/src/gone.rs"),
        ]
    );
    let relocated_edit = relocate_write_or_edit_arguments("edit", &edit_args, &old_cwd, &new_cwd)
        .expect("relocated edit");
    let edit_val: serde_json::Value = serde_json::from_str(&relocated_edit).expect("json");
    let patch_out = edit_val["patch"].as_str().expect("patch");
    assert!(
        patch_out.contains("*** Update File: src/old.rs\n"),
        "{patch_out}"
    );
    assert!(
        patch_out.contains("*** Move to: src/new.rs\n"),
        "{patch_out}"
    );
    assert!(
        patch_out.contains("*** Add File: src/added.rs\n"),
        "{patch_out}"
    );
    assert!(
        patch_out.contains("*** Delete File: src/gone.rs\n"),
        "{patch_out}"
    );
    assert_eq!(edit_val["read_versions"]["src/old.rs"], "ver-old");
    assert_eq!(edit_val["read_versions"]["src/gone.rs"], "ver-gone");
    assert!(
        edit_val["read_versions"]
            .get(".worktrees/fix/src/old.rs")
            .is_none()
    );

    // 3. 含 `..` 或畸形参数不抽取（交由沙箱/参数校验报错）
    let parent_escape = serde_json::json!({
        "path": "../outside.txt",
        "content": "x"
    })
    .to_string();
    assert!(extract_write_or_edit_targets("write", &parent_escape, &old_cwd).is_none());
    assert!(extract_write_or_edit_targets("write", r#"{"path":"a"}"#, &old_cwd).is_none());
    assert!(extract_write_or_edit_targets("read", &write_args, &old_cwd).is_none());

    // 4. edit 精确替换模式（path + old_string + new_string）与 apply_patch（patch）重定位
    let replace_args = serde_json::json!({
        "path": ".worktrees/fix/src/app.rs",
        "old_string": "fn main() {}",
        "new_string": "fn main() { println!(\"hi\"); }",
        "replace_all": false,
        "read_version": "rv-1"
    })
    .to_string();
    let replace_targets =
        extract_write_or_edit_targets("edit", &replace_args, &old_cwd).expect("replace targets");
    assert_eq!(
        replace_targets,
        vec![old_cwd.join(".worktrees/fix/src/app.rs")]
    );
    let relocated_replace =
        relocate_write_or_edit_arguments("edit", &replace_args, &old_cwd, &new_cwd)
            .expect("relocated replace");
    let replace_val: serde_json::Value = serde_json::from_str(&relocated_replace).expect("json");
    assert_eq!(replace_val["path"], "src/app.rs");
    assert_eq!(replace_val["old_string"], "fn main() {}");
    assert_eq!(replace_val["read_version"], "rv-1");

    let patch_targets = extract_write_or_edit_targets("apply_patch", &edit_args, &old_cwd)
        .expect("apply_patch targets");
    assert_eq!(patch_targets, edit_targets);
    let relocated_apply_patch =
        relocate_write_or_edit_arguments("apply_patch", &edit_args, &old_cwd, &new_cwd)
            .expect("relocated apply_patch");
    let apply_val: serde_json::Value = serde_json::from_str(&relocated_apply_patch).expect("json");
    assert_eq!(apply_val["read_versions"]["src/old.rs"], "ver-old");
}

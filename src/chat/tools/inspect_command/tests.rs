//! `inspect_command` 只读查询参数校验与实际执行单测。

use super::*;

#[test]
fn inspect_args_allow_safe_rg_git_wc_and_reject_unsafe_flags_or_traversal() {
    // 合法 rg 计数与列文件。
    assert!(parse_inspect_args(r#"{"program":"rg","args":["--count","fn ","src"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"rg","args":["--files","src"]}"#).is_ok());
    // 拒绝 rg 预处理器与路径逃逸。
    assert!(parse_inspect_args(r#"{"program":"rg","args":["--pre","sh","foo"]}"#).is_err());
    assert!(parse_inspect_args(r#"{"program":"rg","args":["foo","../etc"]}"#).is_err());
    assert!(parse_inspect_args(r#"{"program":"rg","args":["foo","/etc/passwd"]}"#).is_err());

    // 合法 git 只读子命令。
    assert!(parse_inspect_args(r#"{"program":"git","args":["status","--short"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"git","args":["diff","--stat","--","src"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"git","args":["log","--oneline","-n","5"]}"#).is_ok());
    // 拒绝写/配置注入/输出文件 git 命令。
    assert!(parse_inspect_args(r#"{"program":"git","args":["commit","-m","x"]}"#).is_err());
    assert!(
        parse_inspect_args(r#"{"program":"git","args":["-c","core.pager=sh","status"]}"#).is_err()
    );
    assert!(parse_inspect_args(r#"{"program":"git","args":["diff","--output=out.txt"]}"#).is_err());
    assert!(parse_inspect_args(r#"{"program":"git","args":["diff","--ext-diff"]}"#).is_err());

    // 合法 wc 与非法程序。
    assert!(parse_inspect_args(r#"{"program":"wc","args":["-l","Cargo.toml"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"wc","args":["-l"]}"#).is_err());
    assert!(parse_inspect_args(r#"{"program":"sh","args":["-c","echo hi"]}"#).is_err());
    assert!(parse_inspect_args(r#"{"program":"python3","args":["-c","print(1)"]}"#).is_err());

    // 拒绝 rg --sort=<invalid> 绕过与 git 含 `...` 的路径穿越绕过。
    assert!(parse_inspect_args(r#"{"program":"rg","args":["--sort=path","--files"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"rg","args":["--sort=bogus","--files"]}"#).is_err());
    assert!(
        parse_inspect_args(r#"{"program":"git","args":["diff","HEAD.../../etc/passwd"]}"#).is_err()
    );
    assert!(parse_inspect_args(r#"{"program":"git","args":["diff","main...HEAD"]}"#).is_ok());

    // 验证 Git 参数注入了 fsmonitor/hooksPath/--no-ext-diff/--no-textconv 安全加固。
    let git_parsed =
        parse_inspect_args(r#"{"program":"git","args":["diff","--stat"]}"#).expect("git");
    let argv: Vec<String> = build_program_argv(&git_parsed)
        .into_iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    assert!(argv.contains(&"core.fsmonitor=false".to_string()));
    assert!(argv.contains(&"core.hooksPath=/dev/null".to_string()));
    assert!(argv.contains(&"--no-ext-diff".to_string()));
    assert!(argv.contains(&"--no-textconv".to_string()));
}

#[cfg(unix)]
#[tokio::test]
async fn inspect_command_blocks_symlink_escape_outside_workspace() {
    let root = std::env::temp_dir().join(format!("lx-inspect-sym-{}", std::process::id()));
    let outside = std::env::temp_dir().join(format!("lx-inspect-outside-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&root).expect("mkdir root");
    std::fs::create_dir_all(&outside).expect("mkdir outside");
    let secret = outside.join("secret.txt");
    std::fs::write(&secret, "top-secret\n").expect("write secret");
    std::os::unix::fs::symlink(&secret, root.join("leak.txt")).expect("symlink");

    let res = execute_inspect_command(&root, r#"{"program":"wc","args":["-l","leak.txt"]}"#).await;
    match res {
        ToolExecutionResult::Failed { code, message, .. } => {
            assert_eq!(code, ToolErrorCode::PermissionDenied);
            assert!(message.contains("outside workspace"), "message: {message}");
        }
        other => panic!("expected PermissionDenied for symlink escape, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

#[tokio::test]
async fn inspect_command_executes_wc_and_counts_lines_accurately() {
    let root = std::env::temp_dir().join(format!("lx-inspect-cmd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("mkdir");
    std::fs::write(root.join("sample.txt"), "line1\nline2\nline3\n").expect("write");

    let res =
        execute_inspect_command(&root, r#"{"program":"wc","args":["-l","sample.txt"]}"#).await;
    match res {
        ToolExecutionResult::InspectCommand(ic) => {
            assert_eq!(ic.exit_code, 0);
            assert!(ic.output.contains('3'), "output: {}", ic.output);
            assert!(!ic.truncated);
        }
        other => panic!("expected InspectCommand result, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn inspect_command_extended_readonly_programs_and_safety_guards() {
    // 1. 新增只读 git 子命令放行与高危写选项拒绝。
    assert!(parse_inspect_args(r#"{"program":"git","args":["show","--stat","HEAD"]}"#).is_ok());
    assert!(
        parse_inspect_args(r#"{"program":"git","args":["rev-parse","--abbrev-ref","HEAD"]}"#)
            .is_ok()
    );
    assert!(parse_inspect_args(r#"{"program":"git","args":["ls-files","-m"]}"#).is_ok());
    assert!(
        parse_inspect_args(r#"{"program":"git","args":["blame","-L","1,10","src/lib.rs"]}"#)
            .is_ok()
    );
    assert!(parse_inspect_args(r#"{"program":"git","args":["branch","--show-current"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"git","args":["branch","-a","-v"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"git","args":["branch","new-branch"]}"#).is_err());
    assert!(parse_inspect_args(r#"{"program":"git","args":["branch","-D","old"]}"#).is_err());
    assert!(
        parse_inspect_args(r#"{"program":"git","args":["worktree","list","--porcelain"]}"#).is_ok()
    );
    assert!(
        parse_inspect_args(r#"{"program":"git","args":["worktree","add",".worktrees/x"]}"#)
            .is_err()
    );

    // 2. 新增只读查看程序 ls / stat / file / diff / find。
    assert!(parse_inspect_args(r#"{"program":"ls","args":["-la","src"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"stat","args":["Cargo.toml"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"file","args":["-b","Cargo.toml"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"diff","args":["-u","a.rs","b.rs"]}"#).is_ok());
    assert!(
        parse_inspect_args(r#"{"program":"find","args":["src","-maxdepth","2","-name","*.rs"]}"#)
            .is_ok()
    );
    // find 严禁任何执行/删除/写文件谓词。
    assert!(parse_inspect_args(r#"{"program":"find","args":["src","-delete"]}"#).is_err());
    assert!(
        parse_inspect_args(r#"{"program":"find","args":["src","-exec","rm","{}","+"]}"#).is_err()
    );
    assert!(parse_inspect_args(r#"{"program":"find","args":["..","-name","*.rs"]}"#).is_err());

    // 3. PlanModeConfig allowed_programs 过滤生效。
    let allowed: std::collections::BTreeSet<String> =
        ["rg", "git"].iter().map(|s| s.to_string()).collect();
    assert!(
        parse_inspect_args_with_allowed(r#"{"program":"git","args":["status"]}"#, Some(&allowed))
            .is_ok()
    );
    let blocked =
        parse_inspect_args_with_allowed(r#"{"program":"find","args":["src"]}"#, Some(&allowed))
            .expect_err("find disabled");
    assert!(blocked.contains("Settings -> Plan Mode"), "{blocked}");
}

#[tokio::test]
async fn inspect_command_normalizes_in_workspace_abs_paths_and_handles_bsd_find_and_ls_flags() {
    let dir = std::env::temp_dir().join(format!(
        "lx-inspect-plan-fix-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(dir.join("sub")).expect("mkdir sub");
    std::fs::write(dir.join("sub/demo.txt"), "ok\n").expect("write demo");

    // 1. 工作区内绝对路径 cwd 与 args 应自动归一化并成功执行。
    let raw_in_ws = serde_json::json!({
        "program": "ls",
        "args": ["-la", dir.join("sub").to_string_lossy()],
        "cwd": dir.to_string_lossy()
    })
    .to_string();
    let parsed = parse_inspect_args_in_workspace(&raw_in_ws, None, Some(&dir)).expect("in-ws ok");
    assert_eq!(parsed.subdir, None);
    assert_eq!(parsed.args, vec!["-la", "sub"]);
    let exec_ls = execute_inspect_command_with_allowed(&dir, &raw_in_ws, None).await;
    assert!(
        matches!(exec_ls, crate::chat::tools::ToolExecutionResult::InspectCommand(ref r) if r.exit_code == 0),
        "in-workspace abs path ls should exit 0: {exec_ls:?}"
    );

    // 2. 工作区外绝对路径仍拒绝，但提示改用 read / search。
    let raw_outside = serde_json::json!({
        "program": "ls",
        "args": ["/etc"]
    })
    .to_string();
    let outside_err =
        parse_inspect_args_in_workspace(&raw_outside, None, Some(&dir)).expect_err("outside");
    assert!(
        outside_err.contains("workspace-confined") && outside_err.contains("read"),
        "{outside_err}"
    );

    // 3. find 省略起始路径（如 -maxdepth 2 -type f）、支持 -ls 与 -- 在 macOS BSD find 下均应 exit 0。
    for raw in [
        r#"{"program":"find","args":["-maxdepth","2","-type","f"]}"#,
        r#"{"program":"find","args":[".","-type","f","-ls"]}"#,
        r#"{"program":"find","args":["--","sub","-type","f"]}"#,
    ] {
        let res = execute_inspect_command_with_allowed(&dir, raw, None).await;
        assert!(
            matches!(res, crate::chat::tools::ToolExecutionResult::InspectCommand(ref r) if r.exit_code == 0),
            "find case {raw} should exit 0: {res:?}"
        );
    }

    // 4. ls -maxdepth 提示改用 find。
    let ls_hint = parse_inspect_args(r#"{"program":"ls","args":[".","-maxdepth","2"]}"#)
        .expect_err("ls -maxdepth");
    assert!(ls_hint.contains("find"), "{ls_hint}");

    let _ = std::fs::remove_dir_all(&dir);
}

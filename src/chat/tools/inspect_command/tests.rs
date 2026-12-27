//! `inspect_command` 只读查询参数校验与实际执行单测（D1 黑名单 + OS 只读沙箱 + D3 绝对路径）。

use super::*;

#[test]
fn inspect_args_allow_readonly_flags_and_reject_write_or_exec_flags() {
    // 合法 rg 查询（含 --hidden / --no-ignore 等常见只读选项）。
    assert!(parse_inspect_args(r#"{"program":"rg","args":["--count","fn ","src"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"rg","args":["--files","--hidden","src"]}"#).is_ok());
    // 拒绝 rg 外部预处理器。
    assert!(parse_inspect_args(r#"{"program":"rg","args":["--pre","sh","foo"]}"#).is_err());
    assert!(parse_inspect_args(r#"{"program":"rg","args":["--pre=sh","foo"]}"#).is_err());

    // 合法 git 只读子命令及任意只读旗标（含 --ignored / --first-parent 等）。
    assert!(
        parse_inspect_args(r#"{"program":"git","args":["status","--short","--ignored"]}"#).is_ok()
    );
    assert!(parse_inspect_args(r#"{"program":"git","args":["diff","--stat","--","src"]}"#).is_ok());
    assert!(
        parse_inspect_args(
            r#"{"program":"git","args":["log","--oneline","--first-parent","-n","5"]}"#
        )
        .is_ok()
    );
    assert!(parse_inspect_args(r#"{"program":"git","args":["diff","main...HEAD"]}"#).is_ok());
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

    // 拒绝 file -C（写魔数文件）与 diff --output。
    assert!(parse_inspect_args(r#"{"program":"file","args":["-C","Cargo.toml"]}"#).is_err());
    assert!(
        parse_inspect_args(r#"{"program":"diff","args":["--output=out.diff","a","b"]}"#).is_err()
    );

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
    // 1. 只读 git 子命令放行与高危写选项拒绝。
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

    // 2. 只读查看程序 ls / stat / file / diff / find。
    assert!(parse_inspect_args(r#"{"program":"ls","args":["-la","src"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"stat","args":["Cargo.toml"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"file","args":["-b","Cargo.toml"]}"#).is_ok());
    assert!(parse_inspect_args(r#"{"program":"diff","args":["-u","a.rs","b.rs"]}"#).is_ok());
    assert!(
        parse_inspect_args(
            r#"{"program":"find","args":["-L","src","-maxdepth","2","-name","*.rs","-ls"]}"#
        )
        .is_ok()
    );
    // find 严禁任何执行/删除/写文件谓词。
    assert!(parse_inspect_args(r#"{"program":"find","args":["src","-delete"]}"#).is_err());
    assert!(
        parse_inspect_args(r#"{"program":"find","args":["src","-exec","rm","{}","+"]}"#).is_err()
    );
    assert!(
        parse_inspect_args(r#"{"program":"find","args":["src","-fprint","out.txt"]}"#).is_err()
    );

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
async fn inspect_command_allows_readable_abs_paths_and_handles_bsd_find_and_hints() {
    let dir = std::env::temp_dir().join(format!(
        "lx-inspect-plan-fix-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let other = std::env::temp_dir().join(format!(
        "lx-inspect-other-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(dir.join("sub")).expect("mkdir sub");
    std::fs::write(dir.join("sub/demo.txt"), "ok\n").expect("write demo");
    std::fs::create_dir_all(&other).expect("mkdir other");
    std::fs::write(other.join("ext.txt"), "ext\n").expect("write ext");

    // 1. 支持跨工作区的可读绝对路径与 cwd（OS 只读沙箱内执行）。
    let raw_abs = serde_json::json!({
        "program": "ls",
        "args": ["-la", other.to_string_lossy()],
        "cwd": other.to_string_lossy()
    })
    .to_string();
    let exec_ls = execute_inspect_command_with_allowed(&dir, &raw_abs, None).await;
    match exec_ls {
        ToolExecutionResult::InspectCommand(ref r) => {
            assert_eq!(r.exit_code, 0);
            assert!(r.output.contains("ext.txt"), "output: {}", r.output);
        }
        other => panic!("abs path ls should exit 0: {other:?}"),
    }

    // 2. find 省略起始路径（如 -maxdepth 2 -type f）、-L、-ls 与 -- 在 macOS BSD find 下均应 exit 0。
    for raw in [
        r#"{"program":"find","args":["-maxdepth","2","-type","f"]}"#,
        r#"{"program":"find","args":["-L","-maxdepth","2","-type","f"]}"#,
        r#"{"program":"find","args":[".","-type","f","-ls"]}"#,
        r#"{"program":"find","args":["--","sub","-type","f"]}"#,
    ] {
        let res = execute_inspect_command_with_allowed(&dir, raw, None).await;
        assert!(
            matches!(res, crate::chat::tools::ToolExecutionResult::InspectCommand(ref r) if r.exit_code == 0),
            "find case {raw} should exit 0: {res:?}"
        );
    }

    // 3. ls -maxdepth 提示改用 find；stat -ld 提示改用 ls。
    let ls_hint = parse_inspect_args(r#"{"program":"ls","args":[".","-maxdepth","2"]}"#)
        .expect_err("ls -maxdepth");
    assert!(ls_hint.contains("find"), "{ls_hint}");
    let stat_hint =
        parse_inspect_args(r#"{"program":"stat","args":["-ld","."]}"#).expect_err("stat -ld");
    assert!(stat_hint.contains("ls"), "{stat_hint}");

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other);
}

#[test]
fn typed_parse_separates_git_shape_errors_from_policy_denials() {
    // A1: 漏子命令 / 选项占子命令位 / 空 args -> Shape (InvalidArguments) 且带合法示例。
    for raw in [
        r#"{"program":"git","args":[]}"#,
        r#"{"program":"git","args":["--stat","HEAD"]}"#,
        r#"{"program":"git","args":["--name-only"]}"#,
    ] {
        let err = parse_inspect_args_typed(raw, None, None).expect_err(raw);
        assert!(
            matches!(err, InspectArgError::Shape(_)),
            "expected Shape for {raw}, got {err:?}"
        );
        assert!(
            err.message().contains("diff"),
            "expected subcommand example in message: {}",
            err.message()
        );
        assert_eq!(
            err.to_tool_failure().code,
            ToolErrorCode::InvalidArguments,
            "shape error maps to InvalidArguments"
        );
    }

    // A2: 非白名单子命令、危险全局选项、禁用程序 -> Policy (PermissionDenied)。
    let mut only_ls = BTreeSet::new();
    only_ls.insert("ls".to_string());
    for (raw, allowed) in [
        (
            r#"{"program":"git","args":["config","--get","remote.origin.url"]}"#,
            None,
        ),
        (
            r#"{"program":"git","args":["-c","core.pager=sh","status"]}"#,
            None,
        ),
        (r#"{"program":"sh","args":["-c","echo hi"]}"#, None),
        (
            r#"{"program":"git","args":["--stat","HEAD"]}"#,
            Some(&only_ls),
        ),
    ] {
        let err = parse_inspect_args_typed(raw, allowed, None).expect_err(raw);
        assert!(
            matches!(err, InspectArgError::Policy(_)),
            "expected Policy for {raw}, got {err:?}"
        );
        assert_eq!(
            err.to_tool_failure().code,
            ToolErrorCode::PermissionDenied,
            "policy error maps to PermissionDenied"
        );
    }
}

#[tokio::test]
async fn ls_repeated_program_name_emits_hint_on_nonzero_without_breaking_literal_ls_file() {
    let dir = std::env::temp_dir().join(format!(
        "lx-inspect-ls-hint-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(dir.join("ls"), "literal file\n").expect("write literal ls");

    // A3a: 重复传 program 名 `["ls", "-la"]` 失败时，保留原 argv/exit_code 并附加英文提示。
    let res = execute_inspect_command(&dir, r#"{"program":"ls","args":["ls","-la"]}"#).await;
    match &res {
        ToolExecutionResult::InspectCommand(ic) => {
            assert_eq!(ic.args, vec!["ls", "-la"]);
            assert_ne!(ic.exit_code, 0);
            let rendered = format_inspect_for_model(ic);
            assert!(
                rendered.contains("args should not repeat the program name 'ls'"),
                "expected repeat-program hint, got:\n{rendered}"
            );
        }
        other => panic!("expected InspectCommand, got {other:?}"),
    }

    // A3b: `ls -- ls` 操作名为 `ls` 的真实文件必须成功且不触发提示。
    let ok = execute_inspect_command(&dir, r#"{"program":"ls","args":["--","ls"]}"#).await;
    match &ok {
        ToolExecutionResult::InspectCommand(ic) => {
            assert_eq!(ic.exit_code, 0);
            assert!(ic.output.contains("ls"), "output: {}", ic.output);
            let rendered = format_inspect_for_model(ic);
            assert!(!rendered.contains("args should not repeat"));
        }
        other => panic!("expected InspectCommand, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn git_global_override_and_delete_options_remain_policy_denied() {
    for raw in [
        r#"{"program":"git","args":["-C","/tmp","status"]}"#,
        r#"{"program":"git","args":["--bare","status"]}"#,
        r#"{"program":"git","args":["--delete","main"]}"#,
        r#"{"program":"git","args":["-D","main"]}"#,
    ] {
        let err = parse_inspect_args_typed(raw, None, None).expect_err("must be rejected");
        assert!(
            matches!(err, InspectArgError::Policy(_)),
            "expected Policy error for {raw}, got {err:?}"
        );
    }
}

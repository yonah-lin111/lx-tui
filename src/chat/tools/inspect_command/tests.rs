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

//! `glob` 工具单元测试：通配匹配、`.gitignore`、跨工作区绝对路径、mtime 排序与截断。

use std::fs;
use std::path::PathBuf;

use crate::chat::tools::{ToolContext, ToolErrorCode, ToolExecutionResult, execute};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-glob-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn glob_matches_patterns_supports_abs_paths_and_respects_limit() {
    let ws = temp_dir("basic");
    let other = temp_dir("other");
    fs::create_dir_all(ws.join("src/sub")).expect("mkdir src/sub");
    fs::create_dir_all(ws.join(".git")).expect("mkdir .git");
    fs::write(ws.join("src/a.rs"), "fn a() {}\n").expect("write a");
    fs::write(ws.join("src/sub/b.rs"), "fn b() {}\n").expect("write b");
    fs::write(ws.join("README.md"), "# hi\n").expect("write readme");
    fs::write(ws.join(".git/config"), "[core]\n").expect("write git config");
    fs::write(other.join("ext.md"), "# ext\n").expect("write ext");

    let ctx = ToolContext::new(ws.clone());

    // 1. 匹配所有 .rs 文件，自动排除 .git 且不命中 README.md。
    let res = execute(&ctx, "glob", r#"{"pattern":"**/*.rs"}"#);
    match res {
        ToolExecutionResult::Glob {
            paths,
            total_matched,
            truncated,
            ..
        } => {
            assert_eq!(total_matched, 2);
            assert!(!truncated);
            assert!(paths.iter().any(|p| p.ends_with("src/a.rs")));
            assert!(paths.iter().any(|p| p.ends_with("src/sub/b.rs")));
        }
        other => panic!("expected Glob, got: {other:?}"),
    }

    // 2. limit 截断置 truncated = true。
    let capped = execute(&ctx, "glob", r#"{"pattern":"**/*.rs","limit":1}"#);
    match capped {
        ToolExecutionResult::Glob {
            paths,
            total_matched,
            truncated,
            ..
        } => {
            assert_eq!(paths.len(), 1);
            assert_eq!(total_matched, 2);
            assert!(truncated);
        }
        other => panic!("expected capped Glob, got: {other:?}"),
    }

    // 3. 跨工作区绝对路径查找。
    let abs = execute(
        &ctx,
        "glob",
        &serde_json::json!({
            "pattern": "*.md",
            "path": other.to_string_lossy()
        })
        .to_string(),
    );
    match abs {
        ToolExecutionResult::Glob { paths, .. } => {
            assert_eq!(paths.len(), 1);
            assert!(paths[0].ends_with("ext.md"));
        }
        other => panic!("expected abs Glob, got: {other:?}"),
    }

    // 4. 不存在目录返回 NotFound。
    let missing = execute(&ctx, "glob", r#"{"pattern":"*","path":"no_such_dir"}"#);
    assert!(matches!(
        missing,
        ToolExecutionResult::Failed {
            code: ToolErrorCode::NotFound,
            ..
        }
    ));

    let _ = fs::remove_dir_all(&ws);
    let _ = fs::remove_dir_all(&other);
}

#[test]
fn glob_honors_gitignore_and_skips_dir_or_broken_symlinks_and_negation() {
    let ws = temp_dir("gitignore");
    // 初始化 .git 目录让 ignore crate 启用 .gitignore 规则。
    fs::create_dir_all(ws.join(".git")).expect("mkdir .git");
    fs::create_dir_all(ws.join("target")).expect("mkdir target");
    fs::create_dir_all(ws.join("src")).expect("mkdir src");
    fs::create_dir_all(ws.join("real_dir")).expect("mkdir real_dir");
    fs::write(ws.join(".gitignore"), "target/\n*.ignored.rs\n").expect("write gitignore");
    fs::write(ws.join("target/gen.rs"), "fn gen() {}\n").expect("write gen.rs");
    fs::write(ws.join("src/skip.ignored.rs"), "fn skip() {}\n").expect("write skip");
    fs::write(ws.join("src/keep.rs"), "fn keep() {}\n").expect("write keep");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(ws.join("real_dir"), ws.join("dir_link.rs"))
            .expect("dir symlink");
        std::os::unix::fs::symlink(ws.join("missing_target"), ws.join("broken_link.rs"))
            .expect("broken symlink");
    }

    let ctx = ToolContext::new(ws.clone());
    let res = execute(&ctx, "glob", r#"{"pattern":"**/*.rs"}"#);
    match res {
        ToolExecutionResult::Glob {
            paths,
            total_matched,
            ..
        } => {
            assert_eq!(
                total_matched, 1,
                "expected only src/keep.rs, got: {paths:?}"
            );
            assert!(paths[0].ends_with("src/keep.rs"));
        }
        other => panic!("expected Glob, got: {other:?}"),
    }

    let neg = execute(&ctx, "glob", r#"{"pattern":"!*.rs"}"#);
    assert!(matches!(
        neg,
        ToolExecutionResult::Failed {
            code: ToolErrorCode::PatternInvalid,
            ..
        }
    ));

    let _ = fs::remove_dir_all(&ws);
}

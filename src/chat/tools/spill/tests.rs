use super::*;

#[test]
fn spill_exempts_read_and_control_tools() {
    assert!(is_spill_exempt("read"));
    assert!(is_spill_exempt("edit"));
    assert!(is_spill_exempt("write"));
    assert!(is_spill_exempt("mcp_search"));
    assert!(!is_spill_exempt("exec_command"));
    assert!(!is_spill_exempt("mcp_call"));
    assert!(!is_spill_exempt("mcp__codebase-memory-mcp__list_projects"));
    assert!(!is_spill_exempt("search"));
}

#[test]
fn spill_to_path_writes_full_content_and_returns_compact_head_tail_preview() {
    let dir = std::env::temp_dir().join(format!("lx-spill-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file_path = dir.join("call_big.txt");

    let mut content = String::new();
    for i in 0..800 {
        content.push_str(&format!("line-{i:04}: payload payload payload payload\n"));
    }
    assert!(content.len() > TOOL_OUTPUT_SPILL_THRESHOLD_BYTES);

    let preview = spill_to_path(&file_path, &content).expect("spilled preview");
    assert!(file_path.exists(), "full output file must exist on disk");
    assert_eq!(
        std::fs::read_to_string(&file_path).expect("read back"),
        content
    );
    assert!(preview.contains("Full output saved to:"));
    assert!(preview.contains("line-0000:"));
    assert!(preview.contains("line-0799:"));
    assert!(preview.contains("bytes omitted"));
    assert!(preview.len() < 6 * 1024, "preview must stay compact");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spill_handles_multibyte_utf8_safely() {
    let dir = std::env::temp_dir().join(format!("lx-spill-utf8-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file_path = dir.join("call_utf8.txt");
    let content = "中文日志输出行内容测试\n".repeat(1200);
    let preview = spill_to_path(&file_path, &content).expect("utf8 preview");
    assert!(preview.contains("--- Head preview ---"));
    assert!(preview.contains("--- Tail preview ---"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spill_raw_output_respects_20k_threshold() {
    assert!(spill_raw_output("sess-1", "call-small", "small").is_none());
    assert!(spill_raw_output("", "call-empty-sess", &"x".repeat(30 * 1024)).is_none());
}

#[test]
fn extract_spilled_path_supports_preview_and_raw_process_note() {
    let p = Path::new("/tmp/lx-test/call_1.txt");
    let raw_note = format_raw_spilled_note(p, 70_000);
    assert_eq!(
        extract_spilled_path(&raw_note),
        Some("/tmp/lx-test/call_1.txt")
    );

    let preview = format_spilled_preview(p, &"line\n".repeat(100));
    assert_eq!(
        extract_spilled_path(&preview),
        Some("/tmp/lx-test/call_1.txt")
    );
}

#[test]
fn spilled_preview_preserves_mid_output_diagnostics_and_keeps_raw_file_intact() {
    let dir = std::env::temp_dir().join(format!("lx-spill-test-mid-diag-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file_path = dir.join("call_mid_diag.txt");
    let head_noise = "compiling crate info line\n".repeat(500);
    // 20 条低优先级 `test result: ok.` 绝不能饿死后方真正的 `error[E...]` 与 `FAILED` 行。
    let ok_suites: String = (1..=20)
        .map(|i| format!("test result: ok. {i} passed; 0 failed; 0 ignored\n"))
        .collect();
    let mid_diag = format!(
        "{ok_suites}error[E0425]: cannot find value `missing_field` in this scope\n\
         test config::tests::loads_favorites ... FAILED\n\
         thread 'config::tests::loads_favorites' panicked at src/config.rs:42:5\n"
    );
    let tail_noise = "trailing build log line\n".repeat(500);
    let content = format!("{head_noise}{mid_diag}{tail_noise}");
    assert!(content.len() > TOOL_OUTPUT_SPILL_THRESHOLD_BYTES);

    let preview = spill_to_path(&file_path, &content).expect("preview");
    assert!(preview.contains("--- Key diagnostics from omitted middle ---"));
    assert!(preview.contains("error[E0425]: cannot find value `missing_field`"));
    assert!(preview.contains("loads_favorites ... FAILED"));
    assert!(preview.contains("panicked at src/config.rs:42:5"));
    assert_eq!(
        std::fs::read_to_string(&file_path).expect("raw file"),
        content,
        "spilled raw file must remain verbatim"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

//! Hook 超长输出落盘与截断预览测试。

use crate::chat::hooks::output_spill::{HookOutputSpiller, head_tail_truncate};

#[tokio::test]
async fn spill_writes_oversized_text_and_returns_preview_with_path() {
    let base = std::env::temp_dir().join(format!("lx-hook-spill-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);

    let spiller = HookOutputSpiller::in_base_dir(base.clone(), "sess/1");
    let small = "short text".to_string();
    assert_eq!(
        spiller
            .maybe_spill_with_limit(small.clone(), Some(100))
            .await,
        small
    );

    let large = (0..400)
        .map(|i| format!("line-{i:04}: payload-content\n"))
        .collect::<String>();
    let spilled = spiller
        .maybe_spill_with_limit(large.clone(), Some(120))
        .await;
    assert!(spilled.contains("Full hook output saved to: "));
    assert!(spilled.contains("line-0000"));
    assert!(spilled.contains("line-0399"));

    let path_str = spilled
        .split("Full hook output saved to: ")
        .nth(1)
        .expect("footer path")
        .trim();
    let saved = std::fs::read_to_string(path_str).expect("read spill file");
    assert_eq!(saved, large);

    // limit = None or Some(0) disables spilling
    assert_eq!(
        spiller.maybe_spill_with_limit(large.clone(), None).await,
        large
    );
    assert_eq!(
        spiller.maybe_spill_with_limit(large.clone(), Some(0)).await,
        large
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn head_tail_truncate_respects_utf8_boundaries() {
    let utf8 = "你好世界".repeat(100);
    let truncated = head_tail_truncate(&utf8, 25);
    assert!(truncated.contains("chars truncated"));
    assert!(truncated.len() < utf8.len());
}

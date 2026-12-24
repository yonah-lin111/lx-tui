use super::*;

#[test]
fn resolve_tool_output_root_separates_prod_and_dev() {
    let home = Path::new("/tmp/fake-home");
    assert_eq!(
        resolve_tool_output_root(home, false),
        PathBuf::from("/tmp/fake-home/.lx-t/tool-outputs")
    );
    assert_eq!(
        resolve_tool_output_root(home, true),
        PathBuf::from("/tmp/fake-home/.lx-t-dev/tool-outputs")
    );
}

#[test]
fn sanitize_path_component_strips_traversal_and_prevents_collisions() {
    let sanitized = sanitize_path_component("../sess/1:2");
    assert!(sanitized.starts_with("___sess_1_2_"), "{sanitized}");
    assert!(!sanitized.contains('/') && !sanitized.contains(".."));
    assert_eq!(sanitize_path_component("call_abc-123"), "call_abc-123");
    assert_ne!(
        sanitize_path_component("sess:a"),
        sanitize_path_component("sess_a"),
        "sanitized components must not collide with raw underscore IDs"
    );
    let long_a = format!("{}a", "x".repeat(100));
    let long_b = format!("{}b", "x".repeat(100));
    let sa = sanitize_path_component(&long_a);
    let sb = sanitize_path_component(&long_b);
    assert!(sa.len() <= 96 && sb.len() <= 96);
    assert_ne!(sa, sb);
}

#[test]
fn cleanup_stale_in_root_removes_only_expired_session_dirs() {
    let root = std::env::temp_dir().join(format!("lx-tool-output-cleanup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let session_dir = root.join("sess-old");
    std::fs::create_dir_all(&session_dir).expect("mkdir");
    std::fs::write(session_dir.join("c1.txt"), "hello").expect("write");

    // 传入未来时间模拟超期。
    let future = SystemTime::now() + Duration::from_secs(10);
    let removed = cleanup_stale_in_root(&root, Duration::from_secs(1), future);
    assert_eq!(removed, 1);
    assert!(!session_dir.exists());

    let _ = std::fs::remove_dir_all(&root);
}

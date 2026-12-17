//! 单元测试；仅测试构建编译。
use super::*;
use crate::app::files::{FilesPath, FolderStage, PathStyle};
use crate::app::update;

#[tokio::test]
async fn local_streaming_list_loads_temp_dir_and_preview() {
    let base = std::env::temp_dir().join(format!("lx-tui-files-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("sub")).expect("mkdir");
    std::fs::write(base.join("hello.rs"), "fn main() {}\n").expect("write");
    std::fs::write(base.join(".hidden"), "secret").expect("write hidden");

    let mut state = AppState::demo();
    let sessions = HashMap::new();
    let mut mgr = FilesBrowserManager::new();

    let style = if cfg!(windows) {
        PathStyle::Windows
    } else {
        PathStyle::Posix
    };
    let target = FilesPath::parse(&base.to_string_lossy(), style).expect("parse path");
    update::files::navigate_to(&mut state, target.clone());
    mgr.pump(&mut state, &sessions);

    while let Some(ev) = mgr.recv().await {
        let done = matches!(ev, FilesIoEvent::Done { .. });
        update::files::apply_io_event(&mut state, ev);
        if done {
            break;
        }
    }

    assert_eq!(
        state.files_panel.stage,
        FolderStage::Loaded { truncated: false }
    );
    let names: Vec<&str> = state
        .files_panel
        .entries
        .iter()
        .map(|e| e.name.as_str())
        .collect();
    assert!(names.contains(&"sub"));
    assert!(names.contains(&"hello.rs"));
    assert!(names.contains(&".hidden"));

    // 测试只读预览
    update::files::open_preview(
        &mut state,
        target.join("hello.rs"),
        "hello.rs".to_string(),
        Some(13),
    );
    mgr.pump(&mut state, &sessions);
    if let Some(ev) = mgr.recv().await {
        update::files::apply_io_event(&mut state, ev);
    }
    let preview = state.files_panel.preview.as_ref().expect("preview");
    assert!(matches!(
        preview.content,
        crate::app::files::PreviewContent::Text {
            truncated: false,
            ..
        }
    ));

    let _ = std::fs::remove_dir_all(&base);
}

use super::*;
use crate::app::files::{FileEntry, FileEntryKind, SearchHit};

fn file(name: &str) -> FileEntry {
    FileEntry {
        name: name.to_string(),
        kind: FileEntryKind::File,
        size: Some(42),
        modified_secs: None,
        is_hidden: name.starts_with('.'),
        is_dummy: false,
    }
}

#[test]
fn stale_ticket_events_are_ignored() {
    let mut state = AppState::demo();
    navigate_to(&mut state, FilesPath::Posix("/a".into()));
    let old_ticket = state.files_panel.active_list_ticket;
    navigate_to(&mut state, FilesPath::Posix("/b".into()));
    let new_ticket = state.files_panel.active_list_ticket;
    assert_ne!(old_ticket, new_ticket);

    assert!(!apply_io_event(
        &mut state,
        FilesIoEvent::Part {
            ticket: old_ticket,
            entries: vec![file("old.rs")],
        }
    ));
    assert!(state.files_panel.entries.is_empty());

    assert!(apply_io_event(
        &mut state,
        FilesIoEvent::Part {
            ticket: new_ticket,
            entries: vec![file("new.rs")],
        }
    ));
    assert!(apply_io_event(
        &mut state,
        FilesIoEvent::Done {
            ticket: new_ticket,
            resolved_dir: FilesPath::Posix("/b".into()),
            truncated: false,
        }
    ));
    assert_eq!(state.files_panel.entries.len(), 1);
    assert_eq!(state.files_panel.entries[0].name, "new.rs");
    assert_eq!(state.files_panel.lru.len(), 1);
}

#[test]
fn navigating_to_cached_dir_hits_lru_without_pending_io() {
    let mut state = AppState::demo();
    navigate_to(&mut state, FilesPath::Posix("/cached".into()));
    let ticket = state.files_panel.active_list_ticket;
    let _ = state.files_panel.take_pending_list();
    apply_io_event(
        &mut state,
        FilesIoEvent::Part {
            ticket,
            entries: vec![file("readme.md")],
        },
    );
    apply_io_event(
        &mut state,
        FilesIoEvent::Done {
            ticket,
            resolved_dir: FilesPath::Posix("/cached".into()),
            truncated: false,
        },
    );

    navigate_to(&mut state, FilesPath::Posix("/other".into()));
    let _ = state.files_panel.take_pending_list();
    navigate_to(&mut state, FilesPath::Posix("/cached".into()));
    assert!(state.files_panel.pending_list.is_none());
    assert_eq!(state.files_panel.entries.len(), 1);
    assert_eq!(state.files_panel.entries[0].name, "readme.md");
}

#[test]
fn workspace_switch_preserves_memory_between_local_and_remote() {
    use crate::app::state::Workspace;
    use crate::app::state::workspace::WorkspaceRemote;
    use crate::config::remote::{RemoteAuthType, RemoteHostConfig, RemoteOs};

    let mut state = AppState::demo();
    state.remote_config.hosts.push(RemoteHostConfig {
        id: "windows-box".into(),
        name: "win-box".into(),
        os: Some(RemoteOs::Windows),
        ip: "127.0.0.1:22".into(),
        username: "tester".into(),
        auth_type: RemoteAuthType::Password,
        password: String::new(),
        private_key_path: String::new(),
        passphrase: String::new(),
        host_key_fingerprint: None,
    });
    state.workspaces.push(Workspace::single_remote(
        "win-box".into(),
        WorkspaceRemote {
            host_id: "windows-box".into(),
            display_target: "win-box".into(),
            scope_key: crate::app::state::workspace::remote_workspace_key("windows-box"),
            host_available: true,
        },
    ));
    state.right_tab = RightTab::Files;

    sync_active_workspace(&mut state, false);
    navigate_to(&mut state, FilesPath::Posix("/tmp".into()));
    let t1 = state.files_panel.active_list_ticket;
    apply_io_event(
        &mut state,
        FilesIoEvent::Done {
            ticket: t1,
            resolved_dir: FilesPath::Posix("/tmp".into()),
            truncated: false,
        },
    );

    crate::app::update::switch_workspace(&mut state, 1);
    assert!(matches!(
        state.files_panel.scope,
        FilesScope::Remote {
            os: Some(RemoteOs::Windows),
            ..
        }
    ));
    navigate_to(&mut state, FilesPath::Windows("D:/work".into()));
    let t2 = state.files_panel.active_list_ticket;
    apply_io_event(
        &mut state,
        FilesIoEvent::Done {
            ticket: t2,
            resolved_dir: FilesPath::Windows("D:/work".into()),
            truncated: false,
        },
    );

    crate::app::update::switch_workspace(&mut state, 0);
    assert_eq!(state.files_panel.scope, FilesScope::Local);
    assert_eq!(
        state.files_panel.current_dir,
        Some(FilesPath::Posix("/tmp".into()))
    );

    crate::app::update::switch_workspace(&mut state, 1);
    assert_eq!(
        state.files_panel.current_dir,
        Some(FilesPath::Windows("D:/work".into()))
    );
}

#[test]
fn keyboard_commands_filter_backspace_parent_path_jump_and_favorites() {
    use crate::input::files::FilesCommand;

    let mut state = AppState::demo();
    state.files_panel.current_dir = Some(FilesPath::Posix("/Users/yonah".into()));
    state.files_panel.entries = vec![file("alpha.rs"), file(".env")];
    state.files_panel.recompute_filter();

    // 输入搜索词过滤
    assert!(handle_command(
        &mut state,
        FilesCommand::SearchInput('a'),
        10
    ));
    assert_eq!(state.files_panel.filter.text(), "a");
    assert_eq!(state.files_panel.filtered_indices.len(), 1);

    // Backspace 先删搜索词，不跳父目录
    assert!(handle_command(&mut state, FilesCommand::Backspace, 10));
    assert!(state.files_panel.filter.text().is_empty());
    assert_eq!(
        state.files_panel.current_dir,
        Some(FilesPath::Posix("/Users/yonah".into()))
    );

    // 输入绝对路径 `/etc` 并按回车快捷跳转
    state.files_panel.filter.insert_str("/etc");
    on_filter_changed(&mut state);
    assert!(handle_command(&mut state, FilesCommand::Activate, 10));
    assert_eq!(
        state.files_panel.current_dir,
        Some(FilesPath::Posix("/etc".into()))
    );
    assert!(state.files_panel.filter.text().is_empty());

    // 收藏当前目录并验证开关抽屉与作用域过滤
    assert!(add_selected_to_favorites(&mut state));
    assert_eq!(state.files_panel.scoped_favorites().len(), 1);
    assert!(state.files_panel.favorites_dirty);
    assert!(handle_command(
        &mut state,
        FilesCommand::ToggleFavorites,
        10
    ));
    assert!(state.files_panel.favorites_open);
    assert_eq!(state.files_panel.sub_focus, FilesSubFocus::Favorites);

    // 从收藏移除
    assert!(remove_favorite_at(&mut state, 0));
    assert!(state.files_panel.scoped_favorites().is_empty());
}

#[test]
fn path_browse_change_discards_stale_hits_and_cancels_ticket() {
    let mut state = AppState::demo();
    state.files_panel.current_dir = Some(FilesPath::Posix("/repo".into()));
    state.files_panel.filter.insert_str("/etc/");
    on_filter_changed(&mut state);
    assert!(fire_debounced_search(&mut state));
    let req = state
        .files_panel
        .pending_search
        .take()
        .expect("search request");
    apply_io_event(
        &mut state,
        FilesIoEvent::SearchPart {
            ticket: req.ticket,
            hits: vec![SearchHit {
                rel_path: "hosts".into(),
                full_path: FilesPath::Posix("/etc/hosts".into()),
                name: "hosts".into(),
                kind: FileEntryKind::File,
                size: Some(1),
                is_hidden: false,
            }],
        },
    );
    let old_ticket = state.files_panel.active_search_ticket;
    state.files_panel.filter.clear();
    state.files_panel.filter.insert_str("/var/");
    on_filter_changed(&mut state);
    assert_ne!(state.files_panel.active_search_ticket, old_ticket);
    assert!(state.files_panel.search_hits.is_empty());
    assert!(!state.files_panel.search_loading);
}

#[test]
fn favorites_end_scrolls_to_selected_entry_with_drawer_height() {
    use crate::config::files_favorites::FilesFavoriteRecord;
    let mut state = AppState::demo();
    state.files_panel.scope = FilesScope::Local;
    state.files_panel.favorites_open = true;
    state.files_panel.sub_focus = FilesSubFocus::Favorites;
    for idx in 0..8 {
        state.files_panel.favorites.push(FilesFavoriteRecord {
            scope_key: "local".into(),
            path: format!("/repo/{idx}"),
            name: format!("{idx}"),
            is_dir: true,
        });
    }
    // page_rows=7 -> 抽屉可见 3 行；End 应选中 7 并滚动到 5。
    assert!(select_edge(&mut state, true, 7));
    assert_eq!(state.files_panel.favorites_selected, 7);
    assert_eq!(state.files_panel.favorites_scroll, 5);
}

#[test]
fn filter_input_supports_prompt_shortcuts_paste_and_three_way_ctrl_c() {
    use crate::input::files::FilesCommand;

    let mut state = AppState::demo();
    state.files_panel.current_dir = Some(FilesPath::Posix("/Users/yonah".into()));

    // 1. 粘贴路径文本到过滤框
    assert!(paste_filter(&mut state, "/etc/nginx"));
    assert_eq!(state.files_panel.filter.text(), "/etc/nginx");

    // 2. Ctrl+W 向前删词 & Ctrl+Z 撤销 & Ctrl+Shift+Z 重做
    assert!(handle_command(
        &mut state,
        FilesCommand::SearchDeleteWordBackward,
        10
    ));
    assert_eq!(state.files_panel.filter.text(), "/etc/");
    assert!(handle_command(&mut state, FilesCommand::SearchUndo, 10));
    assert_eq!(state.files_panel.filter.text(), "/etc/nginx");
    assert!(handle_command(&mut state, FilesCommand::SearchRedo, 10));
    assert_eq!(state.files_panel.filter.text(), "/etc/");

    // 3. Ctrl+Shift+A 全选 + Ctrl+C 复制选区
    assert!(handle_command(
        &mut state,
        FilesCommand::SearchSelectAll,
        10
    ));
    state.effects.clear();
    assert!(handle_command(&mut state, FilesCommand::CopyOrClear, 10));
    assert!(matches!(
        state.effects.last(),
        Some(Effect::CopyToClipboard { text, .. }) if text == "/etc/"
    ));

    // 4. 清除选区后再按 Ctrl+C 清空搜索框
    state.files_panel.filter.clear_selection();
    assert!(handle_command(&mut state, FilesCommand::CopyOrClear, 10));
    assert!(state.files_panel.filter.text().is_empty());

    // 5. 搜索框为空时再按 Ctrl+C 复制当前路径
    state.effects.clear();
    assert!(handle_command(&mut state, FilesCommand::CopyOrClear, 10));
    assert!(matches!(
        state.effects.last(),
        Some(Effect::CopyToClipboard { text, .. }) if text == "/Users/yonah"
    ));
}

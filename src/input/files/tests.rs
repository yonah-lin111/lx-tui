//! 单元测试；仅测试构建编译。
use super::*;

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

#[test]
fn maps_navigation_shortcuts_and_prompt_parity_edit_chords() {
    assert_eq!(
        files_key(key(KeyCode::Up, KeyModifiers::NONE)),
        Some(FilesCommand::Move(-1))
    );
    assert_eq!(
        files_key(key(KeyCode::Up, KeyModifiers::ALT)),
        Some(FilesCommand::GoParent)
    );
    assert_eq!(
        files_key(key(KeyCode::Char('h'), KeyModifiers::CONTROL)),
        Some(FilesCommand::ToggleHidden)
    );
    assert_eq!(
        files_key(key(KeyCode::Char('f'), KeyModifiers::CONTROL)),
        Some(FilesCommand::ToggleFavorites)
    );
    assert_eq!(
        files_key(key(KeyCode::Char('b'), KeyModifiers::CONTROL)),
        None
    );
    assert_eq!(
        files_key(key(KeyCode::Char('r'), KeyModifiers::CONTROL)),
        Some(FilesCommand::Refresh)
    );
    assert_eq!(
        files_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Some(FilesCommand::CopyOrClear)
    );
    assert_eq!(
        files_key(key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
        Some(FilesCommand::SearchCut)
    );
    assert_eq!(
        files_key(key(
            KeyCode::Char('a'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT
        )),
        Some(FilesCommand::SearchSelectAll)
    );
    assert_eq!(
        files_key(key(KeyCode::Char('z'), KeyModifiers::CONTROL)),
        Some(FilesCommand::SearchUndo)
    );
    assert_eq!(
        files_key(key(
            KeyCode::Char('z'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT
        )),
        Some(FilesCommand::SearchRedo)
    );
    assert_eq!(
        files_key(key(KeyCode::Char('u'), KeyModifiers::CONTROL)),
        Some(FilesCommand::SearchDeleteToLineStart)
    );
    assert_eq!(
        files_key(key(KeyCode::Char('k'), KeyModifiers::CONTROL)),
        Some(FilesCommand::SearchDeleteToLineEnd)
    );
    assert_eq!(
        files_key(key(KeyCode::Char('w'), KeyModifiers::CONTROL)),
        Some(FilesCommand::SearchDeleteWordBackward)
    );
    assert_eq!(
        files_key(key(KeyCode::Left, KeyModifiers::ALT)),
        Some(FilesCommand::SearchWordLeft)
    );
    assert_eq!(
        files_key(key(KeyCode::Right, KeyModifiers::ALT)),
        Some(FilesCommand::SearchWordRight)
    );
}

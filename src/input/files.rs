//! 右侧 `Files` 面板键盘映射（纯按键翻译，不感知状态）。

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// `Files` 面板键盘命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilesCommand {
    Move(isize),
    Page(isize),
    Home,
    End,
    Activate,
    GoParent,
    Backspace,
    Escape,
    ToggleHidden,
    ToggleFavorites,
    Refresh,
    CopyPath,
    SearchInput(char),
    SearchDelete,
    SearchLeft,
    SearchRight,
    SearchHome,
    SearchEnd,
}

/// 将 `FocusedContainer::Files` 下的按键翻译为 `FilesCommand`；未映射按键返回 `None`（吞掉）。
pub fn files_key(key: KeyEvent) -> Option<FilesCommand> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let ctrl_or_super = key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    if ctrl_or_super && !alt {
        return match key.code {
            KeyCode::Char('h' | 'H') => Some(FilesCommand::ToggleHidden),
            KeyCode::Char('b' | 'B') => Some(FilesCommand::ToggleFavorites),
            KeyCode::Char('r' | 'R') => Some(FilesCommand::Refresh),
            KeyCode::Char('c' | 'C') => Some(FilesCommand::CopyPath),
            KeyCode::Char('a' | 'A') => Some(FilesCommand::SearchHome),
            KeyCode::Char('e' | 'E') => Some(FilesCommand::SearchEnd),
            _ => None,
        };
    }

    if alt && !ctrl_or_super {
        return match key.code {
            KeyCode::Up => Some(FilesCommand::GoParent),
            _ => None,
        };
    }

    match key.code {
        KeyCode::Up => Some(FilesCommand::Move(-1)),
        KeyCode::Down => Some(FilesCommand::Move(1)),
        KeyCode::PageUp => Some(FilesCommand::Page(-1)),
        KeyCode::PageDown => Some(FilesCommand::Page(1)),
        KeyCode::Home => Some(FilesCommand::Home),
        KeyCode::End => Some(FilesCommand::End),
        KeyCode::Enter if key.kind != KeyEventKind::Repeat => Some(FilesCommand::Activate),
        KeyCode::Esc if key.kind != KeyEventKind::Repeat => Some(FilesCommand::Escape),
        KeyCode::Backspace => Some(FilesCommand::Backspace),
        KeyCode::Delete => Some(FilesCommand::SearchDelete),
        KeyCode::Left => Some(FilesCommand::SearchLeft),
        KeyCode::Right => Some(FilesCommand::SearchRight),
        KeyCode::Char(ch) if !ctrl_or_super && !alt => Some(FilesCommand::SearchInput(ch)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn maps_navigation_shortcuts_and_search_input() {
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
            files_key(key(KeyCode::Char('r'), KeyModifiers::CONTROL)),
            Some(FilesCommand::Refresh)
        );
        assert_eq!(
            files_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(FilesCommand::CopyPath)
        );
        assert_eq!(
            files_key(key(KeyCode::Char('a'), KeyModifiers::NONE)),
            Some(FilesCommand::SearchInput('a'))
        );
        assert_eq!(
            files_key(key(KeyCode::Enter, KeyModifiers::NONE)),
            Some(FilesCommand::Activate)
        );
        assert_eq!(
            files_key(key(KeyCode::Backspace, KeyModifiers::NONE)),
            Some(FilesCommand::Backspace)
        );
    }
}

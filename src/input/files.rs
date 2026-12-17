//! 右侧 `Files` 面板键盘映射（全面对齐 Prompt 单行搜索框快捷键 + 导航/面板快捷键）。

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
    /// `Ctrl/Cmd+C`：有选区复制选区 → 无选区且有搜索词清空 → 搜索框为空复制当前文件路径。
    CopyOrClear,
    /// `Ctrl/Cmd+X`：剪切搜索框选区。
    SearchCut,
    SearchInput(char),
    SearchDelete,
    SearchLeft,
    SearchRight,
    SearchHome,
    SearchEnd,
    SearchSelectAll,
    SearchWordLeft,
    SearchWordRight,
    SearchDeleteToLineStart,
    SearchDeleteToLineEnd,
    SearchDeleteWordBackward,
    SearchDeleteWordForward,
    SearchUndo,
    SearchRedo,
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
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    if ctrl_or_super && !alt {
        return match key.code {
            KeyCode::Char('c' | 'C') => Some(FilesCommand::CopyOrClear),
            KeyCode::Char('x' | 'X') => Some(FilesCommand::SearchCut),
            KeyCode::Char('a' | 'A') if shift => Some(FilesCommand::SearchSelectAll),
            KeyCode::Char('a' | 'A') => Some(FilesCommand::SearchHome),
            KeyCode::Char('e' | 'E') => Some(FilesCommand::SearchEnd),
            KeyCode::Char('u' | 'U') => Some(FilesCommand::SearchDeleteToLineStart),
            KeyCode::Char('k' | 'K') => Some(FilesCommand::SearchDeleteToLineEnd),
            KeyCode::Char('w' | 'W') => Some(FilesCommand::SearchDeleteWordBackward),
            KeyCode::Char('d' | 'D') => Some(FilesCommand::SearchDelete),
            KeyCode::Char('z' | 'Z') if shift => Some(FilesCommand::SearchRedo),
            KeyCode::Char('z' | '-') => Some(FilesCommand::SearchUndo),
            KeyCode::Char('Z' | 'y' | 'Y' | '.') => Some(FilesCommand::SearchRedo),
            KeyCode::Char('h' | 'H') => Some(FilesCommand::ToggleHidden),
            KeyCode::Char('f' | 'F') => Some(FilesCommand::ToggleFavorites),
            KeyCode::Char('r' | 'R') => Some(FilesCommand::Refresh),
            KeyCode::Backspace => Some(FilesCommand::SearchDeleteWordBackward),
            KeyCode::Delete => Some(FilesCommand::SearchDeleteWordForward),
            KeyCode::Left => Some(FilesCommand::SearchWordLeft),
            KeyCode::Right => Some(FilesCommand::SearchWordRight),
            _ => None,
        };
    }

    if alt && !ctrl_or_super {
        return match key.code {
            KeyCode::Up => Some(FilesCommand::GoParent),
            KeyCode::Left | KeyCode::Char('b' | 'B') => Some(FilesCommand::SearchWordLeft),
            KeyCode::Right | KeyCode::Char('f' | 'F') => Some(FilesCommand::SearchWordRight),
            KeyCode::Char('d' | 'D') => Some(FilesCommand::SearchDeleteWordForward),
            KeyCode::Backspace => Some(FilesCommand::SearchDeleteWordBackward),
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
}

//! todo 面板按键映射测试：`Enter` 家族与修饰键的优先级。

use super::*;

fn map(code: KeyCode, modifiers: KeyModifiers) -> Option<TodoKey> {
    crate::input::todo_key(KeyEvent::new(code, modifiers))
}

#[test]
fn todo_key_maps_enter_variants_in_priority_order() {
    assert_eq!(
        map(KeyCode::Enter, KeyModifiers::NONE),
        Some(TodoKey::Enter),
        "裸 Enter 编辑当前项"
    );
    assert_eq!(
        map(KeyCode::Enter, KeyModifiers::SHIFT),
        Some(TodoKey::ShiftEnter),
        "Shift+Enter 新建独立条目"
    );
    assert_eq!(
        map(KeyCode::Enter, KeyModifiers::SHIFT | KeyModifiers::CONTROL),
        Some(TodoKey::ShiftCtrlEnter),
        "Shift+Ctrl+Enter 新建组内条目"
    );
    assert_eq!(
        map(KeyCode::Enter, KeyModifiers::SHIFT | KeyModifiers::SUPER),
        Some(TodoKey::ShiftCtrlEnter),
        "Shift+Cmd+Enter 与 Shift+Ctrl+Enter 同义"
    );
    assert_eq!(
        map(KeyCode::Enter, KeyModifiers::CONTROL),
        Some(TodoKey::Enter),
        "裸 Ctrl+Enter 不被组合键吞掉"
    );
}

#[test]
fn route_todo_focus_emits_enter_variants() {
    let route = |modifiers| {
        crate::input::route(
            KeyEvent::new(KeyCode::Enter, modifiers),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Todo,
            None,
            false,
        )
    };

    assert_eq!(
        route(KeyModifiers::NONE),
        Some(Routed::Todo(TodoKey::Enter))
    );
    assert_eq!(
        route(KeyModifiers::SHIFT),
        Some(Routed::Todo(TodoKey::ShiftEnter))
    );
    assert_eq!(
        route(KeyModifiers::SHIFT | KeyModifiers::CONTROL),
        Some(Routed::Todo(TodoKey::ShiftCtrlEnter))
    );
    assert_eq!(
        route(KeyModifiers::SHIFT | KeyModifiers::SUPER),
        Some(Routed::Todo(TodoKey::ShiftCtrlEnter))
    );
}

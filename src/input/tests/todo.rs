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
        map(KeyCode::Enter, KeyModifiers::CONTROL),
        Some(TodoKey::CtrlEnter),
        "Ctrl+Enter 新建组内条目"
    );
    for modifiers in [
        KeyModifiers::ALT,
        KeyModifiers::SUPER,
        KeyModifiers::CONTROL | KeyModifiers::ALT,
        KeyModifiers::SHIFT | KeyModifiers::CONTROL,
        KeyModifiers::SHIFT | KeyModifiers::SUPER,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT | KeyModifiers::ALT,
    ] {
        assert_eq!(
            map(KeyCode::Enter, modifiers),
            None,
            "裸 Shift / Ctrl 之外的 Enter 组合一律吞掉：{modifiers:?}"
        );
    }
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
        route(KeyModifiers::CONTROL),
        Some(Routed::Todo(TodoKey::CtrlEnter))
    );
    for modifiers in [
        KeyModifiers::ALT,
        KeyModifiers::SUPER,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        KeyModifiers::SUPER | KeyModifiers::SHIFT,
    ] {
        assert_eq!(
            route(modifiers),
            None,
            "其余 Enter 组合被输入层吞掉：{modifiers:?}"
        );
    }
}

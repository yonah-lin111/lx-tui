//! 单元测试；仅测试构建编译。

use super::*;
use std::cell::RefCell;
use std::rc::Rc;

/// 共享输出缓冲：闭包按写入长度记录步骤发生的位置。
#[derive(Clone, Default)]
struct SharedWriter(Rc<RefCell<Vec<u8>>>);

impl Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 复现退出后鼠标上报泄漏进 shell：drain 必须在 cooked 模式之前、备用屏退出之前完成。
#[test]
fn restore_disables_mouse_before_draining_and_restores_cooked_last() {
    let sink = SharedWriter::default();
    let steps: Rc<RefCell<Vec<(&'static str, usize)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut drain = {
        let sink = sink.clone();
        let steps = Rc::clone(&steps);
        move || {
            steps.borrow_mut().push(("drain", sink.0.borrow().len()));
        }
    };
    let mut restore_cooked = {
        let sink = sink.clone();
        let steps = Rc::clone(&steps);
        move || {
            steps.borrow_mut().push(("cooked", sink.0.borrow().len()));
            Ok(())
        }
    };

    let mut writer = sink.clone();
    restore_terminal(&mut writer, &mut drain, &mut restore_cooked)
        .expect("restore sequence succeeds");

    let output = String::from_utf8(sink.0.borrow().clone()).expect("output is utf8");
    let mouse_off = output
        .find("\x1b[?1003l")
        .expect("mouse reporting disabled");
    let focus_off = output
        .find("\x1b[?1004l")
        .expect("focus reporting disabled");
    let keyboard_off = output
        .find("\x1b[<1u")
        .expect("keyboard enhancement popped");
    let leave_screen = output.find("\x1b[?1049l").expect("alternate screen left");
    let cursor_reset = output.find("\x1b[?12h").expect("cursor blink restored");
    let steps = steps.borrow();
    let step_at = |name: &str| {
        steps
            .iter()
            .find(|(step, _)| *step == name)
            .map(|(_, at)| *at)
            .unwrap_or_else(|| panic!("missing step {name}"))
    };
    let drain_at = step_at("drain");
    let cooked_at = step_at("cooked");

    assert!(
        mouse_off < focus_off,
        "focus reporting must be disabled after mouse reporting"
    );
    assert!(
        focus_off < drain_at,
        "drain must run after focus reporting is disabled"
    );
    assert!(
        mouse_off < drain_at,
        "drain must run after mouse reporting is disabled"
    );
    assert!(
        drain_at <= keyboard_off,
        "keyboard enhancement must be popped after draining"
    );
    assert!(
        keyboard_off < leave_screen,
        "keyboard enhancement must be popped before leaving the alternate screen"
    );
    assert!(
        drain_at <= leave_screen,
        "drain must run before leaving the alternate screen"
    );
    assert!(
        leave_screen < cooked_at,
        "cooked mode must be restored after leaving the alternate screen"
    );
    assert!(
        cursor_reset < cooked_at,
        "cursor blink must be restored before leaving raw mode"
    );
}

#[test]
fn classify_panic_isolates_background_threads_from_active_tui_restore() {
    let main_thread = std::thread::current().id();
    let worker_thread = std::thread::spawn(|| std::thread::current().id())
        .join()
        .expect("worker thread id");

    let alternate = ActiveTuiSession {
        owner: main_thread,
        mode: ActiveTuiMode::Alternate,
    };
    let inline = ActiveTuiSession {
        owner: main_thread,
        mode: ActiveTuiMode::Inline,
    };

    assert_eq!(
        classify_panic(Some(alternate), main_thread),
        PanicDisposition::RestoreAndDefault(ActiveTuiMode::Alternate),
        "主 TUI 线程在备用屏模式 panic 时按 Alternate 恢复"
    );
    assert_eq!(
        classify_panic(Some(inline), main_thread),
        PanicDisposition::RestoreAndDefault(ActiveTuiMode::Inline),
        "主 TUI 线程在行内信任页模式 panic 时按 Inline 恢复"
    );
    assert_eq!(
        classify_panic(Some(alternate), worker_thread),
        PanicDisposition::LogOnlyBackground,
        "后台线程 panic 时不得撕毁仍在运行的主 TUI 终端状态"
    );
    assert_eq!(
        classify_panic(Some(inline), worker_thread),
        PanicDisposition::LogOnlyBackground,
        "行内会话活跃时后台线程 panic 同样只落盘日志"
    );
    assert_eq!(
        classify_panic(None, worker_thread),
        PanicDisposition::DefaultOnly,
        "无活跃 TUI 时交回默认 panic 钩子"
    );
}

#[test]
fn verify_v5_inline_restore_order_and_active_tui_session_owner_guard() {
    // 1. 验证行内模式恢复顺序：关鼠标上报 -> 原始模式下 drain -> 清屏显光标 -> 最后恢复 cooked。
    let sink = SharedWriter::default();
    let steps: Rc<RefCell<Vec<(&'static str, usize)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut drain = {
        let sink = sink.clone();
        let steps = Rc::clone(&steps);
        move || {
            steps.borrow_mut().push(("drain", sink.0.borrow().len()));
        }
    };
    let mut restore_cooked = {
        let sink = sink.clone();
        let steps = Rc::clone(&steps);
        move || {
            steps.borrow_mut().push(("cooked", sink.0.borrow().len()));
            Ok(())
        }
    };
    let mut writer = sink.clone();
    restore_inline(&mut writer, &mut drain, &mut restore_cooked).expect("inline restore");
    let output = String::from_utf8(sink.0.borrow().clone()).expect("utf8");
    let mouse_off = output.find("\x1b[?1003l").expect("mouse off");
    assert!(
        !output.contains("\x1b[?1049l"),
        "行内恢复不得发送 LeaveAlternateScreen"
    );
    let steps = steps.borrow();
    let drain_at = steps.iter().find(|(s, _)| *s == "drain").expect("drain").1;
    let cooked_at = steps
        .iter()
        .find(|(s, _)| *s == "cooked")
        .expect("cooked")
        .1;
    assert!(mouse_off < drain_at && drain_at < cooked_at);

    // 2. 验证 ACTIVE_TUI 仅允许持有线程清空，后台线程无法误清主线程会话登记。
    let main_id = std::thread::current().id();
    let other_id = std::thread::spawn(|| std::thread::current().id())
        .join()
        .expect("other id");
    set_active_tui(Some(ActiveTuiSession {
        owner: main_id,
        mode: ActiveTuiMode::Inline,
    }));
    clear_active_tui_if_owner(other_id);
    assert_eq!(
        active_tui(),
        Some(ActiveTuiSession {
            owner: main_id,
            mode: ActiveTuiMode::Inline,
        }),
        "非持有线程不得清空活跃 TUI 登记"
    );
    clear_active_tui_if_owner(main_id);
    assert_eq!(active_tui(), None, "持有线程恢复后应清空登记");
}

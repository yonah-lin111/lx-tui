//! 单元测试；仅测试构建编译。
use super::*;

fn view(state: ProcessStateView) -> UserShellView {
    UserShellView {
        command: "pwd".into(),
        cwd: "/tmp".into(),
        shell: "/bin/zsh".into(),
        state,
        exit_code: None,
        duration_ms: None,
        output: String::new(),
        output_start: 0,
        output_end: 0,
        dropped_bytes: 0,
        truncated: false,
        runtime_epoch: None,
        process_id: None,
        revision: 0,
        backgrounded: false,
    }
}

#[test]
fn running_state_is_not_terminal() {
    assert!(view(ProcessStateView::Running).is_running());
    assert!(!view(ProcessStateView::Exited { code: Some(0) }).is_running());
}

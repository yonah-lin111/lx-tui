use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use russh::client::{AuthResult, Prompt};
use russh::{MethodKind, MethodSet};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::config::remote::ParsedRemoteAddr;
use crate::pty::PtyEvent;

use super::client::{
    AbortSignal, AbortableStream, HostKeyState, build_kbd_int_answers, should_fallback_to_kbd_int,
    wait_start_gate,
};
use super::{RemoteCommand, RemoteConnectError, RemoteConnectTarget, RemoteSshSession};

#[test]
fn connect_target_debug_redacts_password() {
    let target = RemoteConnectTarget {
        addr: ParsedRemoteAddr {
            ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
            port: 22,
        },
        username: "ubuntu".into(),
        password: "VerySecretPassword!".into(),
        expected_fingerprint: None,
        cols: 80,
        rows: 24,
    };
    let rendered = format!("{target:?}");
    assert!(!rendered.contains("VerySecretPassword!"));
    assert!(rendered.contains("[REDACTED]"));
}

#[test]
fn host_key_state_enforces_tofu_match_and_mismatch() {
    // 1. 首次连接学习指纹
    let mut first = HostKeyState::new(None);
    assert!(first.verify_observed("SHA256:aaa".into()));
    assert_eq!(first.learned_fingerprint().as_deref(), Some("SHA256:aaa"));
    assert!(first.take_mismatch().is_none());

    // 2. 已有指纹且一致：放行，不重复学习
    let mut matched = HostKeyState::new(Some("SHA256:aaa".into()));
    assert!(matched.verify_observed("SHA256:aaa".into()));
    assert!(matched.learned_fingerprint().is_none());
    assert!(matched.take_mismatch().is_none());

    // 3. 已有指纹但不一致：拒绝并记录偏差
    let mut changed = HostKeyState::new(Some("SHA256:aaa".into()));
    assert!(!changed.verify_observed("SHA256:bbb".into()));
    assert!(changed.learned_fingerprint().is_none());
    assert_eq!(
        changed.take_mismatch(),
        Some(("SHA256:aaa".into(), "SHA256:bbb".into()))
    );
}

#[test]
fn host_key_state_locks_tofu_key_against_rekey_mismatch() {
    let mut state = HostKeyState::new(None);
    assert!(state.verify_observed("SHA256:initial".into()));
    assert_eq!(
        state.learned_fingerprint().as_deref(),
        Some("SHA256:initial")
    );
    assert!(state.take_mismatch().is_none());

    // 同密钥 rekey 放行且保留已学习标记
    assert!(state.verify_observed("SHA256:initial".into()));
    assert_eq!(
        state.learned_fingerprint().as_deref(),
        Some("SHA256:initial")
    );
    assert!(state.take_mismatch().is_none());

    // 换密钥 rekey 必须拒绝并记录偏差
    assert!(!state.verify_observed("SHA256:rotated".into()));
    assert_eq!(
        state.take_mismatch(),
        Some(("SHA256:initial".into(), "SHA256:rotated".into()))
    );
}

#[test]
fn kbd_int_fallback_and_prompt_rules_are_strict() {
    let only_kbd = AuthResult::Failure {
        remaining_methods: MethodSet::from(&[MethodKind::KeyboardInteractive][..]),
        partial_success: false,
    };
    assert!(should_fallback_to_kbd_int(&only_kbd));

    let with_password = AuthResult::Failure {
        remaining_methods: MethodSet::from(
            &[MethodKind::Password, MethodKind::KeyboardInteractive][..],
        ),
        partial_success: false,
    };
    assert!(!should_fallback_to_kbd_int(&with_password));

    let partial = AuthResult::Failure {
        remaining_methods: MethodSet::from(&[MethodKind::KeyboardInteractive][..]),
        partial_success: true,
    };
    assert!(!should_fallback_to_kbd_int(&partial));
    assert!(!should_fallback_to_kbd_int(&AuthResult::Success));

    // 空提示列表返回空应答且不消耗一次性密码额度
    let mut sent = false;
    assert_eq!(
        build_kbd_int_answers(&[], "secret", &mut sent).expect("empty prompts"),
        Vec::<String>::new()
    );
    assert!(!sent);

    // 回显提示拒绝发送密码
    let echo_prompt = [Prompt {
        prompt: "OTP: ".into(),
        echo: true,
    }];
    assert_eq!(
        build_kbd_int_answers(&echo_prompt, "secret", &mut sent),
        Err(RemoteConnectError::AuthFailed)
    );
    assert!(!sent);

    // 多提示拒绝发送密码
    let multi_prompts = [
        Prompt {
            prompt: "Password: ".into(),
            echo: false,
        },
        Prompt {
            prompt: "Token: ".into(),
            echo: false,
        },
    ];
    assert_eq!(
        build_kbd_int_answers(&multi_prompts, "secret", &mut sent),
        Err(RemoteConnectError::AuthFailed)
    );
    assert!(!sent);

    // 单个非回显提示仅发送一次密码；后续再次出现非空提示必须拒绝
    let pw_prompt = [Prompt {
        prompt: "Password: ".into(),
        echo: false,
    }];
    assert_eq!(
        build_kbd_int_answers(&pw_prompt, "secret", &mut sent).expect("single password"),
        vec!["secret".to_string()]
    );
    assert!(sent);
    assert_eq!(
        build_kbd_int_answers(&pw_prompt, "secret", &mut sent),
        Err(RemoteConnectError::AuthFailed)
    );
    // 发送密码后的空提示轮次仍允许继续等待 Success
    assert_eq!(
        build_kbd_int_answers(&[], "secret", &mut sent).expect("trailing empty round"),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn session_write_resize_dedupe_and_shutdown_release_task() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let closed = Arc::new(AtomicBool::new(false));
    let task_closed = Arc::clone(&closed);
    let task = tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            if cmd == RemoteCommand::Disconnect {
                break;
            }
        }
        task_closed.store(true, Ordering::Release);
    });

    let mut session = RemoteSshSession::from_parts(tx, task, Arc::clone(&closed), (80, 24), 42);
    assert_eq!(session.token(), 42);
    session.write(b"ls\n").expect("write succeeds");
    // 同尺寸 resize 不发送命令，变化尺寸发送命令
    session.resize(80, 24).expect("same size no-op");
    session.resize(120, 40).expect("new size forwarded");

    session.shutdown().await;
    assert!(closed.load(Ordering::Acquire));
    assert!(session.is_task_finished());
    assert!(session.write(b"after").is_err());
}

#[tokio::test]
async fn session_drop_aborts_hung_task_and_sets_closed() {
    let (tx, mut rx) = mpsc::unbounded_channel::<RemoteCommand>();
    let closed = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_ref = Arc::clone(&cancelled);

    struct DropGuard(Arc<AtomicBool>);
    impl Drop for DropGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    let started = Arc::new(tokio::sync::Notify::new());
    let started_tx = Arc::clone(&started);
    let task = tokio::spawn(async move {
        let _guard = DropGuard(cancelled_ref);
        started_tx.notify_one();
        // 刻意忽略断开信号，模拟远端网络卡死
        while let Some(_cmd) = rx.recv().await {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });

    started.notified().await;
    let session = RemoteSshSession::from_parts(tx, task, Arc::clone(&closed), (80, 24), 7);
    drop(session);
    // 让 Tokio 调度器执行被 abort 任务的 Drop 清理
    for _ in 0..10 {
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(closed.load(Ordering::Acquire));
    assert!(cancelled.load(Ordering::Acquire));
}

#[tokio::test]
async fn start_gate_holds_output_and_exit_until_start_is_called() {
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<RemoteCommand>();
    let (start_tx, start_rx) = oneshot::channel();
    let closed = Arc::new(AtomicBool::new(false));
    let events: Arc<Mutex<Vec<PtyEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let pump_events = Arc::clone(&events);
    let pump_closed = Arc::clone(&closed);
    let done = Arc::new(tokio::sync::Notify::new());
    let done_tx = Arc::clone(&done);

    let task = tokio::spawn(async move {
        let emit = |event: PtyEvent| {
            pump_events.lock().expect("events lock").push(event);
        };
        let started = wait_start_gate(
            start_rx,
            vec![b"banner-1".to_vec(), b"banner-2".to_vec()],
            &pump_closed,
            emit,
        )
        .await;
        if started {
            if !pump_closed.load(Ordering::Acquire) {
                emit(PtyEvent::Output(b"live".to_vec()));
            }
            let _ = cmd_rx.try_recv();
            if !pump_closed.swap(true, Ordering::AcqRel) {
                emit(PtyEvent::Exited);
            }
        }
        done_tx.notify_one();
    });

    let session = RemoteSshSession::from_parts_with_start_gate(
        cmd_tx,
        start_tx,
        task,
        Arc::clone(&closed),
        (80, 24),
        99,
    );

    // 未调用 start() 前不得投递任何输出或退出事件
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(events.lock().expect("events lock").is_empty());

    // 幂等调用 start() 后按序投递早到输出、实时输出与单次退出事件
    session.start();
    session.start();
    tokio::time::timeout(Duration::from_secs(1), done.notified())
        .await
        .expect("pump finishes after start");

    let recorded = events.lock().expect("events lock");
    assert_eq!(recorded.len(), 4);
    assert!(matches!(&recorded[0], PtyEvent::Output(b) if b == b"banner-1"));
    assert!(matches!(&recorded[1], PtyEvent::Output(b) if b == b"banner-2"));
    assert!(matches!(&recorded[2], PtyEvent::Output(b) if b == b"live"));
    assert!(matches!(&recorded[3], PtyEvent::Exited));
}

#[tokio::test]
async fn drop_or_shutdown_before_start_emits_no_output_or_exit() {
    // 1. 直接丢弃 start_tx / shutdown 未启动的会话：泵干净退出，不发 Output/Exited
    let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel::<RemoteCommand>();
    let (start_tx, start_rx) = oneshot::channel();
    let closed = Arc::new(AtomicBool::new(false));
    let events: Arc<Mutex<Vec<PtyEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let pump_events = Arc::clone(&events);
    let pump_closed = Arc::clone(&closed);

    let task = tokio::spawn(async move {
        let emit = |event: PtyEvent| {
            pump_events.lock().expect("events lock").push(event);
        };
        let started = wait_start_gate(start_rx, vec![b"early".to_vec()], &pump_closed, emit).await;
        if started && !pump_closed.swap(true, Ordering::AcqRel) {
            emit(PtyEvent::Exited);
        }
    });

    let mut session = RemoteSshSession::from_parts_with_start_gate(
        cmd_tx,
        start_tx,
        task,
        Arc::clone(&closed),
        (80, 24),
        100,
    );
    session.shutdown().await;
    assert!(session.is_task_finished());
    assert!(events.lock().expect("events lock").is_empty());

    // 2. Drop 未启动的会话：同样不发任何事件
    let (cmd_tx2, _cmd_rx2) = mpsc::unbounded_channel::<RemoteCommand>();
    let (start_tx2, start_rx2) = oneshot::channel();
    let closed2 = Arc::new(AtomicBool::new(false));
    let events2: Arc<Mutex<Vec<PtyEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let pump_events2 = Arc::clone(&events2);
    let pump_closed2 = Arc::clone(&closed2);
    let task2 = tokio::spawn(async move {
        let emit = |event: PtyEvent| {
            pump_events2.lock().expect("events lock").push(event);
        };
        let started =
            wait_start_gate(start_rx2, vec![b"early-2".to_vec()], &pump_closed2, emit).await;
        if started && !pump_closed2.swap(true, Ordering::AcqRel) {
            emit(PtyEvent::Exited);
        }
    });
    let session2 = RemoteSshSession::from_parts_with_start_gate(
        cmd_tx2,
        start_tx2,
        task2,
        Arc::clone(&closed2),
        (80, 24),
        101,
    );
    drop(session2);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(events2.lock().expect("events lock").is_empty());
}

#[tokio::test]
async fn abortable_stream_wakes_pending_read_and_write() {
    // 1. 取消唤醒挂起的 read
    let (client, _server) = tokio::io::duplex(64);
    let read_signal = AbortSignal::new();
    let mut read_stream = AbortableStream::new(client, Arc::clone(&read_signal));
    let read_task = tokio::spawn(async move {
        let mut buf = [0u8; 16];
        read_stream.read(&mut buf).await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!read_task.is_finished());
    read_signal.abort();
    let read_res = tokio::time::timeout(Duration::from_secs(1), read_task)
        .await
        .expect("read task woke up")
        .expect("read join ok");
    let read_err = read_res.expect_err("read must fail after abort");
    assert_eq!(read_err.kind(), io::ErrorKind::BrokenPipe);

    // 2. 取消唤醒写满缓冲区后挂起的 write
    let (mut writer, _peer_not_reading) = tokio::io::duplex(8);
    writer
        .write_all(&[1u8; 8])
        .await
        .expect("fill duplex buffer");
    let write_signal = AbortSignal::new();
    let mut write_stream = AbortableStream::new(writer, Arc::clone(&write_signal));
    let write_task = tokio::spawn(async move { write_stream.write_all(&[2u8; 32]).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!write_task.is_finished());
    write_signal.abort();
    let write_res = tokio::time::timeout(Duration::from_secs(1), write_task)
        .await
        .expect("write task woke up")
        .expect("write join ok");
    let write_err = write_res.expect_err("write must fail after abort");
    assert_eq!(write_err.kind(), io::ErrorKind::BrokenPipe);
}

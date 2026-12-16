//! TUI 侧 SSE 后台订阅任务：45s 空闲看门狗、自动重连、10ms 增量折叠与无竞态水合。

use std::time::Duration;

use futures::StreamExt;
use tokio::sync::{mpsc, watch};

use super::bus::decode_sse_data;
use super::client::DaemonClient;
use super::discovery::base_url;
use super::protocol::{
    ActiveSessionsResponse, DaemonEvent, EventEnvelope, SSE_CLIENT_IDLE_TIMEOUT_SECS,
    SessionSnapshotResponse,
};

const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const BATCH_FLUSH_INTERVAL: Duration = Duration::from_millis(10);

/// 投递到 TUI 主事件循环的 Daemon 客户端事件。
#[derive(Debug, Clone)]
pub enum DaemonClientEvent {
    /// SSE 连接建立并完成活跃会话列表水合。
    Connected {
        version_drift: bool,
        active: ActiveSessionsResponse,
    },
    /// SSE 断开（客户端将在退避后自动重连）。
    Disconnected { reason: String },
    /// 经过 10ms 增量合并后的一批实时事件。
    Events(Vec<EventEnvelope>),
    /// 针对单个会话拉取完成的实时水合快照（含 `snapshot_seq` 去重重放）。
    SessionSnapshot {
        pane: Option<crate::tiling::PaneId>,
        snapshot: Box<SessionSnapshotResponse>,
    },
    /// 客户端向 Daemon 提交新轮次成功（用于在新建会话时立即绑定 `session_id` 并按正确顺序写入用户/助手消息）。
    TurnSubmitted {
        pane: crate::tiling::PaneId,
        local_generation: u64,
        session_id: String,
        daemon_generation: u64,
        user_message_id: String,
        user_text: String,
        user_attachments: Vec<crate::db::chat::MessageAttachmentMeta>,
        assistant_message_id: String,
        assistant_sequence: i64,
        title: String,
        record_history: bool,
        turn_context: Option<String>,
    },
    /// 客户端向 Daemon 提交新轮次失败（回退 `Committing` 保留草稿并弹窗格内错误提示）。
    TurnSubmitFailed {
        pane: crate::tiling::PaneId,
        local_generation: u64,
        error: String,
    },
    /// 客户端向 Daemon 转发流中 steer 失败（如轮次刚好结束导致 409）：若本地已回 Idle 则立即升格为下一轮。
    SteerSubmitFailed {
        pane: crate::tiling::PaneId,
        session_id: String,
    },
    /// 客户端向 Daemon 撤回 steer 返回 409（已被 `agent_loop` 消费送达）：弹 toast 并在未改动时自动清空回显文案。
    SteerCancelRejected {
        pane: crate::tiling::PaneId,
        session_id: String,
        recalled_text: String,
    },
    /// Daemon 返回某会话的后台进程快照与选中进程输出尾部。
    SessionProcessesLoaded {
        pane: crate::tiling::PaneId,
        session_id: String,
        response: crate::daemon::protocol::SessionProcessesResponse,
    },
}

/// 合并同一批次中相邻且属于同一 `(session_id, generation, assistant_message_id, position, kind)`
/// 的 `PartDelta` 帧，降低高频 token 推送对 TUI 主线程的重绘压力。
pub fn fold_event_batch(events: Vec<EventEnvelope>) -> Vec<EventEnvelope> {
    let mut out: Vec<EventEnvelope> = Vec::with_capacity(events.len());
    for env in events {
        let merged = match (out.last_mut(), &env.event) {
            (
                Some(EventEnvelope {
                    seq: prev_seq,
                    timestamp_ms: prev_ts,
                    event:
                        DaemonEvent::PartDelta {
                            session_id: s1,
                            generation: g1,
                            assistant_message_id: a1,
                            position: p1,
                            kind: k1,
                            delta: d1,
                            completed_at_ms: c1,
                        },
                }),
                DaemonEvent::PartDelta {
                    session_id: s2,
                    generation: g2,
                    assistant_message_id: a2,
                    position: p2,
                    kind: k2,
                    delta: d2,
                    completed_at_ms: c2,
                },
            ) if s1 == s2 && g1 == g2 && a1 == a2 && p1 == p2 && k1 == k2 && c1.is_none() => {
                d1.push_str(d2);
                *c1 = *c2;
                *prev_seq = env.seq;
                *prev_ts = env.timestamp_ms;
                true
            }
            _ => false,
        };
        if !merged {
            out.push(env);
        }
    }
    out
}

/// 按 `snapshot_seq` 过滤在途缓冲事件，只保留晚于快照的增量帧，消除 HTTP/SSE 水合竞态。
pub fn replay_after_snapshot(
    snapshot_seq: u64,
    buffered: Vec<EventEnvelope>,
) -> Vec<EventEnvelope> {
    fold_event_batch(
        buffered
            .into_iter()
            .filter(|env| env.seq > snapshot_seq)
            .collect(),
    )
}

/// 启动后台 SSE 订阅与自动重连循环，直到 `stop_rx` 置位或发送端关闭。
pub fn spawn_sse_subscriber(
    client: DaemonClient,
    tx: mpsc::UnboundedSender<DaemonClientEvent>,
    mut stop_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let idle_timeout = Duration::from_secs(SSE_CLIENT_IDLE_TIMEOUT_SECS);
        loop {
            if *stop_rx.borrow() || tx.is_closed() {
                break;
            }
            let (info, version_drift) = match client.current_service() {
                Some(existing) => {
                    let drift =
                        existing.binary_fingerprint != super::discovery::binary_fingerprint();
                    (existing, drift)
                }
                None => match client.ensure_connected().await {
                    Ok(outcome) => (outcome.info, outcome.version_drift),
                    Err(err) => {
                        let _ = tx.send(DaemonClientEvent::Disconnected { reason: err });
                        if sleep_or_stop(RECONNECT_DELAY, &mut stop_rx).await {
                            break;
                        }
                        continue;
                    }
                },
            };

            let url = format!("{}/api/events", base_url(&info));
            let resp = match client
                .http()
                .get(&url)
                .bearer_auth(&info.token)
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => r,
                Ok(r) => {
                    let reason = format!("SSE HTTP {}", r.status());
                    client.invalidate_service();
                    let _ = tx.send(DaemonClientEvent::Disconnected { reason });
                    if sleep_or_stop(RECONNECT_DELAY, &mut stop_rx).await {
                        break;
                    }
                    continue;
                }
                Err(err) => {
                    client.invalidate_service();
                    let _ = tx.send(DaemonClientEvent::Disconnected {
                        reason: err.to_string(),
                    });
                    if sleep_or_stop(RECONNECT_DELAY, &mut stop_rx).await {
                        break;
                    }
                    continue;
                }
            };

            let mut stream = resp.bytes_stream();
            // 按原始字节缓冲直到完整 `\n`，避免跨 TCP chunk 的多字节 UTF-8（中文/Emoji）被拆坏。
            let mut line_buf: Vec<u8> = Vec::new();
            let mut batch: Vec<EventEnvelope> = Vec::new();
            let mut hydrated = false;
            let mut hydrated_seq: u64 = 0;
            let mut pending_until_hydrated: Vec<EventEnvelope> = Vec::new();
            let mut flush_tick = tokio::time::interval(BATCH_FLUSH_INTERVAL);
            flush_tick.tick().await;

            loop {
                tokio::select! {
                    _ = stop_rx.changed() => {
                        if *stop_rx.borrow() {
                            return;
                        }
                    }
                    _ = flush_tick.tick() => {
                        if hydrated && !batch.is_empty() {
                            let folded = fold_event_batch(std::mem::take(&mut batch));
                            if tx.send(DaemonClientEvent::Events(folded)).is_err() {
                                return;
                            }
                        }
                    }
                    chunk = tokio::time::timeout(idle_timeout, stream.next()) => {
                        let bytes = match chunk {
                            Ok(Some(Ok(b))) => b,
                            Ok(Some(Err(err))) => {
                                client.invalidate_service();
                                let _ = tx.send(DaemonClientEvent::Disconnected { reason: err.to_string() });
                                break;
                            }
                            Ok(None) => {
                                client.invalidate_service();
                                let _ = tx.send(DaemonClientEvent::Disconnected { reason: "SSE stream closed".into() });
                                break;
                            }
                            Err(_) => {
                                client.invalidate_service();
                                let _ = tx.send(DaemonClientEvent::Disconnected { reason: "SSE idle watchdog timeout".into() });
                                break;
                            }
                        };
                        line_buf.extend_from_slice(&bytes);
                        while let Some(pos) = line_buf.iter().position(|&b| b == b'\n') {
                            let raw_line: Vec<u8> = line_buf.drain(..=pos).collect();
                            let trimmed = raw_line
                                .strip_suffix(b"\n")
                                .unwrap_or(&raw_line);
                            let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
                            let line = String::from_utf8_lossy(trimmed);
                            if line.is_empty() || line.starts_with(':') {
                                continue;
                            }
                            let Some(env) = decode_sse_data(&line) else {
                                continue;
                            };
                            if matches!(env.event, DaemonEvent::ServerConnected { .. }) && !hydrated {
                                // 首帧 ServerConnected：拉取权威活跃快照，再重放期间到达的增量。
                                match client.active_sessions().await {
                                    Ok(active) => {
                                        let snap_seq = active.seq;
                                        hydrated_seq = snap_seq;
                                        let _ = tx.send(DaemonClientEvent::Connected {
                                            version_drift,
                                            active,
                                        });
                                        let replay = replay_after_snapshot(
                                            snap_seq,
                                            std::mem::take(&mut pending_until_hydrated),
                                        );
                                        if !replay.is_empty() {
                                            let _ = tx.send(DaemonClientEvent::Events(replay));
                                        }
                                        hydrated = true;
                                    }
                                    Err(err) => {
                                        client.invalidate_service();
                                        let _ = tx.send(DaemonClientEvent::Disconnected { reason: err });
                                        break;
                                    }
                                }
                            } else if !hydrated {
                                pending_until_hydrated.push(env);
                            } else if env.seq > hydrated_seq {
                                batch.push(env);
                            }
                        }
                    }
                }
            }

            if sleep_or_stop(RECONNECT_DELAY, &mut stop_rx).await {
                break;
            }
        }
    })
}

async fn sleep_or_stop(delay: Duration, stop_rx: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(delay) => *stop_rx.borrow(),
        _ = stop_rx.changed() => *stop_rx.borrow(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::protocol::{ClientTurnEnv, SessionRunStatus};
    use crate::daemon::server::{DaemonServerConfig, start_server};

    #[test]
    fn fold_event_batch_merges_adjacent_part_deltas_and_replays_after_snapshot_seq() {
        let mk = |seq: u64, delta: &str, completed: Option<i64>| EventEnvelope {
            seq,
            timestamp_ms: 1000 + seq as i64,
            event: DaemonEvent::PartDelta {
                session_id: "s1".into(),
                generation: 1,
                assistant_message_id: "a1".into(),
                position: 0,
                kind: "text".into(),
                delta: delta.into(),
                completed_at_ms: completed,
            },
        };
        let replayed = replay_after_snapshot(
            2,
            vec![
                mk(1, "old", None),
                mk(2, "snap", None),
                mk(3, "hel", None),
                mk(4, "lo", Some(1004)),
                mk(5, " next", None),
            ],
        );
        // seq 1, 2 被丢弃；seq 3+4 合并为 "hello"；seq 4 已 completed 所以 seq 5 独立成帧。
        assert_eq!(replayed.len(), 2);
        match &replayed[0].event {
            DaemonEvent::PartDelta {
                delta,
                completed_at_ms,
                ..
            } => {
                assert_eq!(delta, "hello");
                assert_eq!(*completed_at_ms, Some(1004));
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(replayed[0].seq, 4);
        assert_eq!(replayed[1].seq, 5);
    }

    #[tokio::test]
    async fn sse_subscriber_hydrates_active_and_receives_live_deltas() {
        let root = std::env::temp_dir().join(format!("lx-daemon-sse-sub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("mkdir");
        let cfg = DaemonServerConfig {
            db_path: root.join("lx.db"),
            daemon_dir: root.join("daemon"),
            idle_timeout: Duration::from_secs(60),
            heartbeat_interval: Duration::from_secs(15),
            supervisor_tick: Duration::from_millis(50),
            attach_engine: false,
        };
        let running = start_server(cfg.clone())
            .await
            .expect("start")
            .expect("lock");
        let (_s, _c, _st) = running
            .coordinator
            .begin_run(
                "sess-live".into(),
                "/ws".into(),
                "Live".into(),
                "u1".into(),
                "go".into(),
                "a1".into(),
                1,
                None,
                1000,
                ClientTurnEnv::default(),
                false,
            )
            .expect("begin");

        let client =
            DaemonClient::with_service(cfg.db_path.clone(), running.info.clone()).expect("client");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (stop_tx, stop_rx) = watch::channel(false);
        let handle = spawn_sse_subscriber(client, tx, stop_rx);

        // 应先收到 Connected(active=[sess-live])。
        let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("connected")
            .expect("event");
        match first {
            DaemonClientEvent::Connected { active, .. } => {
                assert_eq!(active.sessions.len(), 1);
                assert_eq!(active.sessions[0].session_id, "sess-live");
                assert_eq!(active.sessions[0].status, SessionRunStatus::Running);
            }
            other => panic!("expected Connected, got {other:?}"),
        }

        // 服务端连续推 2 个 PartDelta：客户端 10ms 批次折叠并收到合并结果。
        running
            .coordinator
            .apply_part_delta("sess-live", 0, "text", "foo ".into(), None);
        running
            .coordinator
            .apply_part_delta("sess-live", 0, "text", "bar".into(), None);

        let batch_ev = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("delta")
            .expect("event");
        match batch_ev {
            DaemonClientEvent::Events(list) => {
                let text: String = list
                    .iter()
                    .filter_map(|e| match &e.event {
                        DaemonEvent::PartDelta { delta, .. } => Some(delta.as_str()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(text, "foo bar");
            }
            other => panic!("expected Events, got {other:?}"),
        }

        let _ = stop_tx.send(true);
        let _ = handle.await;
        let _ = running.shutdown_tx.send(true);
        let _ = running.task.await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn sse_subscriber_detects_version_drift_with_cached_service() {
        let root = std::env::temp_dir().join(format!("lx-daemon-sse-drift-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("mkdir");
        let cfg = DaemonServerConfig {
            db_path: root.join("lx.db"),
            daemon_dir: root.join("daemon"),
            idle_timeout: Duration::from_secs(60),
            heartbeat_interval: Duration::from_secs(15),
            supervisor_tick: Duration::from_millis(50),
            attach_engine: false,
        };
        let running = start_server(cfg.clone())
            .await
            .expect("start")
            .expect("lock");
        let mut stale_info = running.info.clone();
        stale_info.binary_fingerprint = "stale-different-fingerprint".into();

        let client = DaemonClient::with_service(cfg.db_path.clone(), stale_info).expect("client");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (stop_tx, stop_rx) = watch::channel(false);
        let handle = spawn_sse_subscriber(client, tx, stop_rx);

        let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("connected")
            .expect("event");
        match first {
            DaemonClientEvent::Connected { version_drift, .. } => {
                assert!(
                    version_drift,
                    "cached ServiceInfo with mismatched binary_fingerprint must report version_drift"
                );
            }
            other => panic!("expected Connected, got {other:?}"),
        }

        let _ = stop_tx.send(true);
        let _ = handle.await;
        let _ = running.shutdown_tx.send(true);
        let _ = running.task.await;
        let _ = std::fs::remove_dir_all(&root);
    }
}

//! Daemon SSE 事件广播总线（对齐 `opencode-v2/packages/server/src/event-feed.ts`）。
//!
//! 关键不变量：
//! - 每条发布事件分配严格单调递增的 `seq`；
//! - 一次发布只序列化一份 SSE 帧文本（`Arc<str>` 零拷贝扇出到所有客户端）；
//! - 单个慢客户端队列溢出 [`SSE_SUBSCRIBER_CAPACITY`] 时立即踢出并关闭通道，
//!   绝不拖慢或阻塞其他终端；被踢出的客户端自动重连并经 `snapshot_seq` 无损追平。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;

use super::protocol::{DaemonEvent, EventEnvelope, SSE_SUBSCRIBER_CAPACITY};

/// 单个 SSE 客户端订阅句柄；Drop 时自动从 `EventFeed` 注销。
pub struct EventSubscription {
    id: u64,
    feed: Arc<EventFeedInner>,
    receiver: mpsc::Receiver<Arc<str>>,
}

impl EventSubscription {
    /// 接收下一条已编码的 SSE 帧（`data: {...}\n\n`）；返回 `None` 表示总线关闭或队列溢出被踢出。
    pub async fn recv(&mut self) -> Option<Arc<str>> {
        self.receiver.recv().await
    }
}

impl Drop for EventSubscription {
    fn drop(&mut self) {
        if let Ok(mut subs) = self.feed.subscribers.lock() {
            subs.remove(&self.id);
        }
    }
}

struct EventFeedInner {
    seq: AtomicU64,
    next_sub_id: AtomicU64,
    subscribers: Mutex<HashMap<u64, mpsc::Sender<Arc<str>>>>,
    capacity: usize,
}

/// 线程安全的事件广播扇出器。
#[derive(Clone)]
pub struct EventFeed {
    inner: Arc<EventFeedInner>,
}

impl Default for EventFeed {
    fn default() -> Self {
        Self::with_capacity(SSE_SUBSCRIBER_CAPACITY)
    }
}

impl EventFeed {
    /// 按指定每客户端缓冲容量构造扇出器（生产默认 [`SSE_SUBSCRIBER_CAPACITY`]）。
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: Arc::new(EventFeedInner {
                seq: AtomicU64::new(0),
                next_sub_id: AtomicU64::new(1),
                subscribers: Mutex::new(HashMap::new()),
                capacity: capacity.max(1),
            }),
        }
    }

    /// 当前已发布的最大事件序号（无事件时为 0）。
    pub fn current_seq(&self) -> u64 {
        self.inner.seq.load(Ordering::SeqCst)
    }

    /// 当前活跃 SSE 订阅者数量（供空闲退出监管巡检）。
    pub fn subscriber_count(&self) -> usize {
        self.inner
            .subscribers
            .lock()
            .map(|subs| subs.len())
            .unwrap_or(0)
    }

    /// 注册一个新订阅者，并同步返回一个用于首帧的 `ServerConnected` 编码帧。
    pub fn subscribe(
        &self,
        daemon_pid: u32,
        binary_fingerprint: &str,
    ) -> (EventSubscription, Arc<str>) {
        let id = self.inner.next_sub_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(self.inner.capacity);
        let current_seq = {
            let mut subs = self
                .inner
                .subscribers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            subs.insert(id, tx);
            self.inner.seq.load(Ordering::SeqCst)
        };
        let connected = EventEnvelope {
            seq: current_seq,
            timestamp_ms: crate::db::now_ms(),
            event: DaemonEvent::ServerConnected {
                daemon_pid,
                binary_fingerprint: binary_fingerprint.to_string(),
                current_seq,
            },
        };
        let frame = encode_sse_frame(&connected);
        let sub = EventSubscription {
            id,
            feed: Arc::clone(&self.inner),
            receiver: rx,
        };
        (sub, frame)
    }

    /// 发布一条事件并返回分配到的单调序号 `seq`。
    pub fn publish(&self, event: DaemonEvent) -> u64 {
        let seq = self.inner.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let envelope = EventEnvelope {
            seq,
            timestamp_ms: crate::db::now_ms(),
            event,
        };
        let frame = encode_sse_frame(&envelope);
        let mut subs = self
            .inner
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut evicted = Vec::new();
        for (&id, tx) in subs.iter() {
            if tx.try_send(Arc::clone(&frame)).is_err() {
                evicted.push(id);
            }
        }
        for id in evicted {
            subs.remove(&id);
        }
        seq
    }
}

/// 将事件封包编码为标准 SSE `data:` 帧。
pub fn encode_sse_frame(envelope: &EventEnvelope) -> Arc<str> {
    let payload = serde_json::to_string(envelope).unwrap_or_else(|_| "{}".to_string());
    Arc::from(format!("data: {payload}\n\n"))
}

/// 解析单条 SSE `data:` 负载为 `EventEnvelope`。
pub fn decode_sse_data(line: &str) -> Option<EventEnvelope> {
    let json = line.strip_prefix("data:")?.trim();
    if json.is_empty() {
        return None;
    }
    serde_json::from_str(json).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fanout_delivers_in_order_and_evicts_slow_subscriber() {
        let feed = EventFeed::with_capacity(2);
        let (mut fast, connected_fast) = feed.subscribe(42, "v1");
        let (mut slow, _connected_slow) = feed.subscribe(42, "v1");
        assert_eq!(feed.subscriber_count(), 2);

        let parsed = decode_sse_data(connected_fast.trim()).expect("connected frame");
        assert!(matches!(
            parsed.event,
            DaemonEvent::ServerConnected {
                daemon_pid: 42,
                current_seq: 0,
                ..
            }
        ));

        // 连续发布 3 条：容量为 2 的 slow 不消费会被踢出，fast 及时消费全部收到。
        let s1 = feed.publish(DaemonEvent::SessionDeleted {
            session_id: "s1".into(),
            workspace: "/w".into(),
        });
        let f1 = fast.recv().await.expect("f1");
        assert_eq!(decode_sse_data(f1.trim()).expect("d1").seq, s1);

        let s2 = feed.publish(DaemonEvent::SessionDeleted {
            session_id: "s2".into(),
            workspace: "/w".into(),
        });
        let f2 = fast.recv().await.expect("f2");
        assert_eq!(decode_sse_data(f2.trim()).expect("d2").seq, s2);

        let s3 = feed.publish(DaemonEvent::SessionDeleted {
            session_id: "s3".into(),
            workspace: "/w".into(),
        });
        let f3 = fast.recv().await.expect("f3");
        assert_eq!(decode_sse_data(f3.trim()).expect("d3").seq, s3);

        // slow 在第 3 条满队时被移除，读完缓冲的 2 条后立即收到 EOF (None)。
        assert_eq!(feed.subscriber_count(), 1);
        assert!(slow.recv().await.is_some());
        assert!(slow.recv().await.is_some());
        assert!(slow.recv().await.is_none());

        drop(fast);
        assert_eq!(feed.subscriber_count(), 0);
    }

    #[test]
    fn sanitized_client_env_strips_terminal_private_vars() {
        let env = super::super::protocol::capture_sanitized_client_env();
        assert!(!env.contains_key("TMUX_PANE"));
        assert!(!env.contains_key("LX_TUI_PANE"));
    }
}

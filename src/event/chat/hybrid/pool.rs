//! Hybrid 外部 ACP 子进程共享池（按 `(provider, canonical_cwd)` 单飞复用）。
//!
//! 同一个 `(provider, cwd)` 的多个外部会话（包括跨父会话并发 `spawn` / `resume`）
//! 复用同一个 ACP 子进程与进程组：
//! - 通过 per-key 异步互斥锁实现单飞初始化，避免并发启动多个重复进程；
//! - 通过 `AcpClient` 的租约计数（`acquire_lease` / `release_lease`）与事件路由表保证
//!   多会话安全复用与零竞态退出回收；
//! - 当某个共享进程上的最后一个会话关闭（租约归零）时，自动从池中摘除、裁剪空槽并优雅关闭进程；
//! - 退出时置位 `closed`，确保在途 `spawn` 完成后立刻关闭而不泄漏孤儿进程。

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use tokio::sync::{Mutex as AsyncMutex, mpsc};

use crate::chat::hybrid::{AcpClient, AcpEvent};

type PoolKey = (String, PathBuf);
type PoolSlot = Arc<AsyncMutex<Option<Arc<AcpClient>>>>;

/// 共享 ACP 客户端进程池（线程安全、可低成本克隆传入后台 tokio 任务）。
#[derive(Clone, Default)]
pub(crate) struct AcpClientPool {
    slots: Arc<StdMutex<HashMap<PoolKey, PoolSlot>>>,
    closed: Arc<AtomicBool>,
}

impl std::fmt::Debug for AcpClientPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let slot_count = self.slots.lock().ok().map_or(0, |m| m.len());
        f.debug_struct("AcpClientPool")
            .field("slots", &slot_count)
            .field("closed", &self.closed.load(Ordering::Acquire))
            .finish()
    }
}

impl AcpClientPool {
    /// 获取或启动 `(provider, cwd)` 对应的共享 ACP 客户端，并持有 1 份租约。
    ///
    /// 返回 `(client, reused)`：`reused == true` 表示复用了已有存活进程。
    pub(crate) async fn acquire(
        &self,
        provider: &str,
        program: &OsStr,
        acp_args: &[&str],
        cwd: &Path,
    ) -> Result<(Arc<AcpClient>, bool), String> {
        if self.closed.load(Ordering::Acquire) {
            return Err("ACP client pool is shut down".to_string());
        }
        let key = pool_key(provider, cwd).await;
        let slot = self.get_or_create_slot(key);
        let mut guard = slot.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err("ACP client pool is shut down".to_string());
        }
        if let Some(existing) = guard.as_ref()
            && existing.is_alive()
        {
            existing.acquire_lease();
            return Ok((Arc::clone(existing), true));
        }

        // 池化客户端的事件均按 `session_id` 路由到各自会话通道；默认 fallback 通道丢弃接收端即可。
        let (sink_tx, _sink_rx) = mpsc::unbounded_channel::<AcpEvent>();
        let client = Arc::new(AcpClient::spawn(program, acp_args, cwd, sink_tx).await?);
        if self.closed.load(Ordering::Acquire) {
            drop(guard);
            client.shutdown(None).await;
            return Err("ACP client pool shut down during spawn".to_string());
        }
        client.mark_pooled();
        client.acquire_lease();
        *guard = Some(Arc::clone(&client));
        Ok((client, false))
    }

    /// 释放单个会话：先仅关闭该 ACP 会话，再在租约归零时摘除并关闭底层共享进程。
    pub(crate) async fn release_session(
        &self,
        provider: &str,
        cwd: &Path,
        client: Arc<AcpClient>,
        acp_session_id: Option<&str>,
    ) {
        if let Some(sid) = acp_session_id.filter(|s| !s.trim().is_empty()) {
            client.close_session_only(sid).await;
        }
        self.release_lease_and_maybe_shutdown(provider, cwd, client)
            .await;
    }

    /// 仅释放租约（用于 `session/new` 或 `session/load` 失败回退场景）；若无其他会话则关闭底层进程。
    pub(crate) async fn release_lease_and_maybe_shutdown(
        &self,
        provider: &str,
        cwd: &Path,
        client: Arc<AcpClient>,
    ) {
        // 非池化客户端（如降级直连或单测注入句柄）无需争抢同 key 池槽锁，租约归零即关闭。
        if !client.is_pooled() {
            let remaining = client.release_lease();
            if remaining == 0 && client.active_session_count() == 0 {
                client.shutdown(None).await;
            }
            return;
        }

        let key = pool_key(provider, cwd).await;
        let slot = self
            .slots
            .lock()
            .ok()
            .and_then(|map| map.get(&key).cloned());

        let should_shutdown = if let Some(slot) = slot {
            let mut guard = slot.lock().await;
            let remaining = client.release_lease();
            if remaining == 0 && client.active_session_count() == 0 {
                if guard
                    .as_ref()
                    .is_some_and(|existing| Arc::ptr_eq(existing, &client))
                {
                    *guard = None;
                    // 若仅剩 map 与当前局部变量持有该槽，立即裁剪空槽避免长期运行单调增长。
                    if let Ok(mut map) = self.slots.lock()
                        && map
                            .get(&key)
                            .is_some_and(|s| Arc::ptr_eq(s, &slot) && Arc::strong_count(s) == 2)
                    {
                        map.remove(&key);
                    }
                }
                true
            } else {
                false
            }
        } else {
            let remaining = client.release_lease();
            remaining == 0 && client.active_session_count() == 0
        };

        if should_shutdown {
            client.shutdown(None).await;
        }
    }

    /// 退出前标记关闭、清空进程池并返回所有尚未关闭的共享客户端。
    pub(crate) fn drain_all_clients(&self) -> Vec<Arc<AcpClient>> {
        self.closed.store(true, Ordering::Release);
        let drained: Vec<PoolSlot> = self
            .slots
            .lock()
            .ok()
            .map(|mut map| map.drain().map(|(_, slot)| slot).collect())
            .unwrap_or_default();
        let mut out = Vec::new();
        for slot in drained {
            if let Ok(mut guard) = slot.try_lock()
                && let Some(client) = guard.take()
            {
                out.push(client);
            }
        }
        out
    }

    fn get_or_create_slot(&self, key: PoolKey) -> PoolSlot {
        match self.slots.lock() {
            Ok(mut map) => Arc::clone(
                map.entry(key)
                    .or_insert_with(|| Arc::new(AsyncMutex::new(None))),
            ),
            Err(_) => Arc::new(AsyncMutex::new(None)),
        }
    }
}

async fn pool_key(provider: &str, cwd: &Path) -> PoolKey {
    let norm_cwd = tokio::fs::canonicalize(cwd)
        .await
        .unwrap_or_else(|_| cwd.to_path_buf());
    (provider.trim().to_ascii_lowercase(), norm_cwd)
}

//! `Lx` 的提问 FIFO 队列：挂起、取走、提升、按前缀摘除与整体清空。
//!
//! 这里只做纯队列迁移，不登记效应、不读 IO。

use super::super::Lx;
use super::{AskAsyncPushError, AskState};

impl Lx {
    /// 挂起一条提问：当前没有活动面板就直接展示，否则追加到 FIFO 队尾。
    pub fn push_ask(&mut self, ask: AskState) {
        if self.ask.is_some() {
            self.ask_queue.push_back(ask);
        } else {
            self.ask = Some(ask);
        }
    }

    /// 挂起一条异步提问：独立进入 `async_asks`，绝不覆盖当前同步/活动面板。
    ///
    /// 超过同窗格上限（含已展开异步题）返回 [`AskAsyncPushError::TooMany`]，不排队、不丢旧题；
    /// 已存在同 `call_id` 则幂等跳过。
    pub fn push_async_ask(&mut self, ask: AskState) -> Result<(), AskAsyncPushError> {
        if self
            .ask
            .as_ref()
            .is_some_and(|active| active.async_mode && active.call_id == ask.call_id)
            || self
                .async_asks
                .iter()
                .any(|item| item.call_id == ask.call_id)
        {
            return Ok(());
        }
        if self.async_ask_count() >= AskState::MAX_PENDING_ASYNC_ASKS {
            return Err(AskAsyncPushError::TooMany);
        }
        self.async_asks.push_back(ask);
        Ok(())
    }

    /// 弹出队首待答异步题（用于展开为活动面板）。
    pub fn pop_async_ask(&mut self) -> Option<AskState> {
        self.async_asks.pop_front()
    }

    /// 把展开中的异步题（或队首）提升为活动面板；返回是否有提升。
    ///
    /// 同步 `ask` 槽位忙碌时不抢占，返回 false。
    pub fn promote_next_async_ask(&mut self) -> bool {
        if self.ask.is_some() {
            return false;
        }
        self.ask = self.async_asks.pop_front();
        if self.ask.is_some() {
            let total = self.async_ask_count();
            if self.async_ask_cursor >= total {
                self.async_ask_cursor = 0;
            }
            true
        } else {
            self.async_ask_cursor = 0;
            false
        }
    }

    /// 收起当前展开的异步题：保留草稿与选择，放回队列队首；若同步队列有阻塞提问则立即提升。
    pub fn collapse_active_async_ask(&mut self) -> bool {
        if !self.ask.as_ref().is_some_and(|ask| ask.async_mode) {
            return false;
        }
        if let Some(ask) = self.ask.take() {
            self.async_asks.push_front(ask);
        }
        self.async_ask_cursor = 0;
        let _ = self.promote_next_ask();
        true
    }

    /// 轮转到下一条待答异步题：将当前展开异步题放回队尾，弹出队首；队列为空时无操作。
    pub fn rotate_next_async_ask(&mut self) -> bool {
        if !self.ask.as_ref().is_some_and(|ask| ask.async_mode) || self.async_asks.is_empty() {
            return false;
        }
        if let Some(current) = self.ask.take() {
            self.async_asks.push_back(current);
            self.ask = self.async_asks.pop_front();
            let total = self.async_ask_count().max(1);
            self.async_ask_cursor = (self.async_ask_cursor + 1) % total;
        }
        true
    }

    /// 轮转到上一条待答异步题：将当前展开异步题放回队首，弹出队尾；队列为空时无操作。
    pub fn rotate_prev_async_ask(&mut self) -> bool {
        if !self.ask.as_ref().is_some_and(|ask| ask.async_mode) || self.async_asks.is_empty() {
            return false;
        }
        if let Some(current) = self.ask.take() {
            self.async_asks.push_front(current);
            self.ask = self.async_asks.pop_back();
            let total = self.async_ask_count().max(1);
            self.async_ask_cursor = (self.async_ask_cursor + total - 1) % total;
        }
        true
    }

    /// 异步待答题总数（队列 + 当前展开中的异步题）。
    pub fn async_ask_count(&self) -> usize {
        self.async_asks.len() + usize::from(self.ask.as_ref().is_some_and(|ask| ask.async_mode))
    }

    /// 当前展开异步题的 1 基位置与总数 `(current, total)`。
    pub fn async_ask_position(&self) -> (usize, usize) {
        let total = self.async_ask_count();
        if total == 0 {
            return (0, 0);
        }
        let current = self.async_ask_cursor.min(total.saturating_sub(1)) + 1;
        (current, total)
    }

    /// 按 `call_id` 摘除一条异步题（队列或展开中的活动面板）；返回是否移除。
    pub fn remove_async_ask(&mut self, call_id: &str) -> bool {
        let mut removed_active = false;
        if self
            .ask
            .as_ref()
            .is_some_and(|ask| ask.async_mode && ask.call_id == call_id)
        {
            self.ask = None;
            removed_active = true;
            let _ = self.promote_next_ask();
        }
        let before = self.async_asks.len();
        self.async_asks.retain(|ask| ask.call_id != call_id);
        let changed = removed_active || self.async_asks.len() != before;
        let total = self.async_ask_count();
        if total == 0 || removed_active || self.async_ask_cursor >= total {
            self.async_ask_cursor = 0;
        }
        changed
    }

    /// 取走当前活动提问，并把队首的排队提问提升为活动面板。
    pub fn pop_active_ask(&mut self) -> Option<AskState> {
        let active = self.ask.take();
        if active.as_ref().is_some_and(|ask| ask.async_mode) {
            let total = self.async_ask_count();
            if total == 0 || self.async_ask_cursor >= total {
                self.async_ask_cursor = 0;
            }
        }
        if let Some(next) = self.ask_queue.pop_front() {
            self.ask = Some(next);
        }
        active
    }

    /// 活动槽为空时把队首提问提升为活动面板；返回是否发生提升。
    pub fn promote_next_ask(&mut self) -> bool {
        if self.ask.is_some() {
            return false;
        }
        self.ask = self.ask_queue.pop_front();
        self.ask.is_some()
    }

    /// 挂起提问总数（活动 + 排队）。
    pub fn ask_total_count(&self) -> usize {
        usize::from(self.ask.is_some()) + self.ask_queue.len()
    }

    /// 按 `call_id` 前缀摘除提问（外部实例中止时清理自己的挂起项），返回被移除项。
    ///
    /// 活动项被摘除时同样提升下一条排队提问，界面不会留下空槽。
    pub fn remove_asks_by_prefix(&mut self, call_id_prefix: &str) -> Vec<AskState> {
        let matches = |ask: &AskState| ask.call_id.starts_with(call_id_prefix);
        let mut removed = Vec::new();
        while self.ask.as_ref().is_some_and(matches) {
            match self.pop_active_ask() {
                Some(ask) => removed.push(ask),
                None => break,
            }
        }
        let mut kept = std::collections::VecDeque::with_capacity(self.ask_queue.len());
        while let Some(ask) = self.ask_queue.pop_front() {
            if matches(&ask) {
                removed.push(ask);
            } else {
                kept.push_back(ask);
            }
        }
        self.ask_queue = kept;
        removed
    }

    /// 将异步提问插回队首（投递失败恢复场景，避免静默丢题；已存在同 `call_id` 则跳过）。
    pub fn push_async_ask_front(&mut self, ask: AskState) {
        if self
            .ask
            .as_ref()
            .is_some_and(|active| active.async_mode && active.call_id == ask.call_id)
            || self
                .async_asks
                .iter()
                .any(|item| item.call_id == ask.call_id)
        {
            return;
        }
        self.async_asks.push_front(ask);
        if self.ask.as_ref().is_some_and(|active| active.async_mode) {
            let total = self.async_ask_count();
            self.async_ask_cursor = (self.async_ask_cursor + 1).min(total.saturating_sub(1));
        }
    }

    /// 仅清空同步提问（轮次结算 / 断线复位）：保留未答异步题与当前展开中的异步面板。
    pub fn clear_sync_asks(&mut self) {
        if self.ask.as_ref().is_some_and(|ask| !ask.async_mode) {
            self.ask = None;
        }
        self.ask_queue.clear();
    }

    /// 取出全部异步提问（展开中的异步面板 + 待答队列），按展示顺序去重返回；保留同步提问并优先提升阻塞提问。
    pub fn take_async_asks(&mut self) -> Vec<AskState> {
        let mut removed = Vec::new();
        if self.ask.as_ref().is_some_and(|ask| ask.async_mode)
            && let Some(ask) = self.ask.take()
        {
            removed.push(ask);
            let _ = self.promote_next_ask();
        }
        for ask in self.async_asks.drain(..) {
            if !removed
                .iter()
                .any(|existing: &AskState| existing.call_id == ask.call_id)
            {
                removed.push(ask);
            }
        }
        self.async_ask_cursor = 0;
        removed
    }

    /// 仅清空异步提问（展开中的异步面板 + 待答队列），返回被清空的 `call_id` 列表；保留同步提问。
    pub fn clear_async_asks(&mut self) -> Vec<String> {
        self.take_async_asks()
            .into_iter()
            .map(|ask| ask.call_id)
            .collect()
    }

    /// 清空活动提问与全部排队提问（会话切换 / 新建 / 切入口）。
    pub fn clear_all_asks(&mut self) {
        self.ask = None;
        self.ask_queue.clear();
        self.async_asks.clear();
        self.async_ask_cursor = 0;
        self.compact_pending_cleared_asks.clear();
        self.compact_cleared_asks_by_checkpoint.clear();
    }
}

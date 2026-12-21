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
    /// 超过同窗格上限返回 [`AskAsyncPushError::TooMany`]，不排队、不丢旧题。
    pub fn push_async_ask(&mut self, ask: AskState) -> Result<(), AskAsyncPushError> {
        if self.async_asks.len() >= AskState::MAX_PENDING_ASYNC_ASKS {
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
        self.ask.is_some()
    }

    /// 收起当前展开的异步题：保留草稿与选择，放回队列队首；返回是否收起。
    pub fn collapse_active_async_ask(&mut self) -> bool {
        if !self.ask.as_ref().is_some_and(|ask| ask.async_mode) {
            return false;
        }
        if let Some(ask) = self.ask.take() {
            self.async_asks.push_front(ask);
        }
        true
    }

    /// 异步待答题总数（队列 + 当前展开中的异步题）。
    pub fn async_ask_count(&self) -> usize {
        self.async_asks.len() + usize::from(self.ask.as_ref().is_some_and(|ask| ask.async_mode))
    }

    /// 按 `call_id` 摘除一条异步题（队列或展开中的活动面板）；返回是否移除。
    pub fn remove_async_ask(&mut self, call_id: &str) -> bool {
        let mut removed = false;
        if self
            .ask
            .as_ref()
            .is_some_and(|ask| ask.async_mode && ask.call_id == call_id)
        {
            self.ask = None;
            removed = true;
        }
        let before = self.async_asks.len();
        self.async_asks.retain(|ask| ask.call_id != call_id);
        removed || self.async_asks.len() != before
    }

    /// 取走当前活动提问，并把队首的排队提问提升为活动面板。
    pub fn pop_active_ask(&mut self) -> Option<AskState> {
        let active = self.ask.take();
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

    /// 清空活动提问与全部排队提问（会话切换 / 新建 / 切入口）。
    pub fn clear_all_asks(&mut self) {
        self.ask = None;
        self.ask_queue.clear();
        self.async_asks.clear();
    }
}

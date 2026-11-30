//! 每窗格 `/usage` 系统事件卡状态：按消息 ID 挂接的用量快照视图。
//!
//! 用量卡片是旁路视图数据：不进入模型上下文、不占时间线 sequence；
//! 随会话加载/rewind 重建，渲染层只读本状态。

use std::collections::HashMap;

use crate::db::chat::{MessageUsageCard, SessionUsageSnapshot};

/// 一条已生成的 `/usage` 卡片展示视图。
#[derive(Debug, Clone, PartialEq)]
pub struct MessageUsageCardView {
    pub id: String,
    pub message_id: String,
    pub snapshot: SessionUsageSnapshot,
    pub end_turn: i64,
    pub end_sequence: i64,
    pub created_at_ms: i64,
}

impl MessageUsageCardView {
    /// 由持久化记录构造。
    pub fn from_record(record: &MessageUsageCard) -> Self {
        Self {
            id: record.id.clone(),
            message_id: record.message_id.clone(),
            snapshot: record.snapshot.clone(),
            end_turn: record.end_turn,
            end_sequence: record.end_sequence,
            created_at_ms: record.created_at_ms,
        }
    }
}

/// 单个窗格持有的 `/usage` 卡片集合（随会话重置）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LxUsageCards {
    /// `message_id` → 已生成的 `/usage` 快照卡片。
    pub entries: HashMap<String, MessageUsageCardView>,
}

impl LxUsageCards {
    /// 是否没有任何 `/usage` 卡片。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 会话切换或新建时清空。
    pub fn reset(&mut self) {
        self.entries.clear();
    }
}

//! 模型切换、权限切换与工作目录切换时间线卡片的快照构造（从 `snapshot.rs` 拆分）。

use std::sync::Arc;

use super::super::cache::{
    BlockKey, CWD_SWITCH_SLOT_BLOCK, HOOK_EVENT_SLOT_BLOCK, LIVE_HOOKS_SLOT_BLOCK,
    LIVE_HOOKS_SLOT_MESSAGE, MODEL_SWITCH_SLOT_BLOCK, PERMISSION_SWITCH_SLOT_BLOCK,
    cwd_switch_block_signature, live_hooks_block_signature, model_switch_block_signature,
    permission_switch_block_signature,
};
use super::super::paint::{BlockPaint, BlockSource};
use super::super::source::HistorySource;
use super::super::{CardCols, CardKind, cwd_switch, hook_event, model_switch, permission_switch};
use super::{Builder, CardRegion, SnapEntry, SnapEntryKind};

impl Builder<'_> {
    /// 模型切换提示条目（连续多条合并为一条 `xN`）。
    pub(super) fn model_switch(
        &mut self,
        source: HistorySource<'_>,
        first: usize,
        last: usize,
        count: usize,
    ) {
        let start = self.rows;
        let slice = &source.switches[first..=last];
        let expanded = source.model_switch.is_range_expanded(slice);
        let key = BlockKey {
            message_index: last,
            step_index: MODEL_SWITCH_SLOT_BLOCK,
            width: self.width,
            sig: model_switch_block_signature(slice, expanded),
        };
        let card = model_switch::build(slice, self.width, expanded);
        let click = card.click_span();
        let block = self.block(
            key,
            BlockSource::ModelSwitch {
                first,
                last,
                expanded,
            },
            start,
            || BlockPaint::SystemEvent {
                card: Arc::new(card),
            },
        );
        self.rows += block.rows;
        // 点击面只覆盖注入提示词（标题、模型与跃迁链不响应）。
        if let Some(span) = click {
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::ModelSwitch {
                    // 锚定区间首条：追加切换时 `first` 不变，展开态天然保持。
                    switch_id: source.switches[first].id.clone(),
                    expanded,
                },
                card_start: start + span.offset,
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
        self.snapshot.entries.push(SnapEntry {
            start,
            end: self.rows,
            kind: SnapEntryKind::ModelSwitch { first, last, count },
            id: source.switches.get(last).map(|item| item.id.clone()),
            blocks: vec![block],
        });
    }

    /// 权限切换提示条目（连续多条合并为一条 `xN`）。
    pub(super) fn permission_switch(
        &mut self,
        source: HistorySource<'_>,
        first: usize,
        last: usize,
        count: usize,
    ) {
        let start = self.rows;
        let slice = &source.perm_switches[first..=last];
        let expanded = source.permission_switch.is_range_expanded(slice);
        let key = BlockKey {
            message_index: last,
            step_index: PERMISSION_SWITCH_SLOT_BLOCK,
            width: self.width,
            sig: permission_switch_block_signature(slice, expanded),
        };
        let card = permission_switch::build(slice, self.width, expanded);
        let click = card.click_span();
        let block = self.block(
            key,
            BlockSource::PermissionSwitch {
                first,
                last,
                expanded,
            },
            start,
            || BlockPaint::SystemEvent {
                card: Arc::new(card),
            },
        );
        self.rows += block.rows;
        if let Some(span) = click {
            let switch_id = if expanded {
                slice
                    .iter()
                    .find(|item| source.permission_switch.is_expanded(&item.id))
                    .map(|item| item.id.clone())
                    .unwrap_or_else(|| source.perm_switches[first].id.clone())
            } else {
                source.perm_switches[first].id.clone()
            };
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::PermissionSwitch {
                    switch_id,
                    expanded,
                },
                card_start: start + span.offset,
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
        self.snapshot.entries.push(SnapEntry {
            start,
            end: self.rows,
            kind: SnapEntryKind::PermissionSwitch { first, last, count },
            id: source.perm_switches.get(last).map(|item| item.id.clone()),
            blocks: vec![block],
        });
    }

    /// 工作目录切换提示条目（连续多条 `/cd` 合并为一条 `xN`）。
    pub(super) fn cwd_switch(
        &mut self,
        source: HistorySource<'_>,
        first: usize,
        last: usize,
        count: usize,
    ) {
        let start = self.rows;
        let slice = &source.cwd_switches[first..=last];
        let expanded = source.cwd_switch.is_range_expanded(slice);
        let key = BlockKey {
            message_index: last,
            step_index: CWD_SWITCH_SLOT_BLOCK,
            width: self.width,
            sig: cwd_switch_block_signature(slice, expanded),
        };
        let card = cwd_switch::build(slice, self.width, expanded);
        let click = card.click_span();
        let block = self.block(
            key,
            BlockSource::CwdSwitch {
                first,
                last,
                expanded,
            },
            start,
            || BlockPaint::SystemEvent {
                card: Arc::new(card),
            },
        );
        self.rows += block.rows;
        if let Some(span) = click {
            let switch_id = if expanded {
                slice
                    .iter()
                    .find(|item| source.cwd_switch.is_expanded(&item.id))
                    .map(|item| item.id.clone())
                    .unwrap_or_else(|| source.cwd_switches[first].id.clone())
            } else {
                source.cwd_switches[first].id.clone()
            };
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::CwdSwitch {
                    switch_id,
                    expanded,
                },
                card_start: start + span.offset,
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
        self.snapshot.entries.push(SnapEntry {
            start,
            end: self.rows,
            kind: SnapEntryKind::CwdSwitch { first, last, count },
            id: source.cwd_switches.get(last).map(|item| item.id.clone()),
            blocks: vec![block],
        });
    }

    /// 已持久化的可见 Hook 事件卡片或连续合并组。
    pub(super) fn hook_group(&mut self, source: HistorySource<'_>, first: usize, last: usize) {
        let Some(hooks) = source.hooks else {
            return;
        };
        let mut group_events = Vec::new();
        for event in hooks.events.get(first..=last).unwrap_or(&[]) {
            if event.visible {
                group_events.push(event);
            }
        }
        if group_events.is_empty() {
            return;
        }
        let start = self.rows;
        let last_event = group_events[group_events.len() - 1];
        let key = BlockKey {
            message_index: last,
            step_index: HOOK_EVENT_SLOT_BLOCK,
            width: self.width,
            sig: super::super::cache::hook_group_block_signature(&group_events, &hooks.expanded),
        };
        let card = hook_event::build_group(&group_events, self.width, &hooks.expanded);
        let single_click = card.click_span();
        let extra_clicks = card.extra_click_spans().to_vec();
        let block = self.block(key, BlockSource::HookGroup { first, last }, start, || {
            BlockPaint::SystemEvent {
                card: Arc::new(card),
            }
        });
        self.rows += block.rows;
        if let Some(span) = single_click {
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::HookEvent {
                    event_id: last_event.id.clone(),
                    expanded: hooks.expanded.contains(&last_event.id),
                },
                card_start: start + span.offset,
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
        for (event_id, expanded, span) in extra_clicks {
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::HookEvent { event_id, expanded },
                card_start: start + span.offset,
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
        self.snapshot.entries.push(SnapEntry {
            start,
            end: self.rows,
            kind: SnapEntryKind::HookGroup { first, last },
            id: Some(last_event.id.clone()),
            blocks: vec![block],
        });
    }

    pub(super) fn live_hooks(&mut self, source: HistorySource<'_>) {
        let Some(hooks) = source.hooks else {
            return;
        };
        let start = self.rows;
        let key = BlockKey {
            message_index: LIVE_HOOKS_SLOT_MESSAGE,
            step_index: LIVE_HOOKS_SLOT_BLOCK,
            width: self.width,
            sig: live_hooks_block_signature(hooks),
        };
        let rows = hook_event::live_runs_rows(hooks, self.width);
        let block = self.block(key, BlockSource::LiveHooks, start, || BlockPaint::Legacy {
            rows,
            spans: Vec::new(),
        });
        self.rows += block.rows;
        self.snapshot.entries.push(SnapEntry {
            start,
            end: self.rows,
            kind: SnapEntryKind::LiveHooks,
            id: None,
            blocks: vec![block],
        });
    }
}

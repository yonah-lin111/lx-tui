//! 消息尾部块快照构建：附件引用树、错误通知、统计行、Recap 卡与 `/usage` 卡片（从 `snapshot.rs` 拆分）。

use std::sync::Arc;

use super::super::cache::{
    ATTACHMENTS_SLOT_BLOCK, BlockKey, NOTICE_SLOT_BLOCK, RECAP_RUNNING_SLOT_BLOCK,
    RECAP_SLOT_BLOCK, STATS_SLOT_BLOCK, USAGE_SLOT_BLOCK, attachments_block_signature,
    notice_block_signature, recap_block_signature, stats_block_signature, usage_block_signature,
};
use super::super::paint::{AssistantRefLine, BlockPaint, BlockSource};
use super::super::source::{HistorySource, is_legacy_report_row};
use super::super::{CardCols, CardKind, notice, recap, stats_line, usage};
use super::{Builder, CardRegion, SnapBlock};

impl Builder<'_> {
    /// 消息底部通知与统计行（含 recap 与 `/usage` 尾卡）。
    pub(super) fn tail(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let mut has_previous = !blocks.is_empty();
        // 助手消息末尾的附件引用树（如 AI Web 生成图片）：紧贴在正文步骤下方，不隔空行。
        if message.role != "user" && !message.attachments.is_empty() {
            let start = self.rows;
            let key = BlockKey {
                message_index,
                step_index: ATTACHMENTS_SLOT_BLOCK,
                width: self.width,
                sig: attachments_block_signature(source, message),
            };
            let block = self.block(
                key,
                BlockSource::Attachments { message_index },
                start,
                || BlockPaint::RefLines {
                    ref_lines: AssistantRefLine::from_message(message, source.chat),
                },
            );
            self.rows += block.rows;
            if let BlockPaint::RefLines { ref_lines } = &*block.paint {
                for (idx, ref_line) in ref_lines.iter().enumerate() {
                    ref_line.push_card_regions(start.saturating_add(idx), &mut self.snapshot.cards);
                }
            }
            blocks.push(block);
            has_previous = true;
        }
        if let Some(notice) = notice(message) {
            if has_previous {
                self.spacer();
            }
            has_previous = true;
            let start = self.rows;
            let key = BlockKey {
                message_index,
                step_index: NOTICE_SLOT_BLOCK,
                width: self.width,
                sig: notice_block_signature(&notice),
            };
            let rows = notice::rows(&notice, self.width);
            let block = self.block(key, BlockSource::Notice { message_index }, start, || {
                BlockPaint::Legacy {
                    rows,
                    spans: Vec::new(),
                }
            });
            self.rows += block.rows;
            blocks.push(block);
        }
        // 统计行是任务收尾信息，不是每条中间 assistant 的用量条：
        // - 子 agent 仍在跑时，任何中间 assistant（主轮或报告自动轮）都不能先收尾；
        // - 下一条是**可见**报告时，这轮只是报告链路中间态，统计留给报告回答；
        // - 旧 wait 残留报告（同轮无 assistant）已隐藏，不能再挡住宿主统计。
        let followed_by_report = source
            .messages
            .get(message_index.saturating_add(1))
            .is_some_and(|next| {
                !next.reports.is_empty()
                    && !is_legacy_report_row(source.messages, message_index.saturating_add(1))
            });
        // 下一条聊天消息（跳过流中并行插入的本地 shell 命令）是流中 steer 插入的用户消息时，
        // 当前 assistant 只是被截断的前半段，不显示底部统计。
        let followed_by_steer = source
            .messages
            .get(message_index.saturating_add(1)..)
            .and_then(|rest| {
                rest.iter()
                    .find(|next| next.kind == "chat" && next.shell.is_none())
            })
            .is_some_and(|next| source.chat.is_steered_user_message(&next.id));
        let stats_ready = !source.subagents_running && !followed_by_report && !followed_by_steer;
        if stats_ready && let Some(line) = stats_line(message, self.width) {
            if has_previous {
                self.spacer();
            }
            let start = self.rows;
            let key = BlockKey {
                message_index,
                step_index: STATS_SLOT_BLOCK,
                width: self.width,
                sig: stats_block_signature(&line),
            };
            let lines = vec![line];
            let block = self.block(key, BlockSource::Stats { message_index }, start, || {
                BlockPaint::Static {
                    lines,
                    style: crate::ui::style::muted(),
                }
            });
            self.rows += block.rows;
            blocks.push(block);
            has_previous = true;
        }
        // 已完成 recap 卡。
        if let Some(recap_view) = source
            .recap
            .and_then(|recap| recap.entries.get(&message.id))
        {
            if has_previous {
                self.spacer();
            }
            let expanded = source.chat.detail_is_expanded(&message.id, "recap");
            let start = self.rows;
            let width = self.width;
            let key = BlockKey {
                message_index,
                step_index: RECAP_SLOT_BLOCK,
                width: self.width,
                sig: recap_block_signature(recap_view, expanded),
            };
            let block = self.block(key, BlockSource::Recap { message_index }, start, || {
                BlockPaint::SystemEvent {
                    card: Arc::new(recap::build(recap_view, width, expanded)),
                }
            });
            self.rows += block.rows;
            if let BlockPaint::SystemEvent { card } = &*block.paint
                && let Some(span) = card.click_span()
            {
                self.snapshot.cards.push(CardRegion {
                    kind: CardKind::Recap {
                        message_id: message.id.clone(),
                    },
                    card_start: start.saturating_add(span.offset),
                    card_rows: span.rows,
                    card_cols: CardCols::Text(span.cols),
                    clickable: true,
                });
            }
            blocks.push(block);
            has_previous = true;
        }
        // 生成中占位：只挂在 pending 指定的 assistant 消息下。
        if let Some(pending) = source
            .recap
            .and_then(|recap| recap.pending.as_ref())
            .filter(|pending| pending.message_id == message.id)
        {
            if has_previous {
                self.spacer();
            }
            let start = self.rows;
            let key = BlockKey {
                message_index,
                step_index: RECAP_RUNNING_SLOT_BLOCK,
                width: self.width,
                sig: u64::try_from(crate::ui::text::elapsed_seconds(
                    i64::try_from(pending.elapsed_ms).unwrap_or(i64::MAX),
                ))
                .unwrap_or(0),
            };
            let line = recap::running_line(pending);
            let block = self.block(
                key,
                BlockSource::RecapRunning { message_index },
                start,
                || BlockPaint::Static {
                    lines: vec![line],
                    style: crate::ui::style::accent(),
                },
            );
            self.rows += block.rows;
            blocks.push(block);
        }
        self.usage_card_tail(source, message_index, message, blocks);
    }

    /// 挂接在消息尾部的 `/usage` 系统事件卡（普通消息、汇报行与本地命令分支共用）。
    pub(super) fn usage_card_tail(
        &mut self,
        source: HistorySource<'_>,
        message_index: usize,
        message: &crate::app::state::ChatMessageView,
        blocks: &mut Vec<SnapBlock>,
    ) {
        let Some(usage_card) = source
            .usage_cards
            .and_then(|cards| cards.entries.get(&message.id))
        else {
            return;
        };
        if !blocks.is_empty() {
            self.spacer();
        }
        let expanded = source.chat.detail_is_expanded(&message.id, "usage");
        let start = self.rows;
        let width = self.width;
        let key = BlockKey {
            message_index,
            step_index: USAGE_SLOT_BLOCK,
            width: self.width,
            sig: usage_block_signature(usage_card, expanded),
        };
        let block = self.block(key, BlockSource::Usage { message_index }, start, || {
            BlockPaint::SystemEvent {
                card: Arc::new(usage::build(usage_card, width, expanded)),
            }
        });
        self.rows += block.rows;
        if let BlockPaint::SystemEvent { card } = &*block.paint
            && let Some(mut span) = card.click_span()
        {
            usage::fill_border_click_cols(usage_card, width, expanded, &mut span.cols);
            self.snapshot.cards.push(CardRegion {
                kind: CardKind::Usage {
                    message_id: message.id.clone(),
                },
                card_start: start.saturating_add(span.offset),
                card_rows: span.rows,
                card_cols: CardCols::Text(span.cols),
                clickable: true,
            });
        }
        blocks.push(block);
    }
}

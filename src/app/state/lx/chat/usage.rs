//! 上下文占用：单步 usage 合并、重置与 `/compact` 边界重算。
//!
//! 上下文占用只认**最后一次模型响应**的 `input + output`；多步工具循环不累加。
//! 所有方法都是纯状态计算，IO 与事件分发留在 update 层。

use super::{ChatStatus, LxChat, ModelsSnapshot};
use crate::app::state::LxCompact;
use crate::db::chat::Usage;

/// USD 转为 micro-USD（保留 `ChatStatus` 的 `Eq`；极小正数夹到至少 `1` 避免误隐藏 `<$0.01`）。
pub fn usd_to_micro_usd(usd: f64) -> u64 {
    if !usd.is_finite() || usd <= 0.0 {
        return 0;
    }
    ((usd * 1_000_000.0).round() as u64).max(1)
}

/// 将单个来源桶转为 micro-USD 状态投影。
pub fn coverage_to_bucket_status(
    cov: crate::db::chat::SessionFamilyCostCoverage,
) -> super::CostBucketStatus {
    let total = cov.total_requests;
    let priced = cov.priced_requests.min(total);
    super::CostBucketStatus {
        cost_micro_usd: usd_to_micro_usd(cov.total_cost_usd),
        total_requests: total,
        priced_requests: priced,
    }
}

/// 将会话族来源拆分转为状态投影。
pub fn breakdown_to_status(
    breakdown: crate::db::chat::SessionCostBreakdown,
) -> super::SessionCostBreakdownStatus {
    super::SessionCostBreakdownStatus {
        main: coverage_to_bucket_status(breakdown.main),
        subagents: coverage_to_bucket_status(breakdown.subagents),
        btw: coverage_to_bucket_status(breakdown.btw),
    }
}

impl LxChat {
    /// 设置当前会话族按来源拆分的费用与覆盖率快照，并立即投影到状态行（含总额与三组构成）。
    pub fn set_session_cost_breakdown(
        &mut self,
        breakdown: crate::db::chat::SessionCostBreakdown,
    ) -> bool {
        let total_cov = breakdown.total();
        let clamped = if total_cov.total_cost_usd.is_finite() && total_cov.total_cost_usd > 0.0 {
            total_cov.total_cost_usd
        } else {
            0.0
        };
        let micro = usd_to_micro_usd(clamped);
        let total = total_cov.total_requests;
        let priced = total_cov.priced_requests.min(total);
        let status_breakdown = breakdown_to_status(breakdown);
        self.session_cost_breakdown = breakdown;
        self.session_cost_usd = clamped;
        self.session_cost_total_requests = total;
        self.session_cost_priced_requests = priced;
        if self.status.session_cost_micro_usd == micro
            && self.status.session_cost_total_requests == total
            && self.status.session_cost_priced_requests == priced
            && self.status.session_cost_breakdown == status_breakdown
        {
            return false;
        }
        self.status.session_cost_micro_usd = micro;
        self.status.session_cost_total_requests = total;
        self.status.session_cost_priced_requests = priced;
        self.status.session_cost_breakdown = status_breakdown;
        true
    }

    /// 设置当前会话族累计费用与定价覆盖率，并立即投影到状态行。
    pub fn set_session_cost_coverage(
        &mut self,
        coverage: crate::db::chat::SessionFamilyCostCoverage,
    ) -> bool {
        self.set_session_cost_breakdown(crate::db::chat::SessionCostBreakdown {
            main: coverage,
            subagents: crate::db::chat::SessionFamilyCostCoverage::default(),
            btw: crate::db::chat::SessionFamilyCostCoverage::default(),
        })
    }

    /// 设置当前会话族累计费用（USD）并立即投影到状态行。
    pub fn set_session_cost_usd(&mut self, usd: f64) -> bool {
        let clamped = if usd.is_finite() && usd > 0.0 {
            usd
        } else {
            0.0
        };
        self.session_cost_usd = clamped;
        let micro = usd_to_micro_usd(clamped);
        if self.status.session_cost_micro_usd == micro {
            return false;
        }
        self.status.session_cost_micro_usd = micro;
        true
    }

    /// 累加单步模型请求费用（USD）并立即投影到状态行。
    pub fn add_session_cost_usd(&mut self, delta: f64) -> bool {
        if !delta.is_finite() || delta <= 0.0 {
            return false;
        }
        if self.session_cost_total_requests > 0 {
            self.session_cost_total_requests = self.session_cost_total_requests.saturating_add(1);
            self.session_cost_priced_requests = self.session_cost_priced_requests.saturating_add(1);
            self.status.session_cost_total_requests = self.session_cost_total_requests;
            self.status.session_cost_priced_requests = self.session_cost_priced_requests;
        }
        self.set_session_cost_usd(self.session_cost_usd + delta)
    }

    /// 清空上下文占用分子（切模型/新建会话）。
    pub fn input_tokens_reset(&mut self) {
        self.context_tokens = None;
        self.context_usage = crate::db::chat::ContextUsageView::default();
        self.pending_step_estimate = None;
        self.last_tokens_model = None;
        self.step_usage = Usage::default();
    }

    /// 重算状态行展示数据：模型/供应商展示名、上限、用量与上下文百分比来自当前选择
    /// （或默认）；输入 token 只在仍属同一模型时保留（切模型清空分子）。
    pub fn refresh_status(&mut self, models: &ModelsSnapshot) {
        let selection = self.effective_selection(models);
        let (model_name, provider_name, variant, context_limit) = match &selection {
            Some(selection) => {
                let provider = models.settings.providers.get(&selection.provider);
                let model = provider.and_then(|provider| provider.models.get(&selection.model));
                let provider_name = provider.map(|provider| provider.name.clone());
                let model_name = model
                    .map(|model| model.name.clone())
                    .or_else(|| Some(selection.model.clone()));
                let limit = model.and_then(|model| model.limit.map(|limit| limit.context));
                // 思考等级与模型名同源（都来自当前生效选择），保证两者永不漂移。
                (model_name, provider_name, selection.variant.clone(), limit)
            }
            None => (None, None, None, None),
        };
        // 切模型清空分子：当前模型（provider/model 稳定键）与上次记录不一致时重置。
        let token_key = selection
            .as_ref()
            .map(|selection| format!("{}/{}", selection.provider, selection.model));
        if let Some(previous) = &self.last_tokens_model
            && Some(previous) != token_key.as_ref()
        {
            self.input_tokens_reset();
        }
        self.last_tokens_model = token_key;
        self.status = ChatStatus {
            model_name,
            provider_name,
            variant,
            context_limit,
            input_tokens: self.context_tokens,
            streaming: self.request.is_busy(),
            omitted_turns: self.omitted_turns_notice.take(),
            blocked_subagents: self.status.blocked_subagents,
            session_cost_micro_usd: usd_to_micro_usd(self.session_cost_usd),
            session_cost_total_requests: self.session_cost_total_requests,
            session_cost_priced_requests: self.session_cost_priced_requests,
            session_cost_breakdown: breakdown_to_status(self.session_cost_breakdown),
            context_usage: self.context_tokens.map(|total| {
                if self.context_usage.context_tokens().is_some() {
                    self.context_usage
                } else {
                    crate::db::chat::ContextUsageView {
                        input: Some(total),
                        output: None,
                        estimate: None,
                    }
                }
            }),
        };
    }

    /// 开始一次新的逻辑模型采样步：登记待绑定的输入估算并清空本步临时用量聚合槽，
    /// 不立刻替换已展示的 `context_tokens` / `context_usage`（直到收到有效 usage 才提升）。
    pub fn begin_step(&mut self, estimate: crate::db::chat::ContextInputEstimate) {
        self.pending_step_estimate = Some(estimate);
        self.step_usage = Usage::default();
    }

    /// 同一逻辑请求退避重试：只清空前一次失败尝试的临时用量聚合槽，保留当前请求估算。
    pub fn on_retry_attempt(&mut self) {
        self.step_usage = Usage::default();
    }

    /// 合并同一次模型响应内分帧到达的 usage，并立即刷新上下文占用与同一步估算快照。
    ///
    /// 只认最后一次模型响应的单步快照：`context_tokens = input + output`，绝不跨
    /// 工具步累加 input。分帧字段后到者覆盖先到者（Anthropic 的 input 在
    /// `message_start`、output 在 `message_delta`）。
    pub fn absorb_usage_delta(&mut self, delta: &Usage) {
        if delta.input.is_some() {
            self.step_usage.input = delta.input;
        }
        if delta.output.is_some() {
            self.step_usage.output = delta.output;
        }
        if delta.cache_read.is_some() {
            self.step_usage.cache_read = delta.cache_read;
        }
        if delta.cache_write.is_some() {
            self.step_usage.cache_write = delta.cache_write;
        }
        if let Some(context) = self.step_usage.context_tokens() {
            self.context_tokens = Some(context);
            let input = self
                .step_usage
                .input
                .map(|v| u64::try_from(v.max(0)).unwrap_or(u64::MAX));
            let output = self
                .step_usage
                .output
                .map(|v| u64::try_from(v.max(0)).unwrap_or(u64::MAX));
            let estimate = self.pending_step_estimate;
            self.context_usage = crate::db::chat::ContextUsageView {
                input,
                output,
                estimate,
            };
            if let Some(est) = estimate
                && let Some(assistant_id) = self.active_assistant_id_for_usage()
            {
                self.message_context_estimates.insert(assistant_id, est);
            }
        }
    }

    fn active_assistant_id_for_usage(&self) -> Option<String> {
        if let Some(id) = &self.stream_assistant {
            return Some(id.clone());
        }
        match &self.request {
            super::RequestState::Streaming { assistant_id, .. } => Some(assistant_id.clone()),
            _ => None,
        }
    }

    /// 一次模型响应结束或分段重置：同步清空单步聚合槽与待绑定估算，保留最后已确认的有效组合。
    pub fn reset_step_usage(&mut self) {
        self.step_usage = Usage::default();
        self.pending_step_estimate = None;
    }

    /// 按当前消息列表与生效的 `/compact` 检查点边界重算上下文占用。
    ///
    /// 对齐 OpenCode `lastAssistantWithUsage`：只取最新生效压缩边界之后的最后一条
    /// 带用量的 assistant 消息；压缩后尚无新回复时清空占用分子（隐藏旧百分比）。
    /// 模型键由 `refresh_status` 按当前选择维护，这里只负责分子。
    pub fn recompute_context_tokens(&mut self, compact: &LxCompact) {
        self.recompute_context_tokens_for_model(compact, None);
    }

    /// 按当前消息列表、生效 `/compact` 边界与可选活动模型标签重算上下文占用。
    ///
    /// 若传入 `active_model_label` 且最新带用量消息来自不同模型，隐藏旧百分比（避免拿旧模型窗口读数套新模型）。
    pub fn recompute_context_tokens_for_model(
        &mut self,
        compact: &LxCompact,
        active_model_label: Option<&str>,
    ) {
        let boundary = compact.active_upto_sequence();
        let recent = self.messages.iter().rev().find(|message| {
            message.role == "assistant"
                && boundary.is_none_or(|upto| message.sequence > upto)
                && (message.input_tokens.is_some() || message.output_tokens.is_some())
        });
        let matched = recent.and_then(|message| {
            if let Some(expected) = active_model_label
                && let Some(actual) = message.model_label.as_deref()
                && actual != expected
            {
                return None;
            }
            let input_opt = message
                .input_tokens
                .map(|v| u64::try_from(v.max(0)).unwrap_or(u64::MAX));
            let output_opt = message
                .output_tokens
                .map(|v| u64::try_from(v.max(0)).unwrap_or(u64::MAX));
            let total = input_opt
                .unwrap_or(0)
                .saturating_add(output_opt.unwrap_or(0));
            let estimate = self.message_context_estimates.get(&message.id).copied();
            Some((
                total,
                crate::db::chat::ContextUsageView {
                    input: input_opt,
                    output: output_opt,
                    estimate,
                },
            ))
        });
        if let Some((total, view)) = matched {
            self.context_tokens = Some(total);
            self.context_usage = view;
        } else {
            self.context_tokens = None;
            self.context_usage = crate::db::chat::ContextUsageView::default();
            self.last_tokens_model = None;
        }
    }

    /// 当前上下文已占用百分比（`0..=100`）；缺少上下文上限或分子时返回 `None`。
    pub fn context_used_percent(&self) -> Option<u8> {
        let limit = self.status.context_limit.filter(|&limit| limit > 0)?;
        let used = self.status.input_tokens.or(self.context_tokens)?;
        let pct = used.saturating_mul(100) / limit;
        Some(u8::try_from(pct.min(100)).unwrap_or(100))
    }

    /// 流中已产生的**输出 token 估算值**（rough）：ASCII 约 4 字符 1 token，
    /// 非 ASCII（CJK 等）约 1 字符 1 token；只统计正文与思考正文。
    /// 仅用于 loading 行的 `↓1.2k tok` 提示；真实 usage 由消息底部统计行给出。
    pub fn stream_output_tokens(&self) -> Option<u64> {
        let message = self.streaming_message()?;
        let mut ascii = 0u64;
        let mut wide = 0u64;
        for step in &message.steps {
            let Some(part) = step.part() else {
                continue;
            };
            for ch in part.content.chars() {
                if ch.is_ascii() {
                    ascii += 1;
                } else {
                    wide += 1;
                }
            }
        }
        let tokens = ascii / 4 + wide;
        (tokens > 0).then_some(tokens)
    }
}

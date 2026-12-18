//! 子 agent Token 预算记账与 `<rollout_budget>` 阈值提醒（对齐 codex-main RolloutBudget）。

use crate::db::chat::Usage;

/// 默认提醒阈值比例：剩余 25% 与剩余 10% 时各注入一次提醒。
const REMINDER_RATIOS: [f64; 2] = [0.25, 0.10];

/// 单个子 agent 单轮 Token 预算记账器。
#[derive(Debug, Clone)]
pub struct SubagentTokenBudget {
    limit_tokens: i64,
    used_tokens: i64,
    /// 已触发过的提醒档位索引（0 = 未触发，1 = 已触发 25%，2 = 已触发 10%）。
    delivered_stage: usize,
}

impl SubagentTokenBudget {
    /// 构造预算器；非正上限视为未配置并返回 `None`。
    pub fn new(limit_tokens: i64) -> Option<Self> {
        (limit_tokens > 0).then_some(Self {
            limit_tokens,
            used_tokens: 0,
            delivered_stage: 0,
        })
    }

    /// 预算上限（token）。
    pub const fn limit_tokens(&self) -> i64 {
        self.limit_tokens
    }

    /// 已累计消耗（token）。
    pub const fn used_tokens(&self) -> i64 {
        self.used_tokens
    }

    /// 剩余可用（token，不返回负数）。
    pub const fn remaining_tokens(&self) -> i64 {
        let remaining = self.limit_tokens - self.used_tokens;
        if remaining > 0 { remaining } else { 0 }
    }

    /// 累加单步采样消耗的 token（input + output），返回是否已耗尽全部预算。
    pub fn record_step_usage(&mut self, step: Usage) -> bool {
        let step_total = step
            .input
            .unwrap_or(0)
            .max(0)
            .saturating_add(step.output.unwrap_or(0).max(0));
        self.used_tokens = self.used_tokens.saturating_add(step_total);
        self.used_tokens >= self.limit_tokens
    }

    /// 检查是否跨过新的剩余阈值（25% / 10%）；若是则返回待注入的英文提醒文本。
    pub fn take_pending_reminder(&mut self) -> Option<String> {
        let remaining = self.remaining_tokens();
        if remaining == 0 {
            return None;
        }
        let mut crossed_stage = 0usize;
        for (index, ratio) in REMINDER_RATIOS.iter().enumerate() {
            let threshold = ((self.limit_tokens as f64) * ratio).floor() as i64;
            if remaining <= threshold {
                crossed_stage = index + 1;
            }
        }
        if crossed_stage > self.delivered_stage {
            self.delivered_stage = crossed_stage;
            Some(format!(
                "<rollout_budget>\nYou have {} tokens left in your token budget (limit: {}). Wrap up active investigation and produce your final summary soon.\n</rollout_budget>",
                remaining, self.limit_tokens
            ))
        } else {
            None
        }
    }
}

/// Explorer 只读检索深度档位（D10 / design §8.3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExplorerThoroughness {
    /// 快速定向查找（提醒 5 / 工具上限 8 / 含总结最多 9）。
    Quick,
    /// 默认根因与回归点定位（提醒 12 / 工具上限 20 / 含总结最多 21）。
    #[default]
    Medium,
    /// 跨模块或跨仓深入核对（提醒 24 / 工具上限 40 / 含总结最多 41）。
    VeryThorough,
}

impl ExplorerThoroughness {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Quick => "quick",
            Self::Medium => "medium",
            Self::VeryThorough => "very_thorough",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "quick" => Some(Self::Quick),
            "medium" => Some(Self::Medium),
            "very_thorough" => Some(Self::VeryThorough),
            _ => None,
        }
    }

    /// 首次 60% 收敛提醒步数（`ceil(0.6 * cap)`）。
    pub const fn nudge_at(self) -> u32 {
        match self {
            Self::Quick => 5,
            Self::Medium => 12,
            Self::VeryThorough => 24,
        }
    }

    /// 最后一次可调用探索工具的采样步数上限。
    pub const fn max_exploration_steps(self) -> u32 {
        match self {
            Self::Quick => 8,
            Self::Medium => 20,
            Self::VeryThorough => 40,
        }
    }

    /// 触顶后含至多一次无工具总结的最大总有效采样数。
    pub const fn max_total_steps(self) -> u32 {
        self.max_exploration_steps() + 1
    }
}

/// 每次有效探索采样后的预算动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplorerStepAction {
    Continue,
    /// 达到 60% 阈值：仅注入一次收敛提醒。
    InjectNudge(String),
    /// 达到工具采样上限且模型仍发出工具调用：结算本步合法调用后禁用工具面，仅允许最后一次无工具总结。
    EnterFinalSummaryOnly(String),
    /// 模型已直接产出最终文本答复，正常收尾（若触顶前直接收尾则不标 partial）。
    CompletedNormally,
    /// 已在无工具总结步仍未收尾或重复越界：立即按 `partial (step_limit)` 终止。
    StopPartial,
}

/// Explorer 单任务有效采样次数预算器（与 `SubagentTokenBudget` 并存）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplorerStepBudget {
    thoroughness: ExplorerThoroughness,
    steps_taken: u32,
    nudge_sent: bool,
    summary_only: bool,
    hit_step_limit: bool,
}

impl ExplorerStepBudget {
    pub fn new(thoroughness: ExplorerThoroughness) -> Self {
        Self {
            thoroughness,
            steps_taken: 0,
            nudge_sent: false,
            summary_only: false,
            hit_step_limit: false,
        }
    }

    pub const fn thoroughness(&self) -> ExplorerThoroughness {
        self.thoroughness
    }

    pub const fn steps_taken(&self) -> u32 {
        self.steps_taken
    }

    pub const fn hit_step_limit(&self) -> bool {
        self.hit_step_limit
    }

    pub const fn is_summary_only(&self) -> bool {
        self.summary_only
    }

    /// 记录一次已被接纳的探索模型响应（无论本步含几个并行工具，只计 1 步；重试与摘要不调用本方法）。
    pub fn record_effective_step(&mut self, had_tool_calls: bool) -> ExplorerStepAction {
        self.steps_taken = self.steps_taken.saturating_add(1);
        if !had_tool_calls {
            return ExplorerStepAction::CompletedNormally;
        }
        if self.summary_only {
            self.hit_step_limit = true;
            return ExplorerStepAction::StopPartial;
        }
        let cap = self.thoroughness.max_exploration_steps();
        if self.steps_taken >= cap {
            self.summary_only = true;
            self.hit_step_limit = true;
            return ExplorerStepAction::EnterFinalSummaryOnly(format!(
                "<exploration_budget>\nExploration step limit reached ({}/{} steps for '{}' thoroughness). Tools are now disabled. Produce your final concise report now with verified findings (path:line), clearly mark status as partial (reason=step_limit), list what was inspected, and name the uncovered scope for follow-up.\n</exploration_budget>",
                self.steps_taken,
                cap,
                self.thoroughness.as_str()
            ));
        }
        let nudge_at = self.thoroughness.nudge_at();
        if !self.nudge_sent && self.steps_taken >= nudge_at {
            self.nudge_sent = true;
            let remaining = cap.saturating_sub(self.steps_taken);
            return ExplorerStepAction::InjectNudge(format!(
                "<exploration_budget>\nYou have used {}/{} exploration steps ({} remaining for '{}' thoroughness). Converge on the remaining decisive evidence, avoid redundant reads, and wrap up with concise path:line findings.\n</exploration_budget>",
                self.steps_taken,
                cap,
                remaining,
                self.thoroughness.as_str()
            ));
        }
        ExplorerStepAction::Continue
    }
}

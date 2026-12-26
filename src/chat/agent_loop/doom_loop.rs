//! 重复相同工具调用与短周期循环熔断器（`doom_loop`）。
//!
//! 防止子代理或主会话连续多次调用完全相同的工具与参数，或以 2~4 步为周期
//! 空转烧掉大量上下文与费用：先注入英文 `<system-update>` 纠偏一次，若不收敛则
//! 以稳定错误码熔断本轮。

use std::collections::VecDeque;

use serde_json::Value;

use super::ReadyToolCall;
use super::context::ModelContext;

/// 触发工具调用死循环熔断时的稳定错误码。
pub(super) const TOOL_CALL_LOOP_CODE: &str = "tool call loop detected";

/// 连续完全相同调用触发软警告与硬熔断的次数阈值。
pub(super) const IDENTICAL_WARN_THRESHOLD: usize = 3;
pub(super) const IDENTICAL_BREAK_THRESHOLD: usize = 5;

/// 短周期循环（周期 2..=4）的滑动窗口与完整循环次数阈值。
pub(super) const CYCLE_WINDOW: usize = 24;
pub(super) const CYCLE_MIN_PERIOD: usize = 2;
pub(super) const CYCLE_MAX_PERIOD: usize = 4;
pub(super) const CYCLE_WARN_REPEATS: usize = 3;
pub(super) const CYCLE_BREAK_REPEATS: usize = 4;

/// 高上下文区连续单发排错/探测调用的软提醒阈值（不熔断，仅提示批量读取与减少重复校验）。
pub(super) const HIGH_CONTEXT_MICRO_LOOP_TOKENS: u64 = 50_000;
pub(super) const HIGH_CONTEXT_SINGLE_PROBE_THRESHOLD: usize = 6;

/// 单次记录后的循环判定结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LoopAction {
    Continue,
    Warn(String),
    Break(String),
}

/// 单轮内跨步追踪非豁免工具调用指纹的检测器。
#[derive(Debug, Default)]
pub(super) struct DoomLoopDetector {
    history: VecDeque<String>,
    /// 本轮是否已在先前的模型步向模型注入过死循环纠偏警告。
    warned: bool,
    /// 高上下文区（>= 50k tokens）连续单发 `exec_command`/`read`/`search` 的步数。
    high_ctx_single_probe_streak: usize,
    /// 当前连续段内是否已发出过一次高上下文效率软提醒。
    high_ctx_nudged: bool,
}

impl DoomLoopDetector {
    pub(super) fn new() -> Self {
        Self {
            history: VecDeque::with_capacity(CYCLE_WINDOW),
            warned: false,
            high_ctx_single_probe_streak: 0,
            high_ctx_nudged: false,
        }
    }

    /// 新的 steer 输入或纯文本回复后清空历史连续计数。
    pub(super) fn reset(&mut self) {
        self.history.clear();
        self.warned = false;
        self.high_ctx_single_probe_streak = 0;
        self.high_ctx_nudged = false;
    }

    /// 记录一次工具调用并返回警告或熔断决策；合法轮询调用直接豁免。
    pub(super) fn record_call(&mut self, name: &str, arguments_json: &str) -> LoopAction {
        if is_exempt_call(name, arguments_json) {
            return LoopAction::Continue;
        }
        let fp = fingerprint(name, arguments_json);
        if self.history.len() == CYCLE_WINDOW {
            self.history.pop_front();
        }
        self.history.push_back(fp);

        let slice = self.history.make_contiguous();
        let Some(last) = slice.last() else {
            return LoopAction::Continue;
        };
        let identical_streak = slice.iter().rev().take_while(|item| *item == last).count();
        if identical_streak >= IDENTICAL_BREAK_THRESHOLD {
            return LoopAction::Break(TOOL_CALL_LOOP_CODE.to_string());
        }

        let mut cycle_warn: Option<(usize, usize)> = None;
        for period in CYCLE_MIN_PERIOD..=CYCLE_MAX_PERIOD {
            if slice.len() < period * CYCLE_WARN_REPEATS {
                continue;
            }
            let tail = &slice[slice.len() - period..];
            if tail.iter().all(|item| item == &tail[0]) {
                continue;
            }
            let mut repeats = 1usize;
            let mut end = slice.len() - period;
            while end >= period && &slice[end - period..end] == tail {
                repeats += 1;
                end -= period;
            }
            if repeats >= CYCLE_BREAK_REPEATS {
                return LoopAction::Break(TOOL_CALL_LOOP_CODE.to_string());
            }
            if repeats >= CYCLE_WARN_REPEATS && cycle_warn.is_none() {
                cycle_warn = Some((period, repeats));
            }
        }

        if identical_streak == IDENTICAL_WARN_THRESHOLD {
            return LoopAction::Warn(format!(
                "Loop detected: you have called `{name}` with identical arguments {IDENTICAL_WARN_THRESHOLD} times in a row. \
                 Stop repeating the same call; switch strategy (for example, use code-search MCP tools or change parameters), \
                 or finish and report your current findings."
            ));
        }
        if let Some((period, repeats)) = cycle_warn {
            return LoopAction::Warn(format!(
                "Loop detected: you repeated the same {period}-call tool cycle {repeats} times in a row (latest: `{name}`). \
                 Stop cycling through the same calls; switch strategy (use MCP search tools or change parameters), \
                 or finish and report your current findings."
            ));
        }
        LoopAction::Continue
    }

    /// 检查本步已结算的一组调用；先在某一步注入 `<system-update>` 纠偏，若后续步仍不收敛则硬熔断。
    pub(super) fn observe_step(
        &mut self,
        calls: &[ReadyToolCall],
        context: &mut ModelContext,
    ) -> Option<&'static str> {
        let warned_before_step = self.warned;
        let mut saw_break = false;
        let mut last_break_tool: Option<&str> = None;
        let mut pending_warning: Option<String> = None;
        for call in calls {
            match self.record_call(&call.name, &call.arguments_json) {
                LoopAction::Break(_) => {
                    saw_break = true;
                    last_break_tool = Some(call.name.as_str());
                }
                LoopAction::Warn(message) => pending_warning = Some(message),
                LoopAction::Continue => {}
            }
        }
        if saw_break {
            if warned_before_step {
                return Some(TOOL_CALL_LOOP_CODE);
            }
            let message = pending_warning.unwrap_or_else(|| {
                let tool = last_break_tool.unwrap_or("tool");
                format!(
                    "Loop detected: you repeated `{tool}` calls in a tight loop. \
                     Stop repeating the same calls; switch strategy (use MCP search tools or change parameters), \
                     or finish and report your current findings."
                )
            });
            self.warned = true;
            context.push_user_context(crate::chat::agent::wrap_system_update(&message));
            return None;
        }
        let had_warning = pending_warning.is_some();
        if let Some(message) = pending_warning {
            self.warned = true;
            context.push_user_context(crate::chat::agent::wrap_system_update(&message));
        } else if !self.has_active_repetition() {
            self.warned = false;
        }
        // 高上下文区连续单发排错/探测微循环软提醒（仅提醒一次，不熔断，且不与死循环告警同歩双发）。
        let is_single_probe = calls.len() == 1
            && matches!(
                calls[0].name.as_str(),
                "exec_command" | "read" | "search" | "glob"
            );
        if is_single_probe && context.predicted_next_tokens() >= HIGH_CONTEXT_MICRO_LOOP_TOKENS {
            self.high_ctx_single_probe_streak = self.high_ctx_single_probe_streak.saturating_add(1);
            if !had_warning
                && self.high_ctx_single_probe_streak == HIGH_CONTEXT_SINGLE_PROBE_THRESHOLD
                && !self.high_ctx_nudged
            {
                self.high_ctx_nudged = true;
                let nudge = if context.is_subagent() {
                    "High-context efficiency note: you have executed several single-step inspect calls in a row above 50k tokens. \
                     Batch related `read`/`search`/`glob` calls in one turn and summarize findings once evidence is sufficient."
                } else {
                    "High-context efficiency note: you have executed several single-step inspect/test calls in a row above 50k tokens. \
                     Batch related reads or edits in one turn, run targeted/full verification once after edits, and avoid repeating already-passed checks."
                };
                context.push_user_context(crate::chat::agent::wrap_system_update(nudge));
            }
        } else {
            self.high_ctx_single_probe_streak = 0;
            self.high_ctx_nudged = false;
        }
        None
    }

    /// 当前尾部是否仍处于至少 2 次连续相同或至少 2 轮周期的重复序列中。
    fn has_active_repetition(&mut self) -> bool {
        let slice = self.history.make_contiguous();
        let Some(last) = slice.last() else {
            return false;
        };
        if slice.iter().rev().take_while(|item| *item == last).count() >= 2 {
            return true;
        }
        for period in CYCLE_MIN_PERIOD..=CYCLE_MAX_PERIOD {
            if slice.len() < period * 2 {
                continue;
            }
            let tail = &slice[slice.len() - period..];
            if !tail.iter().all(|item| item == &tail[0])
                && &slice[slice.len() - period * 2..slice.len() - period] == tail
            {
                return true;
            }
        }
        false
    }
}

/// 豁免合法轮询等待调用：`wait_agent` 与空 `chars` 的 `write_stdin`。
fn is_exempt_call(name: &str, arguments_json: &str) -> bool {
    if name == "wait_agent" {
        return true;
    }
    if name == "write_stdin"
        && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(arguments_json)
    {
        let chars_empty = map
            .get("chars")
            .is_none_or(|val| val.as_str().is_some_and(str::is_empty));
        let terminate = map
            .get("terminate")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        return chars_empty && !terminate;
    }
    false
}

/// 构造规范化指纹：`tool_name\0canonical_json`。
fn fingerprint(name: &str, arguments_json: &str) -> String {
    let canonical = match serde_json::from_str::<Value>(arguments_json) {
        Ok(value) => {
            let mut buf = String::new();
            write_canonical_json(&value, &mut buf);
            buf
        }
        Err(_) => arguments_json.trim().to_string(),
    };
    format!("{name}\0{canonical}")
}

/// 按字典序键序列化 JSON，抹除键序与空白差异。
fn write_canonical_json(value: &Value, out: &mut String) {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            if let Ok(encoded) = serde_json::to_string(value) {
                out.push_str(&encoded);
            }
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            out.push('{');
            for (index, (key, val)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                if let Ok(encoded_key) = serde_json::to_string(key) {
                    out.push_str(&encoded_key);
                }
                out.push(':');
                write_canonical_json(val, out);
            }
            out.push('}');
        }
    }
}

//! 重复相同工具调用与短周期循环熔断器（`doom_loop`）。
//!
//! 防止子代理或主会话连续多次调用完全相同的工具与参数，或以 2~4 步为周期
//! 空转烧掉大量上下文与费用：先注入英文 `<system-update>` 纠偏一次，若不收敛则
//! 以稳定错误码熔断本轮。

use std::collections::VecDeque;
use std::path::PathBuf;

use serde_json::Value;

use crate::chat::events::RequestPurpose;
use crate::chat::work_mode::WorkMode;

use super::ReadyToolCall;
use super::admission::is_confirmed_read_only_mcp_call;
use super::context::ModelContext;

/// 触发工具调用死循环熔断时的稳定错误码。
pub(super) const TOOL_CALL_LOOP_CODE: &str = "tool call loop detected";

/// 高上下文 Build 主会话持续无进展重复读取触发暂停的稳定原因码。
pub(super) const REPEATED_READ_PAUSE_REASON: &str = "repeated_read_no_progress";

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

/// 高上下文 Build 主会话重复读取保护窗口与阈值（lx 自有两阶段规则）。
pub(super) const REPEATED_READ_HISTORY_LIMIT: usize = 32;
pub(super) const REPEATED_READ_WARN_WINDOW: usize = 12;
pub(super) const REPEATED_READ_WARN_THRESHOLD: usize = 6;
pub(super) const REPEATED_READ_PAUSE_WINDOW: usize = 8;
pub(super) const REPEATED_READ_PAUSE_THRESHOLD: usize = 5;

/// 已提交给模型的单次有效文件读取范围元数据（仅保留路径、版本与实际闭区间）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReadObservation {
    pub(super) path: PathBuf,
    pub(super) version: String,
    pub(super) start_line: u64,
    pub(super) end_line: u64,
}

impl ReadObservation {
    pub(super) fn line_count(&self) -> u64 {
        self.end_line
            .saturating_sub(self.start_line)
            .saturating_add(1)
    }
}

/// 步末循环与无进展保护的综合决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StepObservation {
    Continue,
    Break(&'static str),
    Pause(&'static str),
}

#[derive(Debug, Clone)]
enum ReadRepeatPhase {
    Collecting { window: VecDeque<bool> },
    Warned { window: Vec<bool> },
}

impl Default for ReadRepeatPhase {
    fn default() -> Self {
        Self::Collecting {
            window: VecDeque::with_capacity(REPEATED_READ_WARN_WINDOW),
        }
    }
}

/// 单次记录后的循环判定结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LoopAction {
    Continue,
    Warn(String),
    Break(String),
}

/// 单轮内跨步追踪非豁免工具调用指纹及高上下文重复读取的检测器。
#[derive(Debug, Default)]
pub(super) struct DoomLoopDetector {
    history: VecDeque<String>,
    /// 本轮是否已在先前的模型步向模型注入过死循环纠偏警告。
    warned: bool,
    /// 高上下文区（>= 50k tokens）连续单发 `exec_command`/`read`/`search` 的步数。
    high_ctx_single_probe_streak: usize,
    /// 当前连续段内是否已发出过一次高上下文效率软提醒。
    high_ctx_nudged: bool,
    /// 最近已提交的有效文本文件读取（有界 32 条），附带是否命中 ≥80% 重叠标记。
    recent_reads: VecDeque<(ReadObservation, bool)>,
    /// 两阶段重复读取状态（独立于精确循环 `warned`）。
    read_phase: ReadRepeatPhase,
    /// 上一次观察到的工作目录（切换目录时清窗口）。
    last_cwd: Option<PathBuf>,
}

impl DoomLoopDetector {
    pub(super) fn new() -> Self {
        Self {
            history: VecDeque::with_capacity(CYCLE_WINDOW),
            warned: false,
            high_ctx_single_probe_streak: 0,
            high_ctx_nudged: false,
            recent_reads: VecDeque::with_capacity(REPEATED_READ_HISTORY_LIMIT),
            read_phase: ReadRepeatPhase::default(),
            last_cwd: None,
        }
    }

    /// 新的 steer 输入或纯文本回复后清空历史连续计数。
    pub(super) fn reset(&mut self) {
        self.history.clear();
        self.warned = false;
        self.high_ctx_single_probe_streak = 0;
        self.high_ctx_nudged = false;
        self.reset_repeated_reads();
    }

    /// 仅清空高上下文重复读取保护状态（不影响精确重复检测）。
    fn reset_repeated_reads(&mut self) {
        self.recent_reads.clear();
        self.read_phase = ReadRepeatPhase::default();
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

    /// 检查本步已结算的一组调用；先在某一步注入 `<system-update>` 纠偏，若后续步仍不收敛则硬熔断；
    /// 在高上下文 Build 主会话下额外执行两阶段重复读取无进展保护（先提醒，持续重复才暂停）。
    pub(super) fn observe_step(
        &mut self,
        calls: &[ReadyToolCall],
        context: &mut ModelContext,
        live_mcp: Option<&crate::mcp::McpToolSnapshot>,
    ) -> StepObservation {
        let step_reads = context.take_step_read_observations();
        let step_failed_calls = context.take_step_failed_calls();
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
                return StepObservation::Break(TOOL_CALL_LOOP_CODE);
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
            return StepObservation::Continue;
        }
        let mut had_warning = pending_warning.is_some();
        if let Some(message) = pending_warning {
            self.warned = true;
            context.push_user_context(crate::chat::agent::wrap_system_update(&message));
        } else if !self.has_active_repetition() {
            self.warned = false;
        }

        // 高上下文 Build 主会话两阶段重复读取保护（独立于精确循环 `warned`）。
        if let Some(obs) =
            self.observe_repeated_reads(calls, &step_reads, &step_failed_calls, context, live_mcp)
        {
            match obs {
                RepeatedReadOutcome::Pause => {
                    return StepObservation::Pause(REPEATED_READ_PAUSE_REASON);
                }
                RepeatedReadOutcome::Warned => {
                    had_warning = true;
                }
            }
        }

        // 高上下文区连续单发排错/探测微循环软提醒（仅提醒一次，不熔断，且不与死循环/重复读告警同步双发）。
        // 已证实只读的 MCP 调用与 `mcp_search` 同样计入单发探测，避免穿插代码图查询反复清零计数器。
        let is_single_probe = calls.len() == 1
            && (matches!(
                calls[0].name.as_str(),
                "exec_command" | "read" | "search" | "glob" | "mcp_search"
            ) || is_confirmed_read_only_mcp_call(&calls[0], live_mcp));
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
        StepObservation::Continue
    }

    /// 评估高上下文 Build 主会话的同版本区间重复读取。
    fn observe_repeated_reads(
        &mut self,
        calls: &[ReadyToolCall],
        step_reads: &std::collections::HashMap<String, ReadObservation>,
        step_failed_calls: &std::collections::HashSet<String>,
        context: &mut ModelContext,
        live_mcp: Option<&crate::mcp::McpToolSnapshot>,
    ) -> Option<RepeatedReadOutcome> {
        let in_scope = context.work_mode == WorkMode::Build
            && !context.is_subagent()
            && context.request.purpose == RequestPurpose::Chat
            && context.predicted_next_tokens() >= HIGH_CONTEXT_MICRO_LOOP_TOKENS;
        if !in_scope {
            self.reset_repeated_reads();
            self.last_cwd = Some(context.cwd.clone());
            return None;
        }
        if self.last_cwd.as_deref() != Some(context.cwd.as_path()) {
            self.reset_repeated_reads();
            self.last_cwd = Some(context.cwd.clone());
        }

        // 本步起始阶段冻结：同一步多条读合并决策，不因单个批次连续触发两阶段。
        let started_warned = matches!(self.read_phase, ReadRepeatPhase::Warned { .. });
        let mut reset_during_step = false;
        for call in calls {
            let is_non_resetting_probe = matches!(
                call.name.as_str(),
                "read" | "search" | "glob" | "mcp_search"
            ) || is_confirmed_read_only_mcp_call(call, live_mcp);
            if !is_non_resetting_probe {
                // 失败的写/编辑/验证调用未改变工作状态，不重置重复读取窗口。
                if !step_failed_calls.contains(&call.call_id) {
                    self.reset_repeated_reads();
                    reset_during_step = true;
                }
                continue;
            }
            if call.name != "read" {
                continue;
            }
            let Some(raw_obs) = step_reads.get(&call.call_id) else {
                continue;
            };
            let mut obs = raw_obs.clone();
            obs.path = normalize_lexical_path(&obs.path);
            let prior: Vec<(u64, u64)> = self
                .recent_reads
                .iter()
                .filter(|(prev, _)| prev.path == obs.path && prev.version == obs.version)
                .map(|(prev, _)| (prev.start_line, prev.end_line))
                .collect();
            let covered = union_overlap_lines(&prior, obs.start_line, obs.end_line);
            let is_repeat = u128::from(covered) * 5 >= u128::from(obs.line_count()) * 4;
            if self.recent_reads.len() == REPEATED_READ_HISTORY_LIMIT {
                self.recent_reads.pop_front();
            }
            self.recent_reads.push_back((obs, is_repeat));

            match &mut self.read_phase {
                ReadRepeatPhase::Collecting { window } => {
                    if window.len() == REPEATED_READ_WARN_WINDOW {
                        window.pop_front();
                    }
                    window.push_back(is_repeat);
                }
                ReadRepeatPhase::Warned { window } => {
                    if window.len() < REPEATED_READ_PAUSE_WINDOW {
                        window.push(is_repeat);
                    }
                }
            }
        }

        if reset_during_step {
            return None;
        }
        if !started_warned {
            if let ReadRepeatPhase::Collecting { window } = &self.read_phase
                && window.len() == REPEATED_READ_WARN_WINDOW
            {
                let repeats = window.iter().filter(|&&r| r).count();
                if repeats >= REPEATED_READ_WARN_THRESHOLD {
                    self.read_phase = ReadRepeatPhase::Warned {
                        window: Vec::with_capacity(REPEATED_READ_PAUSE_WINDOW),
                    };
                    let top_files = top_repeated_read_filenames(&self.recent_reads, 2);
                    let files_clause = if top_files.is_empty() {
                        String::new()
                    } else {
                        format!(" (most repeated: {})", top_files.join(", "))
                    };
                    let msg = format!(
                        "{repeats} of your last {REPEATED_READ_WARN_WINDOW} reads substantially overlap earlier reads of the same file versions{files_clause}. \
                         Stop re-reading these files; use the evidence already gathered, take the next concrete action, or explain the blocker. \
                         Continued overlap may pause this turn."
                    );
                    context.push_user_context(crate::chat::agent::wrap_system_update(&msg));
                    return Some(RepeatedReadOutcome::Warned);
                }
            }
            return None;
        }

        if let ReadRepeatPhase::Warned { window } = &self.read_phase
            && window.len() >= REPEATED_READ_PAUSE_WINDOW
        {
            let repeats = window
                .iter()
                .take(REPEATED_READ_PAUSE_WINDOW)
                .filter(|&&r| r)
                .count();
            if repeats >= REPEATED_READ_PAUSE_THRESHOLD {
                return Some(RepeatedReadOutcome::Pause);
            }
            // 已收敛：重置为全新收集窗口，避免同批残留样本再次触发。
            self.read_phase = ReadRepeatPhase::default();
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepeatedReadOutcome {
    Warned,
    Pause,
}

/// 纯词法路径规范化（折叠 `.` 与可抵消的 `..`，不触碰磁盘 IO）。
fn normalize_lexical_path(path: &std::path::Path) -> PathBuf {
    use std::path::Component;
    let mut parts: Vec<Component<'_>> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => parts.push(comp),
            },
            other => parts.push(other),
        }
    }
    let mut out = PathBuf::new();
    for part in parts {
        out.push(part.as_os_str());
    }
    out
}

/// 从触发警告的最近 12 条读取中，按 `(path, version)` 挑出命中 `is_repeat` 次数最多的前 `limit` 个文件名。
///
/// 仅展示 `file_name`（不泄露绝对路径）；若入围文件名发生冲突则补上一级父目录名消歧。
fn top_repeated_read_filenames(
    reads: &VecDeque<(ReadObservation, bool)>,
    limit: usize,
) -> Vec<String> {
    let skip = reads.len().saturating_sub(REPEATED_READ_WARN_WINDOW);
    let mut counts: std::collections::HashMap<(&std::path::Path, &str), usize> =
        std::collections::HashMap::new();
    for (obs, is_repeat) in reads.iter().skip(skip) {
        if *is_repeat {
            *counts
                .entry((obs.path.as_path(), obs.version.as_str()))
                .or_insert(0) += 1;
        }
    }
    let mut ranked: Vec<(&std::path::Path, usize)> = counts
        .into_iter()
        .map(|((path, _), count)| (path, count))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    let mut selected: Vec<&std::path::Path> = Vec::with_capacity(limit);
    for (path, _) in ranked {
        if !selected.contains(&path) {
            selected.push(path);
            if selected.len() >= limit {
                break;
            }
        }
    }
    let basenames: Vec<String> = selected
        .iter()
        .filter_map(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .collect();
    let has_dup_basename = basenames.len() > 1
        && basenames
            .iter()
            .any(|b| basenames.iter().filter(|x| *x == b).count() > 1);
    selected
        .into_iter()
        .filter_map(|p| {
            let file = p.file_name()?.to_str().filter(|s| !s.is_empty())?;
            if has_dup_basename
                && let Some(parent) = p
                    .parent()
                    .and_then(|d| d.file_name())
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
            {
                return Some(format!("{parent}/{file}"));
            }
            Some(file.to_string())
        })
        .collect()
}

/// 计算 `prior` 中所有闭区间与 `[start, end]` 交集的并集总行数（排序合并，零按行分配）。
pub(super) fn union_overlap_lines(prior: &[(u64, u64)], start: u64, end: u64) -> u64 {
    if end < start {
        return 0;
    }
    let mut clipped: Vec<(u64, u64)> = prior
        .iter()
        .filter_map(|&(ps, pe)| {
            let s = ps.max(start);
            let e = pe.min(end);
            (s <= e).then_some((s, e))
        })
        .collect();
    if clipped.is_empty() {
        return 0;
    }
    clipped.sort_unstable();
    let mut total = 0u64;
    let (mut cur_s, mut cur_e) = clipped[0];
    for (s, e) in clipped.into_iter().skip(1) {
        if s <= cur_e.saturating_add(1) {
            cur_e = cur_e.max(e);
        } else {
            total = total.saturating_add(cur_e.saturating_sub(cur_s).saturating_add(1));
            cur_s = s;
            cur_e = e;
        }
    }
    total.saturating_add(cur_e.saturating_sub(cur_s).saturating_add(1))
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

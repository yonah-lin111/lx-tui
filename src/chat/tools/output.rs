//! 结构化结果的三种呈现：模型文本、UI 摘要、DB 落库 JSON。
//!
//! 三者都在本文件生成，保证截断标志、`next_offset` 与部分成功语义只有一处口径。
//! 摘要绝不包含文件内容；落库 JSON 超限时截断正文并显式写 `truncated: true`。

use serde_json::{Value, json};

use super::diff::FileDiff;
use super::types::{
    FileChange, FileChangeKind, ReadKind, SearchMatch, ToolExecutionResult, ToolSummary,
};
use super::{MAX_READ_LINE_CHARS, MAX_TOOL_RESULT_BYTES};

mod file;
mod subagent;

use subagent::format_subagent;

/// 显式 `change_directory` 工具返回给模型的唯一目录反馈文本（与结构化展示片段同源）。
pub fn format_change_directory_for_model(
    from: &std::path::Path,
    to: &std::path::Path,
    changed: bool,
) -> String {
    if changed {
        format!(
            "Changed working directory from {} to {}. Relative paths and workspace-write permissions now apply to {}; the previous directory is no longer writable unless you switch back.",
            from.display(),
            to.display(),
            to.display()
        )
    } else {
        format!("Working directory is already {}.", to.display())
    }
}

/// 把结构化结果转成给模型的唯一文本表示。
///
/// 所有截断都显式呈现（`truncated` / `next_offset` / 行截断标记），不静默省略。
pub fn format_for_model(result: &ToolExecutionResult) -> String {
    match result {
        ToolExecutionResult::Read {
            path,
            kind,
            content,
            image: _,
            start_line,
            end_line,
            next_offset,
            total_lines,
            version,
            line_truncated,
            entries_truncated,
            offset_past_eof,
            large_file_slice,
            ..
        } => format_read(ReadReport {
            path,
            kind: *kind,
            content,
            start_line: *start_line,
            end_line: *end_line,
            next_offset: *next_offset,
            total_lines: *total_lines,
            version: version.as_deref(),
            line_truncated: *line_truncated,
            entries_truncated: *entries_truncated,
            offset_past_eof: *offset_past_eof,
            large_file_slice: *large_file_slice,
        }),
        ToolExecutionResult::Search {
            matches,
            truncated,
            files_scanned,
        } => format_search(matches, *truncated, *files_scanned),
        ToolExecutionResult::Glob {
            root,
            pattern,
            paths,
            total_matched,
            truncated,
            files_scanned,
        } => format_glob(
            root,
            pattern,
            paths,
            *total_matched,
            *truncated,
            *files_scanned,
        ),
        ToolExecutionResult::Edit {
            changes,
            partial,
            skipped_noops,
        } => format_edit(changes, *partial, skipped_noops),
        ToolExecutionResult::Write {
            path,
            created,
            added,
            removed,
            ..
        } => {
            let action = if *created { "Created" } else { "Overwrote" };
            format!(
                "{action} {}\nadded {added} line(s), removed {removed} line(s)",
                path.display()
            )
        }
        ToolExecutionResult::Process(result) => format_process(result),
        ToolExecutionResult::Plan(snapshot) => format_plan(snapshot),
        ToolExecutionResult::Ask(result) => format_ask(result),
        // 异步提问立即返回 approved 形状；答案随后以结构化用户消息注入。
        ToolExecutionResult::AskAsyncAccepted { .. } => "{\"accepted\":true}".to_string(),
        ToolExecutionResult::Subagent(outcome) => format_subagent(outcome),
        ToolExecutionResult::Hybrid(outcome) => outcome.format_for_model(),
        ToolExecutionResult::Mcp(result) => {
            let mut text = result.text.clone();
            for image in &result.images {
                text.push_str(&format!(
                    "\n[image attached: {} {}x{}]",
                    image.mime, image.width, image.height
                ));
            }
            if result.images_omitted > 0 {
                text.push_str(&format!(
                    "\n[{} more image(s) omitted]",
                    result.images_omitted
                ));
            }
            if result.truncated {
                text.push_str("\n[truncated]");
            }
            text
        }
        // 联网搜索：组合文本已在执行层按查询分段生成，正文原样回放。
        ToolExecutionResult::WebSearch(result) => result.text.clone(),
        ToolExecutionResult::CurrentTime { current_time } => {
            format!("current_time: {current_time}\n")
        }
        ToolExecutionResult::ChangeDirectory {
            from, to, changed, ..
        } => format_change_directory_for_model(from, to, *changed),
        ToolExecutionResult::WorkMode { summary, .. } => summary.clone(),
        ToolExecutionResult::InspectCommand(res) => {
            super::inspect_command::format_inspect_for_model(res)
        }
        ToolExecutionResult::Failed {
            code,
            message,
            changes,
        } => format_failure(*code, message, changes),
    }
}

/// 进程工具结果：状态 / 退出码 / 输出区间 / 输出正文。
///
/// 非零退出、超时与中断都写成明确的失败行，绝不让模型把它读成「命令成功」。
fn format_process(result: &crate::chat::process::ProcessResult) -> String {
    use crate::chat::process::ProcessState;
    use crate::chat::sandbox::SandboxApprovalKind;
    let mut text = String::new();
    if let Some(retry) = result.sandbox_retry {
        let prefix = retry
            .prefix_range
            .and_then(|(start, end)| result.command.get(start as usize..end as usize))
            .filter(|part| !part.is_empty());
        match retry.kind {
            SandboxApprovalKind::Retry => {
                if retry.for_session {
                    text.push_str(&format!(
                        "sandbox denied the first attempt; retried with escalation (approved for session: {}).\n",
                        crate::chat::sandbox::command_preview(&result.command)
                    ));
                } else {
                    text.push_str(
                        "sandbox denied the first attempt; retried with escalation (approved once).\n",
                    );
                }
            }
            SandboxApprovalKind::Escalation => {
                let scope = if retry.additional {
                    "additional sandbox permissions"
                } else {
                    "sandbox escalation"
                };
                if retry.for_session {
                    match prefix {
                        Some(prefix) => {
                            text.push_str(&format!("{scope} approved for session: {prefix}.\n"))
                        }
                        None => text.push_str(&format!("{scope} approved for session.\n")),
                    }
                } else {
                    text.push_str(&format!("{scope} approved once.\n"));
                }
            }
            SandboxApprovalKind::Rule => {
                if retry.for_session {
                    match prefix {
                        Some(prefix) => text
                            .push_str(&format!("sandbox rule approved for session: {prefix}.\n")),
                        None => text.push_str("sandbox rule approved for session.\n"),
                    }
                } else {
                    text.push_str("sandbox rule approved once.\n");
                }
            }
            SandboxApprovalKind::ChangeDirectory => {}
        }
    }
    match &result.state {
        ProcessState::Exited { code } => {
            text.push_str(&format!(
                "{} finished with exit code {}\n",
                result.command,
                code.map_or_else(|| "unknown".to_string(), |code| code.to_string())
            ));
        }
        ProcessState::Running | ProcessState::Starting => {
            if result.backgrounded {
                let reason = match result.background_reason {
                    Some(crate::chat::process::BackgroundReason::Explicit) => {
                        "started in the background"
                    }
                    Some(crate::chat::process::BackgroundReason::Timeout) => {
                        "did not finish within its foreground timeout and was moved to the background"
                    }
                    Some(crate::chat::process::BackgroundReason::UserShortcut) => {
                        "was moved to the background by the user"
                    }
                    None => "is running in the background",
                };
                text.push_str(&format!(
                    "{} {reason}; shell_id=sh_{}, session_id={}. You will be notified \
                     automatically via <background-result kind=\"shell\"> when it completes. \
                     Do not poll.\n",
                    result.command, result.session_id, result.session_id
                ));
            } else {
                text.push_str(&format!(
                    "{} is still running; session_id={} (use write_stdin to send interactive input or terminate)\n",
                    result.command, result.session_id
                ));
            }
        }
        ProcessState::Stopped => {
            text.push_str(&format!("{} was stopped\n", result.command));
        }
        ProcessState::TimedOut => {
            text.push_str(&format!("{} timed out and was stopped\n", result.command));
        }
        ProcessState::Interrupted => {
            text.push_str(&format!(
                "{} was interrupted; its final state is unknown\n",
                result.command
            ));
        }
        ProcessState::Failed { code } => {
            text.push_str(&format!("{} failed to run: {code}\n", result.command));
        }
    }
    text.push_str(&format!(
        "session_id: {}\nprocess_state: {}\n",
        result.session_id,
        result.state.as_str()
    ));
    // 与 codex 的响应头同口径：分块标识 + 实际墙钟时间（秒），模型据此判断
    // 「这次是不是刚好卡在等待窗口边界」，以及把本次输出与后续轮次区分开。
    text.push_str(&format!("chunk_id: {}\n", result.chunk_id));
    text.push_str(&format!(
        "wall_time_seconds: {:.4}\n",
        result.wall_time_ms as f64 / 1_000.0
    ));
    if let Some(code) = result.exit_code {
        text.push_str(&format!("exit_code: {code}\n"));
    }
    text.push_str(&format!(
        "output: bytes [{}, {}){}\n",
        result.output_start,
        result.output_end,
        if result.truncated {
            if result.state.is_terminal() {
                " · output truncated"
            } else {
                " · more output pending"
            }
        } else {
            ""
        }
    ));
    if result.dropped_bytes > 0 {
        text.push_str(&format!(
            "dropped_bytes: {} (earlier output was discarded before it could be read)\n",
            result.dropped_bytes
        ));
    }
    if let Some(input) = &result.input {
        text.push_str(&format!("input: {input}\n"));
    }
    // 可疑的后台任务：把「shell 返回 0 ≠ 后台任务已启动」这件事说给模型，
    // 否则它会直接向用户汇报一个并不存在的后台任务。
    if let Some(warning) = result.background_job_warning() {
        text.push_str(&format!("warning: {warning}\n"));
    }
    if result.state.is_terminal() {
        let output_incomplete = result.truncated
            || result.dropped_bytes > 0
            || result.output_start > 0
            || result.output.contains("lines omitted");
        if let Some(summary) = summarize_shell_verification(
            result.state.as_str(),
            result.exit_code,
            &result.output,
            output_incomplete,
        ) {
            text.push_str(&format!("verification_summary: {summary}\n"));
        }
    }
    if result.output.is_empty() {
        text.push_str("no output\n");
    } else {
        text.push_str("---\n");
        text.push_str(&result.output);
        if !result.output.ends_with('\n') {
            text.push('\n');
        }
    }
    text
}

/// 解析单行 Cargo `test result:` 统计，返回 `(is_ok, passed, failed, ignored)`。
fn parse_test_result_line(line: &str) -> Option<(bool, u64, u64, u64)> {
    let rest = line.strip_prefix("test result:")?.trim();
    let is_ok = rest.starts_with("ok.");
    let is_failed = rest.starts_with("FAILED.");
    if !is_ok && !is_failed {
        return None;
    }
    let parse_metric = |suffix: &str| -> Option<u64> {
        let before = rest.split(suffix).next()?;
        before.split_whitespace().last()?.parse::<u64>().ok()
    };
    let passed = parse_metric(" passed;")?;
    let failed = parse_metric(" failed;").or_else(|| parse_metric(" failed"))?;
    let ignored = parse_metric(" ignored").unwrap_or(0);
    Some((is_ok, passed, failed, ignored))
}

/// 从终态进程输出提取结构化英文验证摘要（不修改真实退出码与进程状态）。
///
/// 区分：超时、中断、取消/停止、未知错误、退出码 0 但含失败套件或 0 个测试命中、编译失败、测试失败与普通非零退出；
/// `truncated = true` 时绝不把尾部截断或增量输出误判为“0 测试命中”或“全部套件通过”。
pub(crate) fn summarize_shell_verification(
    state: &str,
    exit_code: Option<i32>,
    output: &str,
    truncated: bool,
) -> Option<String> {
    if state == "timed_out" {
        return Some(
            "timed out before completion; inspect partial output and re-run with a narrower scope or background: true."
                .to_string(),
        );
    }
    if state == "interrupted" {
        return Some(
            "interrupted before completion; final command/test status is unknown.".to_string(),
        );
    }
    if matches!(state, "stopped" | "cancelled") {
        return Some(
            "stopped/cancelled before completion; final command/test status is unknown."
                .to_string(),
        );
    }
    if state == "failed" && exit_code.is_none() {
        return Some(
            "Exit status unavailable; inspect command output before assuming success.".to_string(),
        );
    }
    if state == "error" && exit_code.is_none() {
        return Some("command failed before producing an exit code.".to_string());
    }

    let test_result_lines: Vec<&str> = output
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("test result:"))
        .collect();
    let parsed_suites: Vec<(bool, u64, u64, u64)> = test_result_lines
        .iter()
        .filter_map(|line| parse_test_result_line(line))
        .collect();

    if exit_code == Some(0) {
        let failed_suites = parsed_suites
            .iter()
            .filter(|(ok, _, failed, _)| !*ok || *failed > 0)
            .count();
        if failed_suites > 0 {
            let total_passed: u64 = parsed_suites.iter().map(|(_, p, _, _)| *p).sum();
            let total_failed: u64 = parsed_suites.iter().map(|(_, _, f, _)| *f).sum();
            return Some(format!(
                "warning: exit code 0, but {failed_suites} test suite(s) reported failures ({total_passed} passed, {total_failed} failed)."
            ));
        }
        if let Some(failed_line) = test_result_lines
            .iter()
            .rev()
            .find(|line| line.contains("FAILED"))
        {
            return Some(format!(
                "warning: exit code 0, but test output reported failures ({failed_line})."
            ));
        }
        if !truncated
            && !parsed_suites.is_empty()
            && parsed_suites
                .iter()
                .all(|(_, passed, failed, ignored)| *passed == 0 && *failed == 0 && *ignored == 0)
        {
            return Some(
                "No tests matched (0 passed; 0 failed despite exit code 0). Check the test filter or target before claiming verification passed."
                    .to_string(),
            );
        }
        // 多测试套件全部通过时给出总计数汇总，避免模型因截断输出再重复跑 `cargo test | grep`。
        if parsed_suites.len() >= 2
            && parsed_suites
                .iter()
                .all(|(ok, _, failed, _)| *ok && *failed == 0)
        {
            let total_passed: u64 = parsed_suites.iter().map(|(_, p, _, _)| *p).sum();
            if total_passed > 0 {
                return if truncated {
                    Some(format!(
                        "observed {} passing test suites in truncated output ({total_passed} passed, 0 failed; earlier output omitted).",
                        parsed_suites.len()
                    ))
                } else {
                    Some(format!(
                        "all {} test suites passed ({total_passed} passed, 0 failed).",
                        parsed_suites.len()
                    ))
                };
            }
        }
        return None;
    }

    let code = exit_code?;

    // 1. 优先识别明确的编译器错误（`error[E...]` / `error: could not compile`）。
    if let Some(compile_err) = output
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("error[E") || line.starts_with("error: could not compile"))
    {
        let clipped: String = compile_err.chars().take(200).collect();
        return Some(format!("compile/command error (exit {code}): {clipped}"));
    }

    // 2. 其次识别测试失败列表（必须排在链接器诊断与泛化 `error:` 之前，避免测试断言打印的链接错误或 Cargo 尾行吞掉失败用例）。
    let failed_tests: Vec<&str> = output
        .lines()
        .map(str::trim)
        .filter_map(|line| {
            let rest = line.strip_prefix("test ")?;
            let name = rest.strip_suffix(" ... FAILED")?;
            Some(name.trim())
        })
        .take(6)
        .collect();
    if !failed_tests.is_empty() {
        let summary_tail = test_result_lines
            .iter()
            .rev()
            .find(|line| line.contains("FAILED"))
            .copied()
            .unwrap_or("test failure");
        return Some(format!(
            "test failure (exit {code}): {} ({summary_tail})",
            failed_tests.join(", ")
        ));
    }
    // 2b. `rtk cargo test` 等压缩输出可能省略 `test <name> ... FAILED`，保留 `test result: FAILED.` 与 `---- <name> stdout ----`。
    if let Some(summary_tail) = test_result_lines
        .iter()
        .rev()
        .find(|line| line.contains("FAILED"))
        .copied()
    {
        let stdout_failed: Vec<&str> = output
            .lines()
            .map(str::trim)
            .filter_map(|line| {
                let rest = line.strip_prefix("---- ")?;
                let name = rest.strip_suffix(" stdout ----")?;
                let trimmed = name.trim();
                (!trimmed.is_empty()).then_some(trimmed)
            })
            .take(6)
            .collect();
        if !stdout_failed.is_empty() {
            return Some(format!(
                "test failure (exit {code}): {} ({summary_tail})",
                stdout_failed.join(", ")
            ));
        }
        return Some(format!("test failure (exit {code}): {summary_tail}"));
    }

    // 2c. 识别链接器错误（macOS `ld:` / `clang: error: linker command failed` / `rust-lld: error:` / `undefined reference to`），
    // 最多保留 2 条关键诊断以同时呈现缺失符号与内层链接器退出码。
    let mut linker_lines: Vec<String> = Vec::new();
    for line in output.lines().map(str::trim) {
        let is_linker_diag = line.starts_with("ld: symbol(s) not found")
            || line.starts_with("clang: error: linker command failed")
            || line.starts_with("rust-lld: error:")
            || line.contains("undefined reference to ");
        if is_linker_diag {
            let clipped: String = line.chars().take(160).collect();
            if !linker_lines.contains(&clipped) {
                linker_lines.push(clipped);
                if linker_lines.len() >= 2 {
                    break;
                }
            }
        }
    }
    if !linker_lines.is_empty() {
        return Some(format!(
            "linker error (exit {code}): {}",
            linker_lines.join(" | ")
        ));
    }

    // 3. 泛化 `error:` 行（排除 Cargo 固定尾行 `error: test failed`）。
    if let Some(err_line) = output
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("error:") && !line.starts_with("error: test failed"))
    {
        let clipped: String = err_line.chars().take(200).collect();
        return Some(format!("compile/command error (exit {code}): {clipped}"));
    }

    // 4. 普通非零退出兜底，明确区分命令失败与静默成功。
    Some(format!("command failed with exit code {code}."))
}

/// Todo 清单结果：已提交的完整快照（模型据此确认替换生效）。
fn format_plan(snapshot: &crate::chat::plan::PlanSnapshot) -> String {
    if snapshot.is_empty() {
        return format!(
            "Todo updated (revision {}): the checklist is now empty\n",
            snapshot.revision
        );
    }
    let mut text = format!(
        "Todo updated (revision {}): {}/{} completed\n",
        snapshot.revision,
        snapshot.completed(),
        snapshot.steps.len()
    );
    for step in &snapshot.steps {
        let marker = match step.status {
            crate::chat::plan::PlanStepStatus::Completed => "[x]",
            crate::chat::plan::PlanStepStatus::InProgress => "[~]",
            crate::chat::plan::PlanStepStatus::Pending => "[ ]",
        };
        text.push_str(&format!("{marker} {}\n", step.step));
    }
    if let Some(explanation) = &snapshot.explanation {
        text.push_str(&format!("note: {explanation}\n"));
    }
    text
}

/// `ask` 的文本表示：与 codex 同构的 `{"answers":{"<id>":{"answers":[...]}}}`，
/// 有备注时附加可选 `note` 与 `overall_note` 字段。
///
/// 只回答案、不回题干：题干在模型的调用参数里，答案才是这次调用的新鲜信息。
fn format_ask(result: &crate::chat::tools::AskResult) -> String {
    let answers = result
        .questions
        .iter()
        .map(|question| {
            let mut entry = serde_json::Map::new();
            entry.insert("answers".to_string(), json!(question.answers));
            if let Some(note) = question
                .note
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                entry.insert("note".to_string(), json!(note));
            }
            (question.id.clone(), Value::Object(entry))
        })
        .collect::<serde_json::Map<_, _>>();
    let mut root = serde_json::Map::new();
    root.insert("answers".to_string(), Value::Object(answers));
    if let Some(overall) = result
        .overall_note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        root.insert("overall_note".to_string(), json!(overall));
    }
    Value::Object(root).to_string()
}

/// `format_read` 的只读输入：把 `read` 结果拆成文本渲染所需字段。
struct ReadReport<'a> {
    path: &'a std::path::Path,
    kind: ReadKind,
    content: &'a str,
    start_line: usize,
    end_line: usize,
    next_offset: Option<usize>,
    total_lines: usize,
    version: Option<&'a str>,
    line_truncated: bool,
    entries_truncated: bool,
    offset_past_eof: Option<usize>,
    large_file_slice: bool,
}

/// `read` 的文本表示：首行给出范围与文件总行数，末行给出截断续读信息。
///
/// 文件读取额外给出 `file_version`：修改该文件时必须把它作为 `read_version`
/// 参数交给 `edit`/`write`，否则写入会被拒绝。
fn format_read(report: ReadReport<'_>) -> String {
    let ReadReport {
        path,
        kind,
        content,
        start_line,
        end_line,
        next_offset,
        total_lines,
        version,
        line_truncated,
        entries_truncated,
        offset_past_eof,
        large_file_slice,
    } = report;

    let mut text = String::new();
    match kind {
        ReadKind::Image => {
            text.push_str(content);
            if !content.ends_with('\n') {
                text.push('\n');
            }
            return text;
        }
        ReadKind::Directory => {
            if let Some(requested) = offset_past_eof {
                text.push_str(&format!(
                    "Listed directory {}: requested offset {requested} exceeds directory size ({total_lines} total entries). Call read with offset <= {} (or omit offset).\n",
                    path.display(),
                    total_lines.max(1),
                ));
                return text;
            }
            text.push_str(&format!(
                "Listed {} entries in directory {}\n",
                total_lines,
                path.display()
            ));
            let mut cuts = Vec::new();
            if let Some(next) = next_offset {
                let remaining = total_lines.saturating_sub(end_line);
                let unit = if remaining == 1 { "entry" } else { "entries" };
                cuts.push(format!(
                    "{remaining} more {unit} available with offset={next}"
                ));
            }
            if entries_truncated {
                cuts.push(format!(
                    "listing stopped at the {total_lines}-entry collection cap; more entries may exist"
                ));
            }
            push_truncation(&mut text, cuts);
        }
        ReadKind::File => {
            if let Some(requested) = offset_past_eof {
                if total_lines == 0 {
                    text.push_str(&format!(
                        "Read {} (empty file; requested offset {requested} exceeds 0 lines)\n",
                        path.display()
                    ));
                } else {
                    text.push_str(&format!(
                        "Read {}: requested offset {requested} exceeds end of file ({total_lines} total lines). Call read with offset <= {total_lines} (or omit offset).\n",
                        path.display()
                    ));
                }
                if let Some(version) = version {
                    text.push_str(&format!(
                        "file_version: {version} (optional read_version; session tracks read/written files automatically)\n"
                    ));
                }
                return text;
            }
            if start_line == 0 {
                text.push_str(&format!("Read {} (empty file)\n", path.display()));
                if let Some(version) = version {
                    text.push_str(&format!("file_version: {version}\n"));
                }
                return text;
            }
            if large_file_slice {
                text.push_str(&format!(
                    "Read {} lines {}-{} (streaming slice of large file; total line count omitted)\n",
                    path.display(),
                    start_line,
                    end_line,
                ));
            } else {
                text.push_str(&format!(
                    "Read {} lines {}-{} of {} total lines\n",
                    path.display(),
                    start_line,
                    end_line,
                    total_lines
                ));
            }
            if let Some(version) = version {
                text.push_str(&format!(
                    "file_version: {version} (optional read_version; session tracks read/written files automatically)\n"
                ));
            }
            let mut cuts = Vec::new();
            if let Some(next) = next_offset {
                if large_file_slice {
                    cuts.push(format!("more lines available with offset={next}"));
                } else {
                    let remaining = total_lines.saturating_sub(end_line);
                    let unit = if remaining == 1 { "line" } else { "lines" };
                    cuts.push(format!(
                        "{remaining} more {unit} available with offset={next}"
                    ));
                }
            }
            if line_truncated {
                cuts.push(format!(
                    "line(s) longer than {MAX_READ_LINE_CHARS} characters were clipped; \
                     the clipped tail cannot be recovered with offset"
                ));
            }
            push_truncation(&mut text, cuts);
        }
    }
    text.push_str("---\n");
    text.push_str(content);
    if !content.ends_with('\n') && !content.is_empty() {
        text.push('\n');
    }
    if let Some(next) = next_offset {
        text.push_str(&format!(
            "next_offset: {next} (call read again with this offset to continue)\n"
        ));
    }
    text
}

/// 把多个截断原因合并成一行 `truncated: true (...)`；空列表不输出。
fn push_truncation(text: &mut String, cuts: Vec<String>) {
    if !cuts.is_empty() {
        text.push_str(&format!("truncated: true ({})\n", cuts.join("; ")));
    }
}

/// `search` 的文本表示：每行 `path:line: text`，行截断在末尾显式标注。
fn format_glob(
    root: &std::path::Path,
    pattern: &str,
    paths: &[std::path::PathBuf],
    total_matched: usize,
    truncated: bool,
    files_scanned: usize,
) -> String {
    let mut text = if paths.is_empty() {
        format!(
            "No files matched `{pattern}` under {} (scanned {files_scanned} file(s))\n",
            root.display()
        )
    } else {
        format!(
            "Found {} file(s) matching `{pattern}` under {} (showing {}):\n",
            total_matched,
            root.display(),
            paths.len()
        )
    };
    for p in paths {
        text.push_str(&format!("{}\n", p.display()));
    }
    if truncated {
        text.push_str("[results truncated; narrow `pattern` or `path`, or increase `limit`]\n");
    }
    text
}

fn format_search(matches: &[SearchMatch], truncated: bool, files_scanned: usize) -> String {
    let mut text = String::new();
    text.push_str(&format!(
        "Found {} match(es) in {files_scanned} file(s)\n",
        matches.len()
    ));
    if truncated {
        text.push_str("truncated: true (result/limit/time or file cap reached)\n");
    }
    for hit in matches {
        text.push_str(&format!(
            "{}:{}: {}\n",
            hit.path.display(),
            hit.line,
            hit.text
        ));
    }
    if matches.is_empty() && !truncated {
        text.push_str("no matches\n");
    }
    text
}

/// `edit` 的文本表示：逐文件列出动作与增删行数，必要时附跳过空项与外部变更告警。
fn format_edit(changes: &[FileChange], partial: bool, skipped_noops: &[usize]) -> String {
    let mut text = String::new();
    text.push_str(&format!("Applied patch to {} file(s)\n", changes.len()));
    if partial {
        text.push_str("partial: true (some hunks produced no content change)\n");
    }
    if !skipped_noops.is_empty() {
        let items: Vec<String> = skipped_noops.iter().map(|i| format!("#{i}")).collect();
        text.push_str(&format!(
            "Note: skipped no-op edit item(s): {}\n",
            items.join(", ")
        ));
    }
    for change in changes {
        text.push_str(&format!("{}\n", describe_change(change)));
        if change.external_change_warning {
            text.push_str(&format!(
                "Warning: {} was modified externally since your last read; the edit still matched unambiguously and was applied. Re-read if surrounding code matters.\n",
                change.path.display()
            ));
        }
    }
    text
}

/// 失败表示：错误码 + 说明 +（多文件补丁时）已提交变更。
fn format_failure(
    code: super::types::ToolErrorCode,
    message: &str,
    changes: &[FileChange],
) -> String {
    let mut text = format!("Tool failed [{}]: {message}\n", code.as_str());
    if changes.is_empty() {
        text.push_str("no files were changed\n");
        return text;
    }
    text.push_str(&format!(
        "partially applied: {} file(s) were already changed on disk (this is not a rollback)\n",
        changes.len()
    ));
    for change in changes {
        text.push_str(&format!("{}\n", describe_change(change)));
    }
    text
}

/// 单个变更的单行描述（供模型与失败结果复用）。
fn describe_change(change: &FileChange) -> String {
    match &change.kind {
        FileChangeKind::Added => format!(
            "added {} (+{} -{})",
            change.path.display(),
            change.added,
            change.removed
        ),
        FileChangeKind::Updated => format!(
            "updated {} (+{} -{})",
            change.path.display(),
            change.added,
            change.removed
        ),
        FileChangeKind::Deleted => {
            format!("deleted {} (-{})", change.path.display(), change.removed)
        }
        FileChangeKind::Moved { to } => format!(
            "moved {} -> {} (+{} -{})",
            change.path.display(),
            to.display(),
            change.added,
            change.removed
        ),
    }
}

/// 结构化结果的 UI 摘要：只有路径/范围/计数，**不含**内容。
pub fn to_summary(result: &ToolExecutionResult) -> ToolSummary {
    match result {
        ToolExecutionResult::Read {
            path,
            kind,
            image: _,
            start_line,
            end_line,
            truncated,
            total_lines,
            ..
        } => {
            // 文件读取才有闭区间与「实际读到的行数」；目录读取的 start/end 是条目序号。
            let file_range =
                (*kind == ReadKind::File && *start_line > 0).then_some((*start_line, *end_line));
            ToolSummary {
                path: Some(path.display().to_string()),
                range: file_range,
                read_lines: file_range
                    .map(|(start, end)| end.saturating_sub(start).saturating_add(1)),
                // 目录条目数**不是搜索命中数**：`matches` 只属于 `search`。
                matches: None,
                read_kind: Some(*kind),
                total_lines: (*kind != ReadKind::Image).then_some(*total_lines),
                truncated: *truncated,
                ..ToolSummary::default()
            }
        }
        ToolExecutionResult::Search {
            matches, truncated, ..
        } => ToolSummary {
            matches: Some(matches.len()),
            truncated: *truncated,
            ..ToolSummary::default()
        },
        ToolExecutionResult::Glob {
            paths, truncated, ..
        } => ToolSummary {
            matches: Some(paths.len()),
            truncated: *truncated,
            ..ToolSummary::default()
        },
        ToolExecutionResult::Edit {
            changes, partial, ..
        } => {
            let path = single_path(changes);
            let (added, removed) = sum_counts(changes);
            let counts_known = changes
                .iter()
                .all(|change| change.diff.as_ref().is_none_or(FileDiff::counts_known));
            ToolSummary {
                path,
                added: counts_known.then_some(added),
                removed: counts_known.then_some(removed),
                counts_known,
                partial: *partial,
                ..ToolSummary::default()
            }
        }
        ToolExecutionResult::Write {
            path,
            added,
            removed,
            diff,
            ..
        } => {
            let counts_known = diff.as_ref().is_none_or(FileDiff::counts_known);
            ToolSummary {
                path: Some(path.display().to_string()),
                added: counts_known.then_some(*added),
                removed: counts_known.then_some(*removed),
                counts_known,
                ..ToolSummary::default()
            }
        }
        ToolExecutionResult::Failed {
            code: _code,
            message: _message,
            changes,
        } => {
            let path = single_path(changes);
            let (added, removed) = sum_counts(changes);
            let counts_known = changes
                .iter()
                .all(|change| change.diff.as_ref().is_none_or(FileDiff::counts_known));
            ToolSummary {
                path,
                added: (counts_known && !changes.is_empty()).then_some(added),
                removed: (counts_known && !changes.is_empty()).then_some(removed),
                ..ToolSummary::default()
            }
        }
        // 进程工具与计划工具的展示数据走各自的类型化视图（`ProcessView` / `PlanSnapshotView`），
        // 不塞进文件摘要里：摘要只描述“哪个文件、多少行”，进程/计划没有这个形状。
        ToolExecutionResult::Process(_)
        | ToolExecutionResult::Plan(_)
        | ToolExecutionResult::Ask(_)
        | ToolExecutionResult::AskAsyncAccepted { .. }
        | ToolExecutionResult::WorkMode { .. }
        | ToolExecutionResult::Subagent(_) => ToolSummary::default(),
        ToolExecutionResult::InspectCommand(res) => ToolSummary {
            path: Some(format!("{} {}", res.program.as_str(), res.args.join(" "))),
            truncated: res.truncated,
            ..ToolSummary::default()
        },
        ToolExecutionResult::Hybrid(outcome) => ToolSummary {
            path: Some(outcome.summary()),
            ..ToolSummary::default()
        },
        ToolExecutionResult::Mcp(result) => ToolSummary {
            path: Some(format!("{} · {}", result.server, result.tool)),
            truncated: result.truncated,
            ..ToolSummary::default()
        },
        // 联网搜索：摘要只带查询条数，正文不进摘要。查询词不放 `path`：
        // `path` 会被 `ToolCallView::relativize_paths` 当作文件路径改写。
        ToolExecutionResult::WebSearch(result) => ToolSummary {
            path: None,
            matches: Some(result.queries.len()),
            truncated: result.truncated,
            ..ToolSummary::default()
        },
        ToolExecutionResult::CurrentTime { current_time } => ToolSummary {
            path: Some(current_time.clone()),
            ..ToolSummary::default()
        },
        ToolExecutionResult::ChangeDirectory { to, .. } => ToolSummary {
            path: Some(to.display().to_string()),
            ..ToolSummary::default()
        },
    }
}

/// 变更列表里唯一涉及的文件路径（多文件补丁时为 None，交由 UI 显示计数）。
fn single_path(changes: &[FileChange]) -> Option<String> {
    match changes {
        [single] => Some(single.path.display().to_string()),
        _ => None,
    }
}

/// 累计增删行数。
fn sum_counts(changes: &[FileChange]) -> (usize, usize) {
    changes
        .iter()
        .fold((0usize, 0usize), |(added, removed), change| {
            (
                added.saturating_add(change.added),
                removed.saturating_add(change.removed),
            )
        })
}

/// 规范化结果 JSON（供 DB `result_json` 落库）。
///
/// 超 [`MAX_TOOL_RESULT_BYTES`] 时把正文替换为截断内容并显式置 `truncated: true`。
/// 失败结果也返回 JSON（含错误码与已提交变更），便于回放与 UI 摘要。
pub fn to_result_json(result: &ToolExecutionResult) -> Option<String> {
    let value = match result {
        ToolExecutionResult::Read {
            path,
            kind,
            content,
            image,
            start_line,
            end_line,
            next_offset,
            truncated,
            line_truncated,
            entries_truncated,
            total_lines,
            version,
            offset_past_eof,
            large_file_slice,
            skill,
        } => {
            let mut object = json!({
                "tool": "read",
                "path": path.display().to_string(),
                "kind": match kind {
                    ReadKind::File => "file",
                    ReadKind::Directory => "directory",
                    ReadKind::Image => "image",
                },
                "content": content,
                "start_line": start_line,
                "end_line": end_line,
                "next_offset": next_offset,
                "truncated": truncated,
                "line_truncated": line_truncated,
                "entries_truncated": entries_truncated,
                "total_lines": total_lines,
                "file_version": version,
                "image": image,
                "offset_past_eof": offset_past_eof,
                "large_file_slice": large_file_slice,
            });
            if let Some(meta) = skill
                && let Some(map) = object.as_object_mut()
                && let Ok(skill_value) = serde_json::to_value(meta)
            {
                map.insert("skill".into(), skill_value);
            }
            object
        }
        ToolExecutionResult::Search {
            matches,
            truncated,
            files_scanned,
        } => json!({
            "tool": "search",
            "matches": matches
                .iter()
                .map(|hit| json!({
                    "path": hit.path.display().to_string(),
                    "line": hit.line,
                    "text": hit.text,
                    "line_truncated": hit.line_truncated,
                }))
                .collect::<Vec<_>>(),
            "truncated": truncated,
            "files_scanned": files_scanned,
        }),
        ToolExecutionResult::Glob {
            root,
            pattern,
            paths,
            total_matched,
            truncated,
            files_scanned,
        } => json!({
            "tool": "glob",
            "root": root.display().to_string(),
            "pattern": pattern,
            "paths": paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            "total_matched": total_matched,
            "truncated": truncated,
            "files_scanned": files_scanned,
        }),
        ToolExecutionResult::Edit {
            changes, partial, ..
        } => file::edit_json(changes, *partial),
        ToolExecutionResult::Write {
            path,
            created,
            added,
            removed,
            diff,
        } => file::write_json(path, *created, *added, *removed, diff.as_ref()),
        ToolExecutionResult::Failed {
            code,
            message,
            changes,
        } => file::failure_json(*code, message, changes),
        ToolExecutionResult::Process(result) => result.to_json(),
        ToolExecutionResult::Plan(snapshot) => snapshot.to_json(),
        ToolExecutionResult::Subagent(outcome) => outcome.to_json(),
        ToolExecutionResult::Hybrid(outcome) => outcome.to_json(),
        ToolExecutionResult::CurrentTime { current_time } => json!({
            "tool": "curr_time",
            "current_time": current_time,
        }),
        ToolExecutionResult::WorkMode {
            action,
            summary,
            detail,
        } => match detail {
            crate::chat::work_mode::WorkModeToolDetail::EnterPlan { reason, bound_docs } => {
                let mut object = json!({
                    "tool": action,
                    "summary": summary,
                    "bound_docs": bound_docs,
                });
                if let Some(reason) = reason.as_deref().filter(|text| !text.trim().is_empty())
                    && let Some(map) = object.as_object_mut()
                {
                    map.insert("reason".into(), Value::String(reason.to_string()));
                }
                object
            }
            crate::chat::work_mode::WorkModeToolDetail::RequestBuild {
                title,
                files,
                proposal,
                content_version,
            } => {
                let mut object = json!({
                    "tool": action,
                    "summary": summary,
                    "title": title,
                    "files": files,
                });
                if let Some(map) = object.as_object_mut() {
                    if let Some(proposal) =
                        proposal.as_deref().filter(|text| !text.trim().is_empty())
                    {
                        map.insert("proposal".into(), Value::String(proposal.to_string()));
                    }
                    if let Some(ver) = content_version
                        .as_deref()
                        .filter(|text| !text.trim().is_empty())
                    {
                        map.insert("content_version".into(), Value::String(ver.to_string()));
                    }
                }
                object
            }
            crate::chat::work_mode::WorkModeToolDetail::Notice => json!({
                "tool": action,
                "summary": summary,
            }),
        },
        ToolExecutionResult::InspectCommand(res) => json!({
            "tool": super::inspect_command::INSPECT_COMMAND_TOOL,
            "program": res.program.as_str(),
            "args": res.args,
            "exit_code": res.exit_code,
            "truncated": res.truncated,
            "duration_ms": res.duration_ms,
        }),
        ToolExecutionResult::ChangeDirectory {
            from,
            to,
            changed,
            reason,
        } => {
            let mut object = json!({
                "tool": "change_directory",
                "from": from.display().to_string(),
                "to": to.display().to_string(),
                "changed": changed,
            });
            if let Some(reason) = reason.as_deref().filter(|text| !text.is_empty())
                && let Some(map) = object.as_object_mut()
            {
                map.insert("reason".into(), Value::String(reason.to_string()));
            }
            object
        }
        ToolExecutionResult::Mcp(result) => json!({
            "kind": "mcp",
            "server": result.server,
            "tool": result.tool,
            "text": result.text,
            "truncated": result.truncated,
            "duration_ms": result.duration_ms,
            "images": result.images.iter().map(|image| json!({
                "path": image.path.display().to_string(),
                "mime": image.mime,
                "width": image.width,
                "height": image.height,
            })).collect::<Vec<_>>(),
            "images_omitted": result.images_omitted,
        }),
        ToolExecutionResult::Ask(result) => {
            let questions = result
                .questions
                .iter()
                .map(|question| {
                    let mut entry = serde_json::Map::new();
                    entry.insert("id".to_string(), json!(question.id));
                    entry.insert("header".to_string(), json!(question.header));
                    entry.insert("question".to_string(), json!(question.question));
                    entry.insert("answers".to_string(), json!(question.answers));
                    if let Some(note) = question
                        .note
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        entry.insert("note".to_string(), json!(note));
                    }
                    Value::Object(entry)
                })
                .collect::<Vec<_>>();
            let mut root = serde_json::Map::new();
            root.insert("tool".to_string(), json!("ask"));
            root.insert("questions".to_string(), Value::Array(questions));
            if let Some(overall) = result
                .overall_note
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                root.insert("overall_note".to_string(), json!(overall));
            }
            Value::Object(root)
        }
        ToolExecutionResult::AskAsyncAccepted { call_id, questions } => json!({
            "tool": "ask_async",
            "accepted": true,
            "call_id": call_id,
            "questions": questions
                .iter()
                .map(|question| json!({
                    "id": question.id,
                    "header": question.header,
                    "question": question.question,
                    "multi_select": question.multi_select,
                    "answers": [],
                }))
                .collect::<Vec<_>>(),
        }),
        ToolExecutionResult::WebSearch(result) => json!({
            "tool": "web_search",
            "queries": result.queries,
            "num_results": result.num_results,
            "search_type": result.search_type.as_str(),
            "provider": result.provider_label(),
            "text": result.text,
            "truncated": result.truncated,
            "duration_ms": result.duration_ms,
        }),
    };
    let text = serde_json::to_string(&value).ok()?;
    if text.len() <= MAX_TOOL_RESULT_BYTES {
        return Some(text);
    }
    shrink_json_text(value)
}

/// 结果 JSON 超限：把 `content` / `text` 段落截断并显式标记 `truncated: true`。
///
/// 只截断承载正文的字段；结构、路径与计数保留，保证回放仍可判断发生了什么。
fn shrink_json_text(mut value: Value) -> Option<String> {
    // 文件工具：先按最终 JSON 字节裁差异正文与文件摘要前缀（含 omitted_files），
    // 不能因为 UI 差异过大把原本成功的文件操作变成落库失败。
    if value
        .get("tool")
        .and_then(Value::as_str)
        .is_some_and(|tool| {
            matches!(tool, "edit" | "apply_patch" | "write" | "error")
                && value.get("changes").is_some()
                || tool == "write"
        })
    {
        return file::shrink(value, MAX_TOOL_RESULT_BYTES);
    }
    let budget = MAX_TOOL_RESULT_BYTES / 2;
    if let Value::Object(object) = &mut value {
        if let Some(Value::String(content)) = object.get_mut("content") {
            *content = truncate_chars(content, budget);
        }
        // 进程结果：正文在 `output` 字段，同样只截断正文、保留区间与状态。
        if let Some(Value::String(output)) = object.get_mut("output") {
            *output = truncate_chars(output, budget);
        }
        // 联网搜索：正文在 `text` 字段，保留查询与提供商元数据。
        if let Some(Value::String(text)) = object.get_mut("text") {
            *text = truncate_chars(text, budget);
        }
        if let Some(Value::Array(matches)) = object.get_mut("matches") {
            let mut used = 0usize;
            let mut kept: Vec<Value> = Vec::new();
            for entry in matches.iter() {
                let size = serde_json::to_string(entry)
                    .map(|text| text.len())
                    .unwrap_or(0);
                if used + size > budget {
                    break;
                }
                used += size;
                kept.push(entry.clone());
            }
            *matches = kept;
        }
        object.insert("truncated".into(), Value::Bool(true));
    }
    let text = serde_json::to_string(&value).ok()?;
    if text.len() <= MAX_TOOL_RESULT_BYTES {
        Some(text)
    } else {
        // 极端情况（大量命中条目）：退化为只留结构与标志的 JSON。
        serde_json::to_string(&json!({
            "truncated": true,
            "note": "result exceeded the storage limit and was reduced to metadata",
        }))
        .ok()
    }
}

/// 按字符截断到 `budget` 字节以内（不切断 UTF-8）。
fn truncate_chars(text: &str, budget: usize) -> String {
    if text.len() <= budget {
        return text.to_string();
    }
    let mut end = budget.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut truncated = text[..end].to_string();
    truncated.push_str("\n…[truncated]");
    truncated
}

#[cfg(test)]
mod tests;

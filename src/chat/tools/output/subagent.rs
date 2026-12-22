//! 子 agent 控制工具的结果文本格式化（模型可见，英文）。

/// 子 agent 控制工具的结果文本（模型可见，英文）。
///
/// 报告正文只在本次领取到时出现一次；`wait_agent` 超时不是错误。
pub(super) fn format_subagent(outcome: &crate::chat::agent::SubagentOutcome) -> String {
    use crate::chat::agent::SubagentOutcome;
    match outcome {
        SubagentOutcome::Spawned {
            agent_id,
            nickname,
            agent_path,
            role,
            title,
            model,
            reasoning_effort,
            fork_context,
            fork_turns,
            max_tokens,
        } => {
            let nick_part = nickname
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|n| format!(" (nickname `{n}`, role `{}`)", role.as_str()))
                .unwrap_or_else(|| format!(" ({})", role.as_str()));
            let path_part = agent_path
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|path| format!(" at `{path}`"))
                .unwrap_or_default();
            let mut extras = Vec::new();
            if let Some(m) = model.as_deref().filter(|s| !s.is_empty()) {
                extras.push(format!("model={m}"));
            }
            if let Some(e) = reasoning_effort.as_deref().filter(|s| !s.is_empty()) {
                extras.push(format!("reasoning_effort={e}"));
            }
            if let Some(turns) = fork_turns {
                extras.push(format!("fork_turns={turns}"));
            } else if *fork_context {
                extras.push("fork_context=true".to_string());
            }
            if let Some(tokens) = max_tokens {
                extras.push(format!("max_tokens={tokens}"));
            }
            let extra_str = if extras.is_empty() {
                String::new()
            } else {
                format!(" [{}]", extras.join(", "))
            };
            format!(
                "Spawned subagent `{agent_id}`{nick_part}{path_part} titled `{title}`{extra_str}. It runs in the background: \
                 you can run non-overlapping local reads/searches or other independent work in parallel, or briefly inform the user \
                 and end your response to pause (batch results arrive automatically via `<background-result kind=\"subagent\">` \
                 at the next step boundary or once you end your turn).\n"
            )
        }
        SubagentOutcome::InputAccepted {
            submission_id,
            agent_id,
            status,
            queued_count,
            interrupt,
            trigger_turn,
        } => format!(
            "Accepted input `{submission_id}` for subagent `{agent_id}` \
             (status={status}, queued_count={queued_count}, interrupt={interrupt}, trigger_turn={trigger_turn}).\n"
        ),
        SubagentOutcome::Interrupted {
            agent_id,
            nickname,
            previous_status,
            queued_count,
        } => {
            let nick_part = nickname
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|n| format!(" (`{n}`)"))
                .unwrap_or_default();
            format!(
                "Interrupted subagent `{agent_id}`{nick_part} (was {previous_status}, queued_count={queued_count}). \
                 It remains active in `idle` state; queued inputs are paused until you call `send_input` or `resume_agent`.\n"
            )
        }
        SubagentOutcome::Resumed {
            agent_id,
            status,
            queued_count,
        } => format!(
            "Resumed subagent `{agent_id}` (status={status}, queued_count={queued_count}).\n"
        ),
        SubagentOutcome::Waited {
            timed_out, agents, ..
        } => {
            let mut text = format!("timed_out: {timed_out}\n");
            // 用户停止是终态而不是“继续等”：明确告诉模型别再对同一目标发起等待。
            let stopped = agents.iter().filter(|agent| agent.stopped_by_user).count();
            if stopped > 0 {
                text.push_str(&format!(
                    "note: {stopped} agent(s) were stopped by the user and produced no report. \
                     Continue without them; do not wait for them again.\n"
                ));
            }
            let failed_count = agents
                .iter()
                .filter(|agent| agent.status == "failed")
                .count();
            let running_count = agents
                .iter()
                .filter(|agent| agent.status == "running")
                .count();
            if failed_count > 0 && running_count > 0 {
                text.push_str(&format!(
                    "note: Wait returned early because {failed_count} target(s) failed while {running_count} target(s) are still running. \
                     Inspect the failed report(s) and retry via `resume_agent`/`send_input` or `spawn_agent`, \
                     then pause or call `wait_agent` for the remaining running targets.\n"
                ));
            } else if *timed_out && running_count > 0 {
                text.push_str(&format!(
                    "note: Wait timed out with {running_count} target(s) still running. \
                     Continue independent work, end your response to pause and wait for automatic wakeup, \
                     or call `wait_agent` again.\n"
                ));
            }
            for agent in agents {
                let nick_part = agent
                    .nickname
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|n| format!(" nickname={n}"))
                    .unwrap_or_default();
                let path_part = agent
                    .agent_path
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|path| format!(" agent_path={path}"))
                    .unwrap_or_default();
                let progress_part = agent
                    .progress
                    .as_ref()
                    .map(|p| {
                        let secs = p.elapsed_ms.max(0) / 1000;
                        match p.last_tool.as_deref().filter(|s| !s.is_empty()) {
                            Some(tool) => format!(
                                " progress=({} tool steps, last: {}, {}s elapsed)",
                                p.tool_steps, tool, secs
                            ),
                            None => format!(
                                " progress=({} tool steps, {}s elapsed)",
                                p.tool_steps, secs
                            ),
                        }
                    })
                    .unwrap_or_default();
                text.push_str(&format!(
                    "- agent_id={}{}{} role={} status={}{}{}\n",
                    agent.agent_id,
                    nick_part,
                    path_part,
                    agent.role.as_str(),
                    agent.status,
                    if agent.stopped_by_user {
                        " stopped_by_user=true"
                    } else {
                        ""
                    },
                    progress_part,
                ));
                if let Some(report) = &agent.report {
                    text.push_str("report:\n");
                    text.push_str(report);
                    if !report.ends_with('\n') {
                        text.push('\n');
                    }
                }
            }
            text
        }
        SubagentOutcome::Closed {
            agent_id,
            previous_status,
        } => {
            if matches!(previous_status.as_str(), "running" | "idle") {
                format!(
                    "Closed subagent `{agent_id}` (was {previous_status}). It produced no report.\n"
                )
            } else {
                format!(
                    "Subagent `{agent_id}` was already {previous_status}; no active work to close.\n"
                )
            }
        }
        SubagentOutcome::Listed { agents } => {
            if agents.is_empty() {
                return "agents: (none)\n".to_string();
            }
            let mut text = format!("agents: {}\n", agents.len());
            for agent in agents {
                let nick_part = agent
                    .nickname
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|n| format!(" nickname={n}"))
                    .unwrap_or_default();
                let path_part = agent
                    .agent_path
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|path| format!(" agent_path={path}"))
                    .unwrap_or_default();
                let stopped_part = if agent.stopped_by_user {
                    " stopped_by_user=true"
                } else {
                    ""
                };
                text.push_str(&format!(
                    "- agent_id={}{}{} role={} status={} queued_count={} title={:?}{}\n",
                    agent.agent_id,
                    nick_part,
                    path_part,
                    agent.role.as_str(),
                    agent.status,
                    agent.queued_count,
                    agent.title,
                    stopped_part
                ));
                // 只有 `include_private=true` 才会带上私聊转录；默认列表没有该字段。
                if let Some(tail) = agent.private_tail.as_deref() {
                    text.push_str("private_tail:\n");
                    text.push_str(tail);
                    if !tail.ends_with('\n') {
                        text.push('\n');
                    }
                }
            }
            text
        }
        SubagentOutcome::ListedUnchanged { summary } => format!("{summary}\n"),
        SubagentOutcome::InputCancelled {
            submission_id,
            agent_id,
            status,
            queued_count,
        } => format!(
            "submission_id={submission_id} agent_id={agent_id} status={status} queued_count={queued_count}\n"
        ),
    }
}

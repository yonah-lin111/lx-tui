//! lx 页 `/` 命令面板：条目、视图、几何与命中（`/` 命令 / `/model` 两级 / `/resume` / 分组 `/agent`）。
//!
//! 与 `@` 提及面板同款几何：与输入框等宽、底边紧贴输入框上沿、条目区滚动、
//! 顶边标题 + 底边快捷键提示、右端来源标签；`/model`、`/resume`、`/agent` 无候选时显示
//! 空态占位。

use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::state::Lx;
use crate::app::state::SlashPanel;
use crate::ui::widgets::command_panel::{
    self, CommandItem, CommandPanelView, PanelContextLine, PanelLayout, PanelPlacement,
};
use crate::ui::{style, text};

use super::mention;
use super::slash_model::{self, GroupedPanelModel};

/// 非分组 `/` 命令面板条目测试辅助（与 `render` 同源）；面板在但无候选时给一行空态占位。
///
/// 返回的 `CommandItem` 只借用 `panel` 与切片参数（含 `&'static str` 占位），
/// 无自有字符串；相对时间由调用方预先算好并以切片传入，避免在条目里持有临时值。
/// 仅用于非分组面板测试；分组面板（`/model` Recent 分组与 `/agent`）会动态构造
/// `GroupedPanelModel`，单测请改用 `rendered_labels` 或 `layout` / `render`。
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn items<'a>(
    panel: &'a crate::app::state::SlashPanel,
    time_labels: &'a [String],
    extra_tags: &'a [String],
) -> Vec<CommandItem<'a>> {
    items_with_extra(
        panel,
        crate::app::state::LxEntry::Native,
        time_labels,
        extra_tags,
        &[],
        &[],
        None,
    )
}

/// 测试辅助：按与 `render` 完全同源的分组模型产出当前面板所有可见行标签（含分组头）。
#[cfg(test)]
pub(super) fn rendered_labels(panel: &crate::app::state::SlashPanel) -> Vec<String> {
    if let SlashPanel::Move(move_panel) = panel {
        return super::slash_move::rendered_labels(move_panel);
    }
    let time_labels = history_time_labels(panel);
    let dummy = Rect::new(0, 0, 80, 24);
    let (extra_labels, extra_previews, extra_tags, grouped_model) =
        panel_extras(panel, crate::app::state::LxEntry::Native, dummy, dummy);
    items_with_extra(
        panel,
        crate::app::state::LxEntry::Native,
        &time_labels,
        &extra_tags,
        &extra_labels,
        &extra_previews,
        grouped_model.as_ref(),
    )
    .into_iter()
    .map(|item| match item {
        CommandItem::Inline { label, .. }
        | CommandItem::McpRow { label, .. }
        | CommandItem::Stacked { label, .. }
        | CommandItem::ModelRow { label, .. } => label.to_string(),
        CommandItem::TreeRow { line1, .. } => line1.to_string(),
        CommandItem::SessionRow { label, .. } => label.to_string(),
    })
    .collect()
}

fn items_with_extra<'a>(
    panel: &'a crate::app::state::SlashPanel,
    entry: crate::app::state::LxEntry,
    time_labels: &'a [String],
    extra_tags: &'a [String],
    extra_labels: &'a [String],
    extra_previews: &'a [String],
    grouped_model: Option<&'a GroupedPanelModel>,
) -> Vec<CommandItem<'a>> {
    match panel {
        SlashPanel::Commands { items, .. } => items
            .iter()
            .map(|entry| match entry {
                crate::app::state::SlashEntry::Command(command) => CommandItem::Inline {
                    label: command.text(),
                    preview: command.description(),
                    tag: command.tag(),
                },
                crate::app::state::SlashEntry::Detail(command) => CommandItem::Inline {
                    label: command.text(),
                    preview: command.description(),
                    tag: text::SLASH_TAG_BUILTIN,
                },
            })
            .collect(),
        SlashPanel::Model(picker) => slash_model::model_items(
            picker,
            grouped_model,
            matches!(
                entry,
                crate::app::state::LxEntry::Native | crate::app::state::LxEntry::Hybrid
            ),
        ),
        SlashPanel::Permission(picker) => {
            if picker.is_filter_empty() {
                return vec![CommandItem::Inline {
                    label: text::LX_SLASH_NO_MATCHES,
                    preview: "",
                    tag: "",
                }];
            }
            let all = crate::app::state::lx::slash::permission_candidates();
            picker
                .filtered
                .iter()
                .filter_map(|index| all.get(*index))
                .map(|(mode, label, description)| CommandItem::Inline {
                    label,
                    preview: description,
                    tag: if *mode == picker.global {
                        text::SLASH_TAG_DEFAULT
                    } else {
                        ""
                    },
                })
                .collect()
        }
        SlashPanel::BuildReview(panel) => panel
            .options
            .iter()
            .map(|opt| CommandItem::Inline {
                label: opt.label.as_str(),
                preview: opt.preview.as_str(),
                tag: "",
            })
            .collect(),
        SlashPanel::Review(panel) => match &panel.stage {
            crate::app::state::lx::slash_review::ReviewPanelStage::Presets => {
                crate::app::state::lx::slash_review::ReviewPreset::ALL
                    .iter()
                    .map(|preset| match preset {
                        crate::app::state::lx::slash_review::ReviewPreset::Uncommitted => {
                            CommandItem::Inline {
                                label: text::chat::LX_REVIEW_PRESET_UNCOMMITTED,
                                preview: text::chat::LX_REVIEW_PRESET_UNCOMMITTED_DESC,
                                tag: "",
                            }
                        }
                        crate::app::state::lx::slash_review::ReviewPreset::BaseBranch => {
                            CommandItem::Inline {
                                label: text::chat::LX_REVIEW_PRESET_BASE_BRANCH,
                                preview: text::chat::LX_REVIEW_PRESET_BASE_BRANCH_DESC,
                                tag: panel.default_base_branch.as_deref().unwrap_or(""),
                            }
                        }
                        crate::app::state::lx::slash_review::ReviewPreset::Commit => {
                            CommandItem::Inline {
                                label: text::chat::LX_REVIEW_PRESET_COMMIT,
                                preview: text::chat::LX_REVIEW_PRESET_COMMIT_DESC,
                                tag: "",
                            }
                        }
                        crate::app::state::lx::slash_review::ReviewPreset::Custom => {
                            CommandItem::Inline {
                                label: text::chat::LX_REVIEW_PRESET_CUSTOM,
                                preview: text::chat::LX_REVIEW_PRESET_CUSTOM_DESC,
                                tag: "",
                            }
                        }
                    })
                    .collect()
            }
            crate::app::state::lx::slash_review::ReviewPanelStage::PickBaseBranch { branches } => {
                branches
                    .iter()
                    .map(|branch| CommandItem::Inline {
                        label: branch.as_str(),
                        preview: "",
                        tag: if panel.default_base_branch.as_deref() == Some(branch.as_str()) {
                            "default"
                        } else {
                            ""
                        },
                    })
                    .collect()
            }
            crate::app::state::lx::slash_review::ReviewPanelStage::PickCommit { commits } => {
                commits
                    .iter()
                    .map(|(sha, subject)| CommandItem::Inline {
                        label: sha.as_str(),
                        preview: subject.as_str(),
                        tag: "",
                    })
                    .collect()
            }
        },
        SlashPanel::History(history) => {
            if history.loading {
                return vec![CommandItem::Inline {
                    label: text::LX_HISTORY_LOADING,
                    preview: "",
                    tag: "",
                }];
            }
            if history.entries.is_empty() {
                return vec![CommandItem::Inline {
                    label: text::LX_HISTORY_EMPTY,
                    preview: "",
                    tag: "",
                }];
            }
            if history.is_filter_empty() {
                return vec![CommandItem::Inline {
                    label: text::LX_SLASH_NO_MATCHES,
                    preview: "",
                    tag: "",
                }];
            }
            // 行右端是相对时间（对齐 opencode）；会话 id 不再上桌（只用于内部绑定）。
            // 按过滤视图顺序产出，`time_labels` 已是同序。
            history
                .visible()
                .iter()
                .enumerate()
                .map(|(index, entry)| CommandItem::Inline {
                    label: entry.title.as_str(),
                    preview: "",
                    tag: time_labels.get(index).map_or("", String::as_str),
                })
                .collect()
        }
        SlashPanel::Fork(panel) => panel
            .visible()
            .into_iter()
            .enumerate()
            .map(|(index, entry)| CommandItem::Inline {
                label: if entry.is_full_session() {
                    text::LX_FORK_FULL_SESSION
                } else {
                    entry.label.as_str()
                },
                preview: "",
                tag: time_labels.get(index).map_or("", String::as_str),
            })
            .collect(),
        SlashPanel::Rewind(panel) => panel
            .actions
            .iter()
            .map(|action| {
                let reason = if !panel.enabled(*action) {
                    panel
                        .snapshot
                        .unavailable_reason()
                        .unwrap_or(text::LX_REWIND_SNAPSHOT_UNAVAILABLE)
                } else if action.reverts_files()
                    && panel.snapshot == crate::app::state::SnapshotState::AlreadyRestored
                {
                    text::LX_REWIND_FILES_ALREADY_RESTORED
                } else {
                    ""
                };
                CommandItem::Inline {
                    label: if panel.report
                        && *action == crate::app::state::RewindAction::RestoreCompact
                    {
                        text::LX_REPORT_REWIND_ACTION
                    } else if panel.async_answer {
                        match *action {
                            crate::app::state::RewindAction::RevertAndDelete => {
                                text::LX_REWIND_ACTION_ASYNC_ANSWER_REVERT_AND_DELETE
                            }
                            crate::app::state::RewindAction::DeleteOnly => {
                                text::LX_REWIND_ACTION_ASYNC_ANSWER_DELETE_ONLY
                            }
                            other => action_label(other),
                        }
                    } else {
                        action_label(*action)
                    },
                    preview: "",
                    tag: reason,
                }
            })
            .collect(),
        SlashPanel::Stop(panel) => panel
            .actions
            .iter()
            .enumerate()
            .map(|(index, action)| CommandItem::Inline {
                label: stop_action_label(*action),
                preview: "",
                tag: extra_tags.get(index).map_or("", String::as_str),
            })
            .collect(),
        SlashPanel::Report(panel) => panel
            .actions
            .iter()
            .map(|action| CommandItem::Inline {
                label: report_action_label(*action),
                preview: "",
                tag: if *action == crate::app::state::ReportAction::Resend
                    && !panel.enabled(*action)
                {
                    text::detail::LX_REPORT_NO_PREVIOUS
                } else {
                    ""
                },
            })
            .collect(),
        SlashPanel::WebReport(panel) => panel
            .actions
            .iter()
            .map(|target| CommandItem::Inline {
                label: web_report_target_label(*target),
                preview: "",
                tag: "",
            })
            .collect(),
        SlashPanel::Mcp(panel) => {
            if panel.entries.is_empty() {
                return vec![CommandItem::Inline {
                    label: text::LX_MCP_EMPTY,
                    preview: "",
                    tag: "",
                }];
            }
            if panel.is_filter_empty() {
                return vec![CommandItem::Inline {
                    label: text::LX_SLASH_NO_MATCHES,
                    preview: "",
                    tag: "",
                }];
            }
            panel
                .visible()
                .into_iter()
                .map(|entry| CommandItem::McpRow {
                    label: entry.name.as_str(),
                    tools: entry.preview.as_str(),
                    status: entry.status_tag(),
                    status_style: mcp_status_style(&entry.state),
                })
                .collect()
        }
        SlashPanel::Hooks(panel) => {
            super::slash_hooks::items(panel, extra_labels, extra_previews, extra_tags)
        }
        SlashPanel::Cd(panel) => super::slash_cd::items(panel, grouped_model),
        SlashPanel::Move(_) => Vec::new(),
        SlashPanel::OpenClawAgent(panel) => {
            if panel.all_entries.is_empty() {
                return vec![CommandItem::Inline {
                    label: text::OPENCLAW_AGENT_EMPTY,
                    preview: "",
                    tag: "",
                }];
            }
            if panel.is_filter_empty() {
                return vec![CommandItem::Inline {
                    label: text::LX_SLASH_NO_MATCHES,
                    preview: "",
                    tag: "",
                }];
            }
            if let Some(model) = grouped_model {
                return model.items();
            }
            panel
                .visible()
                .into_iter()
                .map(|entry| CommandItem::Inline {
                    label: if entry.agent.name.trim().is_empty() {
                        entry.agent.id.as_str()
                    } else {
                        entry.agent.name.as_str()
                    },
                    preview: entry.agent.model.as_deref().unwrap_or(""),
                    tag: if entry.agent.is_default {
                        text::SLASH_TAG_DEFAULT
                    } else {
                        ""
                    },
                })
                .collect()
        }
        SlashPanel::OpenClawResumeHost(panel) => {
            if panel.entries.is_empty() {
                return vec![CommandItem::Inline {
                    label: text::OPENCLAW_RESUME_HOST_EMPTY,
                    preview: "",
                    tag: "",
                }];
            }
            if panel.is_filter_empty() {
                return vec![CommandItem::Inline {
                    label: text::LX_SLASH_NO_MATCHES,
                    preview: "",
                    tag: "",
                }];
            }
            panel
                .visible()
                .into_iter()
                .map(|entry| CommandItem::Inline {
                    label: entry.name.as_str(),
                    preview: entry.address.as_str(),
                    tag: entry.status_tag,
                })
                .collect()
        }
        SlashPanel::OpenClawQueue(panel) => {
            if panel.items.is_empty() {
                return vec![CommandItem::Inline {
                    label: text::OPENCLAW_QUEUE_EMPTY,
                    preview: "",
                    tag: "",
                }];
            }
            panel
                .items
                .iter()
                .enumerate()
                .map(|(idx, item)| CommandItem::Inline {
                    label: extra_labels
                        .get(idx)
                        .filter(|s| !s.is_empty())
                        .map_or(item.text.as_str(), String::as_str),
                    preview: extra_previews.get(idx).map_or("", String::as_str),
                    tag: extra_tags
                        .get(idx)
                        .filter(|s| !s.is_empty())
                        .map_or(text::OPENCLAW_SEND_MODE_QUEUE, String::as_str),
                })
                .collect()
        }
    }
}

/// `/mcp` 状态标签配色：已连接绿色，连接中黄色，未连接/禁用/失败红色。
fn mcp_status_style(state: &crate::app::state::McpServerState) -> Style {
    use crate::app::state::McpServerState;
    match state {
        McpServerState::Connected { .. } => style::chat_tool_verb(),
        McpServerState::Connecting => style::agent_warn(),
        McpServerState::Failed { .. }
        | McpServerState::NeedsLogin
        | McpServerState::DisabledInPane
        | McpServerState::DisabledInSettings => style::agent_fail(),
    }
}

/// 撤销动作文案（集中 `ui::text`）。
fn action_label(action: crate::app::state::RewindAction) -> &'static str {
    use crate::app::state::RewindAction;
    match action {
        RewindAction::RevertAndDelete => text::LX_REWIND_ACTION_REVERT_AND_DELETE,
        RewindAction::DeleteOnly => text::LX_REWIND_ACTION_DELETE_ONLY,
        RewindAction::RevertOnly => text::LX_REWIND_ACTION_REVERT_ONLY,
        RewindAction::Cancel => text::LX_REWIND_ACTION_CANCEL,
        RewindAction::RestoreCompact => text::LX_COMPACT_ACTION_RESTORE,
        RewindAction::RestoreModel => text::LX_REWIND_ACTION_RESTORE_MODEL,
        RewindAction::DeleteRecap => text::LX_REWIND_ACTION_DELETE_RECAP,
        RewindAction::DeleteUsage => text::LX_REWIND_ACTION_DELETE_USAGE,
        RewindAction::DeleteUserShell => text::LX_REWIND_ACTION_DELETE_USER_SHELL,
    }
}

/// 当前面板的额外标签、主列文案与预览文案（`/model` 与 `/agent` 走分组模型）。
fn panel_extras(
    panel: &crate::app::state::SlashPanel,
    entry: crate::app::state::LxEntry,
    input: Rect,
    area: Rect,
) -> (
    Vec<String>,
    Vec<String>,
    Vec<String>,
    Option<GroupedPanelModel>,
) {
    match panel {
        SlashPanel::Stop(stop) => (Vec::new(), Vec::new(), stop_tags(stop), None),
        SlashPanel::Model(picker) => (
            Vec::new(),
            Vec::new(),
            Vec::new(),
            slash_model::build_model_panel_model(
                picker,
                matches!(
                    entry,
                    crate::app::state::LxEntry::Native | crate::app::state::LxEntry::Hybrid
                ),
            ),
        ),
        SlashPanel::OpenClawAgent(agent_panel) => {
            if agent_panel.all_entries.is_empty() || agent_panel.is_filter_empty() {
                (Vec::new(), Vec::new(), Vec::new(), None)
            } else {
                (
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Some(slash_model::build_agent_panel_model(agent_panel)),
                )
            }
        }
        SlashPanel::OpenClawQueue(queue_panel) => {
            let mut labels = Vec::with_capacity(queue_panel.items.len());
            let mut previews = Vec::with_capacity(queue_panel.items.len());
            let mut tags = Vec::with_capacity(queue_panel.items.len());
            for (idx, item) in queue_panel.items.iter().enumerate() {
                labels.push(format!("#{}", idx + 1));
                let collapsed = item.text.split_whitespace().collect::<Vec<_>>().join(" ");
                previews.push(collapsed);
                let tag = if !item.attachments.is_empty() {
                    text::lx_steer_attachments(item.attachments.len())
                } else {
                    text::OPENCLAW_SEND_MODE_QUEUE.to_string()
                };
                tags.push(tag);
            }
            (labels, previews, tags, None)
        }
        SlashPanel::Hooks(hooks_panel) => {
            let (labels, previews, tags) = super::slash_hooks::extras(hooks_panel);
            (labels, previews, tags, None)
        }
        SlashPanel::Cd(cd) => (
            Vec::new(),
            Vec::new(),
            Vec::new(),
            super::slash_cd::build_cd_panel_model(cd, input, area),
        ),
        _ => (Vec::new(), Vec::new(), Vec::new(), None),
    }
}

/// 停止动作文案（集中 `ui::text`）。
fn stop_action_label(action: crate::app::state::StopAction) -> &'static str {
    use crate::app::state::StopAction;
    match action {
        StopAction::All => text::LX_STOP_ACTION_ALL,
        StopAction::Main => text::LX_STOP_ACTION_MAIN,
        StopAction::Subagents => text::LX_STOP_ACTION_SUBAGENTS,
        StopAction::ExternalAgents => text::LX_STOP_EXTERNAL_AGENTS,
        StopAction::Shells => text::LX_STOP_ACTION_SHELLS,
        StopAction::Cancel => text::LX_STOP_ACTION_CANCEL,
    }
}

/// 报告动作文案。
fn report_action_label(action: crate::app::state::ReportAction) -> &'static str {
    use crate::app::state::ReportAction;
    match action {
        ReportAction::Resend => text::detail::LX_REPORT_ACTION_RESEND,
        ReportAction::Regenerate => text::detail::LX_REPORT_ACTION_REGENERATE,
        ReportAction::Cancel => text::detail::LX_REPORT_ACTION_CANCEL,
    }
}

/// Web `/report` 目标动作文案。
fn web_report_target_label(target: crate::app::state::WebReportTarget) -> &'static str {
    use crate::app::state::WebReportTarget;
    match target {
        WebReportTarget::Native => text::detail::LX_WEB_REPORT_TARGET_NATIVE,
        WebReportTarget::Hybrid => text::detail::LX_WEB_REPORT_TARGET_HYBRID,
        WebReportTarget::Cancel => text::detail::LX_REPORT_ACTION_CANCEL,
    }
}

/// 停止面板每行的右端标签：可用时给计数，禁用时给原因。
fn stop_tags(panel: &crate::app::state::StopPanel) -> Vec<String> {
    use crate::app::state::StopAction;
    panel
        .actions
        .iter()
        .map(|action| match action {
            StopAction::Main if !panel.enabled(*action) => {
                text::LX_STOP_UNAVAILABLE_MAIN.to_string()
            }
            StopAction::Subagents if !panel.enabled(*action) => {
                text::LX_STOP_UNAVAILABLE_SUBAGENTS.to_string()
            }
            StopAction::Subagents => format!("{} running", panel.availability.subagents),
            StopAction::ExternalAgents if !panel.enabled(*action) => {
                text::LX_STOP_UNAVAILABLE_EXTERNAL_AGENTS.to_string()
            }
            StopAction::ExternalAgents => {
                format!("{} running", panel.availability.external_agents)
            }
            StopAction::Shells if !panel.enabled(*action) => {
                text::LX_STOP_UNAVAILABLE_SHELLS.to_string()
            }
            StopAction::Shells => shell_count_label(panel.availability),
            _ => String::new(),
        })
        .collect()
}

/// 用户 shell 与受管后台进程的合并计数。
fn shell_count_label(availability: crate::app::state::StopAvailability) -> String {
    match (availability.shells, availability.processes) {
        (0, processes) => format!("{processes} processes"),
        (shells, 0) => format!("{shells} shells"),
        (shells, processes) => format!("{shells} shells · {processes} processes"),
    }
}

/// 历史/分支条目的相对时间标签（与 `items` 的过滤视图同序）；其它面板为空。
pub(super) fn history_time_labels(panel: &crate::app::state::SlashPanel) -> Vec<String> {
    match panel {
        crate::app::state::SlashPanel::History(history) => history
            .visible()
            .iter()
            .map(|entry| entry.tag_label(history.now_ms))
            .collect(),
        crate::app::state::SlashPanel::Fork(fork) => fork
            .visible()
            .iter()
            .map(|entry| entry.time_label(fork.now_ms))
            .collect(),
        _ => Vec::new(),
    }
}

/// 面板当前是否仅渲染不可选的空态占位行。
fn is_placeholder(panel: &crate::app::state::SlashPanel) -> bool {
    match panel {
        crate::app::state::SlashPanel::Model(p) => p.stage_len() == 0 || p.is_filter_empty(),
        crate::app::state::SlashPanel::History(h) => {
            h.loading || h.entries.is_empty() || h.is_filter_empty()
        }
        crate::app::state::SlashPanel::Fork(_) => false,
        crate::app::state::SlashPanel::Commands { .. } => false,
        crate::app::state::SlashPanel::Rewind(_) => false,
        crate::app::state::SlashPanel::Stop(_) => false,
        crate::app::state::SlashPanel::Report(_) => false,
        crate::app::state::SlashPanel::WebReport(_) => false,
        crate::app::state::SlashPanel::Mcp(p) => p.entries.is_empty() || p.is_filter_empty(),
        crate::app::state::SlashPanel::Hooks(p) => p.item_count() == 0,
        crate::app::state::SlashPanel::Permission(p) => p.is_filter_empty(),
        crate::app::state::SlashPanel::BuildReview(_)
        | crate::app::state::SlashPanel::Review(_) => false,
        crate::app::state::SlashPanel::Cd(p) => super::slash_cd::is_placeholder(p),
        crate::app::state::SlashPanel::Move(p) => {
            p.loading || p.active_candidates().is_empty() || !p.has_matches()
        }
        crate::app::state::SlashPanel::OpenClawAgent(p) => {
            p.all_entries.is_empty() || p.is_filter_empty()
        }
        crate::app::state::SlashPanel::OpenClawResumeHost(p) => {
            p.entries.is_empty() || p.is_filter_empty()
        }
        crate::app::state::SlashPanel::OpenClawQueue(p) => p.items.is_empty(),
    }
}

/// 面板各可见行的置灰掩码（`/mcp` 的设置禁用行、停止/报告面板的不可用动作、`/agent` 分组头）。
fn disabled_mask(
    panel: &crate::app::state::SlashPanel,
    grouped_model: Option<&GroupedPanelModel>,
) -> Option<Vec<bool>> {
    match panel {
        crate::app::state::SlashPanel::Mcp(mcp) if !is_placeholder(panel) => Some(
            mcp.visible()
                .into_iter()
                .map(crate::app::state::McpPanelEntry::is_settings_disabled)
                .collect(),
        ),
        crate::app::state::SlashPanel::Stop(stop) => Some(
            stop.actions
                .iter()
                .map(|action| !stop.enabled(*action))
                .collect(),
        ),
        crate::app::state::SlashPanel::Report(report) => Some(
            report
                .actions
                .iter()
                .map(|action| !report.enabled(*action))
                .collect(),
        ),
        crate::app::state::SlashPanel::Model(_)
        | crate::app::state::SlashPanel::Cd(_)
        | crate::app::state::SlashPanel::OpenClawAgent(_) => {
            grouped_model.map(|model| model.disabled.clone())
        }
        _ => None,
    }
}

/// 从面板状态与编辑器当前实时草稿构造只读上下文行（位于无边框面板标题行之下、可选项之上）。
fn panel_context_lines<'a>(
    panel: &'a crate::app::state::SlashPanel,
    has_draft: bool,
) -> Vec<PanelContextLine<'a>> {
    match panel {
        SlashPanel::BuildReview(review) => {
            let mut lines: Vec<PanelContextLine<'a>> = review
                .context_lines
                .iter()
                .map(|(label, value)| PanelContextLine::new(label, value.as_str()))
                .collect();
            if has_draft && !review.is_empty_plan() && !review.is_needs_review() {
                lines.push(PanelContextLine::new(
                    text::work_mode::LX_BUILD_REVIEW_CTX_DRAFT,
                    text::work_mode::LX_BUILD_REVIEW_DRAFT_NOTICE,
                ));
            }
            lines
        }
        _ => Vec::new(),
    }
}

/// 为 `BuildReview` 面板派生顶部右侧短元信息（含窄屏仍可见的 `Includes draft` 提示）。
fn build_review_right_title(
    panel: &crate::app::state::SlashPanel,
    has_draft: bool,
) -> Option<String> {
    let SlashPanel::BuildReview(review) = panel else {
        return None;
    };
    let show_draft = has_draft && !review.is_empty_plan() && !review.is_needs_review();
    match (review.header_meta.is_empty(), show_draft) {
        (true, false) => None,
        (true, true) => Some(text::work_mode::LX_BUILD_REVIEW_DRAFT_SHORT.to_string()),
        (false, false) => Some(review.header_meta.clone()),
        (false, true) => Some(format!(
            "{} · {}",
            text::work_mode::LX_BUILD_REVIEW_DRAFT_SHORT,
            review.header_meta,
        )),
    }
}

/// `/` 命令面板视图：与 `@` 面板同款宽度/放置/高度口径，窗口取自面板状态。
#[allow(clippy::too_many_arguments)]
fn view<'a>(
    items: &'a [CommandItem<'a>],
    panel: &'a crate::app::state::SlashPanel,
    disabled: Option<&'a [bool]>,
    grouped_model: Option<&GroupedPanelModel>,
    context_lines: &'a [PanelContextLine<'a>],
    build_right_title: Option<&'a str>,
    entry: crate::app::state::LxEntry,
    input: Rect,
    area: Rect,
) -> CommandPanelView<'a> {
    use crate::app::state::{ModelPickerStage, SlashPanel};
    let (title, window, footer) = match panel {
        SlashPanel::Commands { window, .. } => (
            text::LX_SLASH_PANEL_TITLE,
            *window,
            text::LX_SLASH_PANEL_FOOTER,
        ),
        SlashPanel::Model(picker) => (
            if matches!(picker.stage, ModelPickerStage::Models) {
                text::LX_MODEL_PANEL_TITLE
            } else {
                text::LX_MODEL_VARIANT_PANEL_TITLE
            },
            picker.window,
            if matches!(picker.stage, ModelPickerStage::Models)
                && matches!(
                    entry,
                    crate::app::state::LxEntry::Native | crate::app::state::LxEntry::Hybrid
                )
            {
                text::chat::LX_MODEL_PANEL_FOOTER
            } else {
                text::LX_SLASH_PANEL_FOOTER
            },
        ),
        SlashPanel::Permission(picker) => (
            text::LX_PERMISSION_PANEL_TITLE,
            picker.window,
            text::LX_SLASH_PANEL_FOOTER,
        ),
        SlashPanel::BuildReview(panel) => (
            if panel.request.is_some() {
                text::work_mode::LX_BUILD_REVIEW_HEADER
            } else if panel.is_needs_review() {
                text::work_mode::LX_BUILD_REVIEW_NEEDS_REVIEW_HEADER
            } else if panel.is_empty_plan() {
                text::work_mode::LX_BUILD_REVIEW_EMPTY_HEADER
            } else {
                text::work_mode::LX_BUILD_REVIEW_PLAN_CONTEXT_HEADER
            },
            panel.window,
            text::work_mode::LX_BUILD_REVIEW_FOOTER,
        ),
        SlashPanel::Review(panel) => (
            match &panel.stage {
                crate::app::state::lx::slash_review::ReviewPanelStage::Presets => {
                    text::chat::LX_REVIEW_PANEL_TITLE
                }
                crate::app::state::lx::slash_review::ReviewPanelStage::PickBaseBranch {
                    ..
                } => text::chat::LX_REVIEW_BRANCH_PANEL_TITLE,
                crate::app::state::lx::slash_review::ReviewPanelStage::PickCommit { .. } => {
                    text::chat::LX_REVIEW_COMMIT_PANEL_TITLE
                }
            },
            panel.window,
            text::LX_SLASH_PANEL_FOOTER,
        ),
        SlashPanel::Cd(panel) => (
            super::slash_cd::title(),
            panel.window,
            super::slash_cd::footer(),
        ),
        SlashPanel::Move(panel) => (
            text::move_ws::LX_MOVE_PANEL_TITLE,
            panel.window,
            text::move_ws::LX_MOVE_PANEL_FOOTER,
        ),
        SlashPanel::History(history) => (
            text::LX_HISTORY_PANEL_TITLE,
            history.window,
            if entry == crate::app::state::LxEntry::Automation {
                text::OPENCLAW_HISTORY_PANEL_FOOTER
            } else if entry == crate::app::state::LxEntry::AiWeb {
                text::chat::LX_HISTORY_PANEL_FOOTER_REMOTE
            } else {
                text::LX_HISTORY_PANEL_FOOTER
            },
        ),
        SlashPanel::Fork(panel) => (
            text::LX_FORK_PANEL_TITLE,
            panel.window,
            text::LX_FORK_PANEL_FOOTER,
        ),
        SlashPanel::Rewind(panel) => {
            if panel.scope() == crate::app::state::RewindScope::Detail {
                (
                    text::detail::LX_DETAIL_REWIND_PANEL_TITLE,
                    panel.window,
                    text::detail::LX_DETAIL_REWIND_FOOTER,
                )
            } else {
                (
                    text::LX_REWIND_PANEL_TITLE,
                    panel.window,
                    text::LX_REWIND_PANEL_FOOTER,
                )
            }
        }
        SlashPanel::Stop(panel) => (
            text::LX_STOP_PANEL_TITLE,
            panel.window,
            text::LX_STOP_PANEL_FOOTER,
        ),
        SlashPanel::Report(panel) => (
            text::detail::LX_REPORT_PANEL_TITLE,
            panel.window,
            text::detail::LX_REPORT_PANEL_FOOTER,
        ),
        SlashPanel::WebReport(panel) => (
            text::detail::LX_REPORT_PANEL_TITLE,
            panel.window,
            text::detail::LX_WEB_REPORT_PANEL_FOOTER,
        ),
        SlashPanel::Mcp(panel) => (
            text::LX_MCP_PANEL_TITLE,
            panel.window,
            text::LX_MCP_PANEL_FOOTER,
        ),
        SlashPanel::Hooks(panel) => (
            text::LX_HOOK_PANEL_EVENTS_TITLE,
            panel.window,
            if matches!(panel.stage, crate::app::state::HooksPanelStage::Events) {
                text::LX_HOOK_PANEL_EVENTS_FOOTER
            } else {
                text::LX_HOOK_PANEL_HANDLERS_FOOTER
            },
        ),
        SlashPanel::OpenClawAgent(panel) => (
            text::OPENCLAW_AGENT_PANEL_TITLE,
            panel.window,
            text::OPENCLAW_AGENT_PANEL_FOOTER,
        ),
        SlashPanel::OpenClawResumeHost(panel) => (
            text::OPENCLAW_RESUME_HOST_PANEL_TITLE,
            panel.window,
            text::OPENCLAW_RESUME_HOST_PANEL_FOOTER,
        ),
        SlashPanel::OpenClawQueue(panel) => (
            text::OPENCLAW_QUEUE_PANEL_TITLE,
            panel.window,
            text::OPENCLAW_QUEUE_PANEL_FOOTER,
        ),
    };
    // 撤销面板顶边右侧固定说明恢复范围。
    let right_title = match panel {
        SlashPanel::Stop(_) => Some(text::LX_STOP_SCOPE),
        SlashPanel::BuildReview(_) => build_right_title,
        SlashPanel::Report(panel) => Some(match panel.target {
            crate::app::state::DetailTarget::Agent(_) => text::detail::LX_REPORT_SCOPE_AGENT,
            crate::app::state::DetailTarget::Btw(_) => text::detail::LX_REPORT_SCOPE_BTW,
        }),
        SlashPanel::WebReport(_) => Some(text::detail::LX_WEB_REPORT_SCOPE),
        SlashPanel::Rewind(panel) => {
            use crate::app::state::{DetailRewindKind, RewindAction, RewindScope};
            Some(match panel.scope() {
                RewindScope::Turn if panel.async_answer => text::LX_REWIND_ASYNC_ANSWER_SCOPE,
                RewindScope::Turn => text::LX_REWIND_SCOPE,
                RewindScope::Compact => text::LX_COMPACT_SCOPE,
                RewindScope::ModelSwitch => text::LX_MODEL_SWITCH_SCOPE,
                RewindScope::Recap => text::LX_RECAP_SCOPE,
                RewindScope::Usage => text::LX_USAGE_SCOPE,
                RewindScope::UserShell => text::LX_USER_SHELL_SCOPE,
                RewindScope::Detail if panel.report => text::LX_REPORT_REWIND_SCOPE,
                RewindScope::Detail if panel.actions.contains(&RewindAction::RestoreCompact) => {
                    text::LX_COMPACT_SCOPE
                }
                RewindScope::Detail => match panel.detail.as_ref().map(|d| d.kind) {
                    Some(DetailRewindKind::Btw) => text::detail::LX_DETAIL_REWIND_SCOPE_BTW,
                    _ => text::detail::LX_DETAIL_REWIND_SCOPE,
                },
            })
        }
        _ => None,
    };
    let above = input.y.saturating_sub(area.y);
    let cap = above.min(
        mention::MAX_POPUP_ROWS
            .saturating_add(mention::PANEL_BORDER_ROWS)
            .saturating_add(mention::PANEL_FOOTER_ROWS),
    );
    let active = grouped_model
        .and_then(|model| model.filtered_to_vis.get(window.active).copied())
        .unwrap_or(window.active);
    let current = match grouped_model {
        Some(model) => panel
            .current_index()
            .and_then(|fi| model.filtered_to_vis.get(fi).copied()),
        None => panel.current_index(),
    };
    let window_anchor = match grouped_model {
        Some(model) => model.window_anchor(window),
        None => Some(window.anchor),
    };
    let window_start = match (window.viewport, grouped_model) {
        (Some(vp), Some(model)) => Some(model.viewport_to_vis(vp)),
        (other, _) => other,
    };
    let disabled_label_style = grouped_model.and_then(|model| model.header_style);
    CommandPanelView {
        items,
        active,
        // 空态占位行时 current 越界，渲染侧按索引匹配不到，自然不画标记。
        current,
        window_anchor,
        window_start,
        anchor_row: above,
        max_height: Some(cap),
        fixed_height: false,
        title: Some(title),
        tabs: None,
        right_title,
        footer: Some(footer),
        width: Some(input.width),
        placement: PanelPlacement::Above,
        borderless: true,
        hide_active_marker: is_placeholder(panel),
        disabled,
        disabled_label_style,
        context_lines,
    }
}

/// `/` 命令面板整块矩形（贴输入框上沿、与输入框等宽）。
fn area_of(input: Rect, area: Rect) -> Rect {
    Rect::new(input.x, area.y, input.width, input.y.saturating_sub(area.y))
}

/// `/` 命令面板纯几何（与 `render_slash_panel` 同源）；供滚轮与命中复用。
pub(crate) fn layout(area: Rect, lx: &Lx) -> Option<PanelLayout> {
    if super::approval::visible(lx) {
        return None;
    }
    let editor = lx.active_editor();
    let panel = editor.slash.as_ref()?;
    let input = super::input_rect(area, lx)?;
    if let crate::app::state::SlashPanel::Move(move_panel) = panel {
        return super::slash_move::layout(area, input, move_panel);
    }
    if let crate::app::state::SlashPanel::History(history) = panel
        && let Some(model) =
            super::slash_history::build_history_panel_model(history, lx.chat.loading_frame)
    {
        let items = model.items();
        let is_automation = lx.entry == crate::app::state::LxEntry::Automation;
        let is_ai_web = lx.entry == crate::app::state::LxEntry::AiWeb;
        let mut panel_layout = command_panel::layout(
            area_of(input, area),
            &super::slash_history::build_history_view(
                &items,
                history,
                &model,
                is_automation,
                is_ai_web,
                input,
                area,
            ),
        )?;
        panel_layout.start = model.first_filtered_from(panel_layout.start);
        return Some(panel_layout);
    }
    let time_labels = history_time_labels(panel);
    let (extra_labels, extra_previews, extra_tags, agent_model) =
        panel_extras(panel, lx.entry, input, area);
    let items = items_with_extra(
        panel,
        lx.entry,
        &time_labels,
        &extra_tags,
        &extra_labels,
        &extra_previews,
        agent_model.as_ref(),
    );
    let disabled = disabled_mask(panel, agent_model.as_ref());
    let has_draft = !editor.input.trim().is_empty();
    let context_lines = panel_context_lines(panel, has_draft);
    let right_title = build_review_right_title(panel, has_draft);
    let mut panel_layout = command_panel::layout(
        area_of(input, area),
        &view(
            &items,
            panel,
            disabled.as_deref(),
            agent_model.as_ref(),
            &context_lines,
            right_title.as_deref(),
            lx.entry,
            input,
            area,
        ),
    )?;
    if let Some(model) = agent_model.as_ref() {
        panel_layout.start = model.first_filtered_from(panel_layout.start);
    }
    Some(panel_layout)
}

/// `/` 命令面板命中：返回被点/悬停的条目索引；未命中（含分组标题行）返回 None。
pub(crate) fn item_at(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<usize> {
    if super::approval::visible(lx) {
        return None;
    }
    let editor = lx.active_editor();
    let panel = editor.slash.as_ref()?;
    // 空态占位行不可选（真无数据，或过滤后无命中）。
    if is_placeholder(panel) {
        return None;
    }
    let input = super::input_rect(area, lx)?;
    if let crate::app::state::SlashPanel::Move(move_panel) = panel {
        return super::slash_move::item_at(area, input, move_panel, column, row);
    }
    if let crate::app::state::SlashPanel::History(history) = panel
        && let Some(model) =
            super::slash_history::build_history_panel_model(history, lx.chat.loading_frame)
    {
        let items = model.items();
        let is_automation = lx.entry == crate::app::state::LxEntry::Automation;
        let is_ai_web = lx.entry == crate::app::state::LxEntry::AiWeb;
        let layout = command_panel::layout(
            area_of(input, area),
            &super::slash_history::build_history_view(
                &items,
                history,
                &model,
                is_automation,
                is_ai_web,
                input,
                area,
            ),
        )?;
        let hit = command_panel::item_at(&layout, &items, column, row)?;
        return model.vis_to_filtered.get(hit).copied().flatten();
    }
    let time_labels = history_time_labels(panel);
    let (extra_labels, extra_previews, extra_tags, agent_model) =
        panel_extras(panel, lx.entry, input, area);
    let items = items_with_extra(
        panel,
        lx.entry,
        &time_labels,
        &extra_tags,
        &extra_labels,
        &extra_previews,
        agent_model.as_ref(),
    );
    let disabled = disabled_mask(panel, agent_model.as_ref());
    let has_draft = !editor.input.trim().is_empty();
    let context_lines = panel_context_lines(panel, has_draft);
    let right_title = build_review_right_title(panel, has_draft);
    let layout = command_panel::layout(
        area_of(input, area),
        &view(
            &items,
            panel,
            disabled.as_deref(),
            agent_model.as_ref(),
            &context_lines,
            right_title.as_deref(),
            lx.entry,
            input,
            area,
        ),
    )?;
    let hit = command_panel::item_at(&layout, &items, column, row)?;
    match agent_model {
        Some(model) => model.vis_to_filtered.get(hit).copied().flatten(),
        None => Some(hit),
    }
}

/// `/model` 面板鼠标左键命中：区分点击右侧星标列（原地切换收藏）与点击条目主体（选中模型）。
pub(crate) fn model_hit_at(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
) -> Option<slash_model::ModelHit> {
    if super::approval::visible(lx) {
        return None;
    }
    let editor = lx.active_editor();
    let panel = editor.slash.as_ref()?;
    let SlashPanel::Model(picker) = panel else {
        return None;
    };
    let show_favorite_slot =
        matches!(
            lx.entry,
            crate::app::state::LxEntry::Native | crate::app::state::LxEntry::Hybrid
        ) && matches!(picker.stage, crate::app::state::ModelPickerStage::Models)
            && picker.stage_len() > 0
            && !picker.is_filter_empty();
    let input = super::input_rect(area, lx)?;
    let time_labels = history_time_labels(panel);
    let (extra_labels, extra_previews, extra_tags, grouped_model) =
        panel_extras(panel, lx.entry, input, area);
    let items = items_with_extra(
        panel,
        lx.entry,
        &time_labels,
        &extra_tags,
        &extra_labels,
        &extra_previews,
        grouped_model.as_ref(),
    );
    let disabled = disabled_mask(panel, grouped_model.as_ref());
    let context_lines = panel_context_lines(panel, false);
    let layout = command_panel::layout(
        area_of(input, area),
        &view(
            &items,
            panel,
            disabled.as_deref(),
            grouped_model.as_ref(),
            &context_lines,
            None,
            lx.entry,
            input,
            area,
        ),
    )?;
    let vis_hit = command_panel::item_at(&layout, &items, column, row)?;
    let filtered_idx = match grouped_model {
        Some(model) => model.vis_to_filtered.get(vis_hit).copied().flatten()?,
        None => vis_hit,
    };
    if show_favorite_slot
        && let Some((star_start, star_end)) =
            command_panel::model_row_star_hit_range(layout.content.x, layout.content.width, true)
        && column >= star_start
        && column < star_end
    {
        Some(slash_model::ModelHit::ToggleFavorite(filtered_idx))
    } else {
        Some(slash_model::ModelHit::SelectModel(filtered_idx))
    }
}

/// 绘制 `/` 命令面板（复用 `layout` 的矩形口径）。
#[allow(dead_code)]
pub(super) fn render(area: Rect, buf: &mut ratatui::buffer::Buffer, lx: &Lx) {
    render_with_openclaw(area, buf, lx, None);
}

/// 携带 OpenClaw 运行态绘制 `/` 命令面板。
pub(super) fn render_with_openclaw(
    area: Rect,
    buf: &mut ratatui::buffer::Buffer,
    lx: &Lx,
    _openclaw: Option<super::OpenClawUiContext<'_>>,
) {
    if super::approval::visible(lx) {
        return;
    }
    let editor = lx.active_editor();
    let Some(panel) = editor.slash.as_ref() else {
        return;
    };
    let Some(input) = super::input_rect(area, lx) else {
        return;
    };
    if let crate::app::state::SlashPanel::Move(move_panel) = panel {
        super::slash_move::render(area, input, buf, move_panel);
        return;
    }
    if let crate::app::state::SlashPanel::History(history) = panel
        && let Some(model) =
            super::slash_history::build_history_panel_model(history, lx.chat.loading_frame)
    {
        let items = model.items();
        let is_automation = lx.entry == crate::app::state::LxEntry::Automation;
        let is_ai_web = lx.entry == crate::app::state::LxEntry::AiWeb;
        command_panel::render(
            area_of(input, area),
            buf,
            &super::slash_history::build_history_view(
                &items,
                history,
                &model,
                is_automation,
                is_ai_web,
                input,
                area,
            ),
        );
        return;
    }
    let time_labels = history_time_labels(panel);
    let (extra_labels, extra_previews, extra_tags, agent_model) =
        panel_extras(panel, lx.entry, input, area);
    let items = items_with_extra(
        panel,
        lx.entry,
        &time_labels,
        &extra_tags,
        &extra_labels,
        &extra_previews,
        agent_model.as_ref(),
    );
    let disabled = disabled_mask(panel, agent_model.as_ref());
    let has_draft = !editor.input.trim().is_empty();
    let context_lines = panel_context_lines(panel, has_draft);
    let right_title = build_review_right_title(panel, has_draft);
    command_panel::render(
        area_of(input, area),
        buf,
        &view(
            &items,
            panel,
            disabled.as_deref(),
            agent_model.as_ref(),
            &context_lines,
            right_title.as_deref(),
            lx.entry,
            input,
            area,
        ),
    );
}

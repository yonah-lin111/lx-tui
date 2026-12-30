//! 按钮 tooltip 文案与块命令面板文本映射。

use crate::app::markdown::BlockCommandId;
use crate::app::state::AppState;
use crate::app::tooltip::{BlockButtonKind, TemplateButtonKind, TooltipTarget};

use super::{
    BLOCK_CODE_LABEL, BLOCK_CODE_PREVIEW, BLOCK_HEADING_LABEL, BLOCK_ORDERED_LABEL,
    BLOCK_ORDERED_PREVIEW, BLOCK_QUOTE_LABEL, BLOCK_QUOTE_PREVIEW, BLOCK_TABLE_LABEL,
    BLOCK_TABLE_PREVIEW, BLOCK_TASK_LABEL, BLOCK_TASK_PREVIEW, BLOCK_UNORDERED_LABEL,
    BLOCK_UNORDERED_PREVIEW, PROMPT_TODO_COLLAPSE_TOOLTIP, PROMPT_TODO_EXPAND_TOOLTIP,
    PROMPT_TODO_JUMP_TOOLTIP, PROMPT_TODO_UNBIND_TOOLTIP, TODO_TOOLTIP_BACK, TODO_TOOLTIP_CURRENT,
    TODO_TOOLTIP_DAY_NEXT, TODO_TOOLTIP_DAY_PREV, TODO_TOOLTIP_GLOBAL, TODO_TOOLTIP_LIST,
    TODO_TOOLTIP_NEW, TODO_TOOLTIP_SORT, TODO_TOOLTIP_WEEK_NEXT, TODO_TOOLTIP_WEEK_PREV,
};

/// tooltip 边框标题；当前所有按钮共用一个固定标题。
pub const TOOLTIP_TITLE: &str = "Tooltip";

/// 按钮 tooltip 文案：显示点击后的动作，随按钮当前状态翻转（收起/展开、钉住、切换视图）。
pub fn tooltip_hint(target: TooltipTarget, state: &AppState) -> &'static str {
    match target {
        TooltipTarget::CollapseSidebar if state.sidebar_collapsed => "expand sidebar",
        TooltipTarget::CollapseSidebar => "collapse sidebar",
        TooltipTarget::CollapsePrompt if state.prompt_collapsed => "expand prompt",
        TooltipTarget::CollapsePrompt => "collapse prompt",
        TooltipTarget::CollapsePanes if state.panes_collapsed => "expand panes",
        TooltipTarget::CollapsePanes => "collapse panes",
        TooltipTarget::CollapseAgents if state.agents_collapsed => "expand agents",
        TooltipTarget::CollapseAgents => "collapse agents",
        TooltipTarget::WorkspaceMode => match state.workspace_history.mode {
            crate::app::state::WorkspaceMode::Active => "open workspace history",
            crate::app::state::WorkspaceMode::History => "open active workspaces",
        },
        TooltipTarget::AddWorkspace => "new workspace",
        TooltipTarget::AddTab => "new tab",
        TooltipTarget::TabScrollLeft => "scroll tabs left",
        TooltipTarget::TabScrollRight => "scroll tabs right",
        TooltipTarget::CompactLeft => "toggle workspaces panel",
        TooltipTarget::CompactRight => "toggle right panel",
        TooltipTarget::RightTabScrollLeft => "scroll right tabs left",
        TooltipTarget::RightTabScrollRight => "scroll right tabs right",
        TooltipTarget::Exit => "quit lx-tui",
        TooltipTarget::PromptMode => {
            if state.prompt_owner().prompt_panel.mode == crate::app::prompt::PromptMode::Editor {
                "open prompt list"
            } else {
                "open editor"
            }
        }
        TooltipTarget::PromptTempPrompt => "open temp prompt",
        TooltipTarget::PromptRecent => "recent pages (^r)",
        TooltipTarget::PromptRecentClose => "close recent (esc)",
        TooltipTarget::PromptTodoCollapse => {
            if state.prompt_owner().prompt_panel.todo_collapsed {
                PROMPT_TODO_EXPAND_TOOLTIP
            } else {
                PROMPT_TODO_COLLAPSE_TOOLTIP
            }
        }
        TooltipTarget::PromptTodoJump => PROMPT_TODO_JUMP_TOOLTIP,
        TooltipTarget::PromptTodoUnbind => PROMPT_TODO_UNBIND_TOOLTIP,
        TooltipTarget::PromptPagePrev => "previous page (^←)",
        TooltipTarget::PromptPageCounter => {
            if state.prompt_owner().prompt_panel.mode == crate::app::prompt::PromptMode::Pages {
                "open editor"
            } else {
                "open page list (^p)"
            }
        }
        TooltipTarget::PromptPageNext => "next page (^→)",
        TooltipTarget::PromptUndo => "undo (^z)",
        TooltipTarget::PromptRedo => "redo (^y)",
        TooltipTarget::PromptSave => "mark saved",
        TooltipTarget::DocsMode => {
            if state.docs_panel.mode == crate::app::docs::DocsMode::Editor {
                "open doc list"
            } else {
                "open editor"
            }
        }
        TooltipTarget::DocsNew => "new doc",
        TooltipTarget::DocsUndo => "undo (^z)",
        TooltipTarget::DocsRedo => "redo (^y)",
        TooltipTarget::DocsFolders => "referenced folders",
        TooltipTarget::DocsSave => "mark saved",
        TooltipTarget::PromptPin if state.prompt_pinned.is_some() => "unpin prompt",
        TooltipTarget::PromptPin => "pin prompt",
        TooltipTarget::SwapPromptSide => "swap prompt side",
        TooltipTarget::SidebarWeb => "open web",
        TooltipTarget::PromptTemplateStatus => "cycle block status",
        TooltipTarget::PromptAgentSync => {
            if state.prompt_agent_pair_state()
                == Some(crate::app::state::AgentPromptPairState::Synced)
            {
                "focus bound agent"
            } else {
                "sync with bound agent"
            }
        }
        TooltipTarget::TemplateButton { button, .. } => match button {
            TemplateButtonKind::Copy => "copy block",
            TemplateButtonKind::Clean => "clean block",
            TemplateButtonKind::Delete => "delete block",
        },
        TooltipTarget::PromptFolders => "referenced folders",
        TooltipTarget::TodoButton(button) => match button {
            crate::app::tooltip::TodoButton::List => {
                if state.todo.view_mode() == crate::app::state::todo::TodoViewMode::ScopeList {
                    TODO_TOOLTIP_BACK
                } else {
                    TODO_TOOLTIP_LIST
                }
            }
            crate::app::tooltip::TodoButton::Global => TODO_TOOLTIP_GLOBAL,
            crate::app::tooltip::TodoButton::Current => TODO_TOOLTIP_CURRENT,
            crate::app::tooltip::TodoButton::New => TODO_TOOLTIP_NEW,
            crate::app::tooltip::TodoButton::Sort => TODO_TOOLTIP_SORT,
        },
        TooltipTarget::TodoDayPrev => TODO_TOOLTIP_DAY_PREV,
        TooltipTarget::TodoDayNext => TODO_TOOLTIP_DAY_NEXT,
        TooltipTarget::TodoWeekPrev => TODO_TOOLTIP_WEEK_PREV,
        TooltipTarget::TodoWeekNext => TODO_TOOLTIP_WEEK_NEXT,
        TooltipTarget::TodoRolloverMove => "move past unfinished todos to today",
        TooltipTarget::TodoRolloverDismiss => "dismiss rollover notice",
        TooltipTarget::FilesFavorites if state.files_panel.favorites_open => "hide favorites (^f)",
        TooltipTarget::FilesFavorites => "show favorites (^f)",
        TooltipTarget::FilesHidden if state.files_panel.show_hidden => "hide hidden files (^h)",
        TooltipTarget::FilesHidden => "show hidden files (^h)",
        TooltipTarget::FilesRefresh => "refresh (^r)",
        TooltipTarget::FilesFavoritesClose => "close favorites (esc)",
        TooltipTarget::FilesPreviewBack => "back to list (esc)",
        TooltipTarget::FilesPreviewCopy => "copy path",
        TooltipTarget::ReferencedSearchCopyPath => "copy path",
        TooltipTarget::BlockButton { button, .. } => match button {
            BlockButtonKind::Copy => "copy block",
            BlockButtonKind::Clean => "clean block",
            BlockButtonKind::Delete => "delete block",
        },
        TooltipTarget::LxSessionCost(_) => "Session cost",
        TooltipTarget::LxContext(_) => "Context",
    }
}

/// 将已定价的微美元金额格式化为英文展示串（`$0.00` / `<$0.01` / `$n.mm`）。
fn format_micro_usd_amount(micro_usd: u64) -> String {
    if micro_usd == 0 {
        "$0.00".to_string()
    } else if micro_usd < 10_000 {
        "<$0.01".to_string()
    } else {
        format!("${:.2}", micro_usd as f64 / 1_000_000.0)
    }
}

/// 格式化单个费用来源桶（Main / Subagents / BTW）的金额与覆盖率文案（英文）。
fn format_cost_bucket(bucket: crate::app::state::lx::chat::CostBucketStatus) -> (String, String) {
    if bucket.total_requests == 0 {
        return ("—".to_string(), "No requests".to_string());
    }
    let coverage = format!(
        "{}/{} priced",
        bucket.priced_requests, bucket.total_requests
    );
    if bucket.priced_requests == 0 {
        return ("Unpriced".to_string(), coverage);
    }
    (format_micro_usd_amount(bucket.cost_micro_usd), coverage)
}

/// 生成 lx 右下角会话费用 hover tooltip 的多行英文明细（按 Main / Subagents / BTW 拆分）。
///
/// 窄屏下自动降级为紧凑格式；连紧凑格式都放不下完整金额时返回 `None`（宁隐不截断错误金额）。
pub fn session_cost_tooltip_lines(
    state: &AppState,
    pane_id: crate::tiling::PaneId,
    max_inner_width: usize,
) -> Option<Vec<String>> {
    let pane = state.pane_anywhere(pane_id)?;
    let status = &pane.lx.chat.status;
    let total_label = super::chat::session_cost_label(status.session_cost_micro_usd)?;
    let breakdown = status.session_cost_breakdown;
    let total_requests = status.session_cost_total_requests;
    let priced_requests = status.session_cost_priced_requests.min(total_requests);

    let (main_amt, main_cov) = format_cost_bucket(breakdown.main);
    let (sub_amt, sub_cov) = format_cost_bucket(breakdown.subagents);
    let (btw_amt, btw_cov) = format_cost_bucket(breakdown.btw);
    let total_cov = if total_requests == 0 {
        "No requests".to_string()
    } else {
        format!("{priced_requests}/{total_requests} priced")
    };

    // 标准对齐表：39 列左右，清晰对齐金额与覆盖率列。
    let wide = vec![
        format!("{:<24}{:>15}", "Session cost", total_label),
        format!("{:<11}{:>10}  {:>16}", "Main", main_amt, main_cov),
        format!("{:<11}{:>10}  {:>16}", "Subagents", sub_amt, sub_cov),
        format!("{:<11}{:>10}  {:>16}", "BTW", btw_amt, btw_cov),
        format!("{:<11}{:>28}", "Total", total_cov),
    ];
    let wide_max = wide
        .iter()
        .map(|l| unicode_width::UnicodeWidthStr::width(l.as_str()))
        .max()
        .unwrap_or(0);
    if wide_max <= max_inner_width {
        return Some(wide);
    }

    // 窄屏紧凑格式：简化列名但保留完整金额与覆盖率。
    let compact_bucket = |name: &str, b: crate::app::state::lx::chat::CostBucketStatus| -> String {
        if b.total_requests == 0 {
            format!("{name} —")
        } else if b.priced_requests == 0 {
            format!("{name} Unpriced (0/{})", b.total_requests)
        } else {
            let amt = format_micro_usd_amount(b.cost_micro_usd);
            format!("{name} {amt} ({}/{})", b.priced_requests, b.total_requests)
        }
    };
    let compact = vec![
        format!("Session cost {total_label}"),
        compact_bucket("Main", breakdown.main),
        compact_bucket("Sub", breakdown.subagents),
        compact_bucket("BTW", breakdown.btw),
        format!("Total {total_cov}"),
    ];
    let compact_max = compact
        .iter()
        .map(|l| unicode_width::UnicodeWidthStr::width(l.as_str()))
        .max()
        .unwrap_or(0);
    (compact_max <= max_inner_width).then_some(compact)
}

/// 生成 lx 状态栏上下文数字的英文 hover tooltip 明细（同一步实测用量 + 可选七类输入估算）。
///
/// 窄屏/低高逐级降级：全量对齐表 → 紧凑表 → 仅实测摘要 → 单行摘要 → 隐藏（绝不截断数字或绘空框）。
pub fn context_tooltip_lines(
    state: &AppState,
    pane_id: crate::tiling::PaneId,
    max_inner_width: usize,
    max_inner_height: usize,
) -> Option<Vec<String>> {
    if max_inner_width == 0 || max_inner_height == 0 {
        return None;
    }
    let pane = state.pane_anywhere(pane_id)?;
    let status = &pane.lx.chat.status;
    let used = status.input_tokens.filter(|&tokens| tokens > 0)?;
    let limit = status.context_limit.filter(|&lim| lim > 0);
    let usage = status
        .context_usage
        .unwrap_or(crate::db::chat::ContextUsageView {
            input: Some(used),
            output: None,
            estimate: None,
        });

    let used_s = super::token_count_precise(used);
    let (header_wide, header_compact, remaining_line) = match limit {
        Some(lim) => {
            // 与状态栏 `context_text` 使用完全相同的四舍五入口径。
            let pct = (used.saturating_mul(100).saturating_add(lim / 2) / lim).min(100);
            let lim_s = super::token_count_precise(lim);
            let rem_s = super::token_count_precise(lim.saturating_sub(used));
            (
                format!("Context · {used_s} / {lim_s} ({pct}%)"),
                format!("Context {used_s}/{lim_s} ({pct}%)"),
                Some(format!("Remaining: {rem_s}")),
            )
        }
        None => (
            format!("Context · {used_s}"),
            format!("Context {used_s}"),
            None,
        ),
    };

    let fmt_opt = |v: Option<u64>| match v {
        Some(n) => super::token_count_precise(n),
        None => "—".to_string(),
    };
    let io_line = format!(
        "Input: {} · Output: {}",
        fmt_opt(usage.input),
        fmt_opt(usage.output)
    );
    let io_compact = format!(
        "In {} · Out {}",
        fmt_opt(usage.input),
        fmt_opt(usage.output)
    );

    let main_bucket = status.session_cost_breakdown.main;
    let cache_hit_pct = crate::db::chat::cache_hit_percent(
        i64::try_from(main_bucket.input_tokens).unwrap_or(i64::MAX),
        i64::try_from(main_bucket.cache_read_tokens).unwrap_or(i64::MAX),
    );
    let (cache_wide, cache_compact) = match cache_hit_pct {
        Some(pct) => (format!("Cache hit: {pct:.1}%"), format!("Cache {pct:.1}%")),
        None => ("Cache hit: —".to_string(), "Cache —".to_string()),
    };

    let counts = pane.lx.compact.compaction_counts();
    let compact_parts: Vec<String> = [
        ("Trimmed", counts.trimmed),
        ("Auto", counts.auto),
        ("In-turn", counts.in_turn),
        ("Manual", counts.manual),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .map(|(label, n)| format!("{label} x{n}"))
    .collect();
    let (compactions_wide, compactions_compact) = if compact_parts.is_empty() {
        ("Compactions: None".to_string(), "Compact: None".to_string())
    } else {
        let joined = compact_parts.join(" · ");
        (
            format!("Compactions: {joined}"),
            format!("Compact: {joined}"),
        )
    };

    let fits = |lines: &[String]| -> bool {
        lines.len() <= max_inner_height
            && lines
                .iter()
                .all(|l| unicode_width::UnicodeWidthStr::width(l.as_str()) <= max_inner_width)
    };

    if let Some(est) = usage.estimate {
        // 1. 全量对齐表（实测 + 缓存/压缩 + 七类估算）。
        let mut wide = vec![header_wide.clone()];
        if let Some(rem) = &remaining_line {
            wide.push(rem.clone());
        }
        wide.push(io_line.clone());
        wide.push(cache_wide.clone());
        wide.push(compactions_wide.clone());
        wide.push("Estimated input breakdown".to_string());
        for (label, val) in [
            ("System", est.system),
            ("Tool definitions", est.tool_definitions),
            ("Summary", est.summary),
            ("User / context", est.user_context),
            ("Assistant", est.assistant),
            ("Tool calls", est.tool_calls),
            ("Tool results", est.tool_results),
        ] {
            wide.push(format!(
                "{:<18}{:>10}",
                label,
                super::token_count_precise(val)
            ));
        }
        if est.media_incomplete {
            wide.push("Note: tool images not fully counted".to_string());
        }
        if fits(&wide) {
            return Some(wide);
        }

        // 2. 紧凑表（简短列名，保留缓存/压缩与全部七类估算）。
        let mut compact = vec![header_compact.clone()];
        if let Some(rem) = &remaining_line {
            compact.push(rem.clone());
        }
        compact.push(io_compact.clone());
        compact.push(cache_compact.clone());
        compact.push(compactions_compact.clone());
        compact.push("Est. input".to_string());
        for (label, val) in [
            ("System", est.system),
            ("Tools", est.tool_definitions),
            ("Summary", est.summary),
            ("User", est.user_context),
            ("Assistant", est.assistant),
            ("Calls", est.tool_calls),
            ("Results", est.tool_results),
        ] {
            compact.push(format!("{label} {}", super::token_count_precise(val)));
        }
        if est.media_incomplete {
            compact.push("Images partial".to_string());
        }
        if fits(&compact) {
            return Some(compact);
        }
    }

    // 3. 实测摘要 + 缓存命中率 + 压缩次数（先裁七类估算，优先保留这两项）。
    let mut summary_wide = vec![header_wide.clone()];
    if let Some(rem) = &remaining_line {
        summary_wide.push(rem.clone());
    }
    summary_wide.push(io_line.clone());
    summary_wide.push(cache_wide);
    summary_wide.push(compactions_wide);
    if fits(&summary_wide) {
        return Some(summary_wide);
    }

    let mut summary_compact = vec![header_compact.clone()];
    if let Some(rem) = &remaining_line {
        summary_compact.push(rem.clone());
    }
    summary_compact.push(io_compact.clone());
    summary_compact.push(cache_compact);
    summary_compact.push(compactions_compact);
    if fits(&summary_compact) {
        return Some(summary_compact);
    }

    // 4. 仅实测摘要（空间更紧时省略缓存/压缩）。
    let mut measured = vec![header_wide];
    if let Some(rem) = &remaining_line {
        measured.push(rem.clone());
    }
    measured.push(io_line);
    if fits(&measured) {
        return Some(measured);
    }

    let mut measured_compact = vec![header_compact.clone()];
    if let Some(rem) = remaining_line {
        measured_compact.push(rem);
    }
    measured_compact.push(io_compact);
    if fits(&measured_compact) {
        return Some(measured_compact);
    }

    // 5. 最小单行摘要；仍放不下时隐藏。
    let single = vec![header_compact];
    fits(&single).then_some(single)
}

/// 块命令面板条目（标签、预览）；标题带级别。
pub fn block_command_text(id: BlockCommandId) -> (String, String) {
    match id {
        BlockCommandId::Heading(level) => (
            format!("{BLOCK_HEADING_LABEL} {level}"),
            "#".repeat(usize::from(level)),
        ),
        BlockCommandId::UnorderedList => {
            (BLOCK_UNORDERED_LABEL.into(), BLOCK_UNORDERED_PREVIEW.into())
        }
        BlockCommandId::TaskList => (BLOCK_TASK_LABEL.into(), BLOCK_TASK_PREVIEW.into()),
        BlockCommandId::OrderedList => (BLOCK_ORDERED_LABEL.into(), BLOCK_ORDERED_PREVIEW.into()),
        BlockCommandId::Quote => (BLOCK_QUOTE_LABEL.into(), BLOCK_QUOTE_PREVIEW.into()),
        BlockCommandId::CodeBlock => (BLOCK_CODE_LABEL.into(), BLOCK_CODE_PREVIEW.into()),
        BlockCommandId::Table => (BLOCK_TABLE_LABEL.into(), BLOCK_TABLE_PREVIEW.into()),
    }
}

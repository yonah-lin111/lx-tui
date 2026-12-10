//! 运行中 Agent 窗格会话自动匹配与切会话防串号算法（纯函数、无 IO）。

use std::collections::{HashMap, HashSet};

use crate::detect::AgentKind;
use crate::tiling::PaneId;

use super::{AgentSessionSummary, parse_session_from_argv};

/// 单个窗格的会话探测输入快照。
#[derive(Debug, Clone)]
pub struct PaneProbeInput {
    pub pane_id: PaneId,
    pub kind: AgentKind,
    pub pid: Option<u32>,
    pub argv: Vec<String>,
    pub osc_title: Option<String>,
    /// 本轮前终端 OSC 标题从具体会话标题回落到默认品牌/空标题（如 `/new`、`/clear`）。
    pub osc_reset_to_default: bool,
    pub is_focused: bool,
    pub is_working: bool,
    /// 自上次后台会话同步以来，是否曾观测到该窗格进入过 `Working` 态（捕获 <1.5s 短轮次，同时屏蔽从未工作过的空闲新窗格）。
    pub was_working_since_sync: bool,
    pub current_session_id: Option<String>,
    pub current_title: Option<String>,
    /// 当前绑定是否由用户手动指定（保护不被 Level 3 启发式覆盖）。
    pub manual: bool,
    /// 本进程已经消费过的 `(pid, argv_session_id)`：防止用户切走会话后被静态启动参数拉回。
    pub consumed_argv_session: Option<(u32, String)>,
}

/// 匹配器产出的单个窗格绑定更新指令。
///
/// `session_id = Some(id)` 表示绑定或刷新会话；`session_id = None` 表示显式解绑当前会话
/// （例如外部 Agent 执行 `/new` 后 OSC 标题从具体会话名回落为默认品牌标题）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBindingUpdate {
    pub pane_id: PaneId,
    pub kind: AgentKind,
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub expected_pid: Option<u32>,
    pub mark_argv_consumed: Option<(u32, String)>,
}

/// 归一化终端 OSC 标题（剥离常见 Agent 前缀与状态饰符）。
pub fn normalize_osc_title(kind: AgentKind, raw: &str) -> Option<String> {
    let mut text = raw.trim();
    if text.is_empty() {
        return None;
    }
    match kind {
        AgentKind::OpenCode => {
            for prefix in [
                "OC | ",
                "OC|",
                "OpenCode - ",
                "OpenCode · ",
                "opencode - ",
                "opencode · ",
            ] {
                if let Some(rest) = text.strip_prefix(prefix) {
                    text = rest.trim();
                    break;
                }
            }
            if matches!(text, "OpenCode" | "opencode" | "OC") {
                return None;
            }
        }
        AgentKind::Claude => {
            for prefix in ["Claude Code - ", "Claude - ", "claude - "] {
                if let Some(rest) = text.strip_prefix(prefix) {
                    text = rest.trim();
                    break;
                }
            }
            let first = text.chars().next();
            if first.is_some_and(|ch| matches!(ch, '✳' | '⠐' | '⠂' | '⠄' | '⠋'..='⣿')) {
                text = text[first.map(char::len_utf8).unwrap_or(0)..].trim();
            }
            if matches!(text, "Claude" | "Claude Code" | "claude") {
                return None;
            }
        }
        AgentKind::Codex => {
            for prefix in ["Codex - ", "codex - "] {
                if let Some(rest) = text.strip_prefix(prefix) {
                    text = rest.trim();
                    break;
                }
            }
            if matches!(text, "Codex" | "codex") {
                return None;
            }
        }
        AgentKind::Antigravity => {
            for prefix in ["Antigravity - ", "agy - "] {
                if let Some(rest) = text.strip_prefix(prefix) {
                    text = rest.trim();
                    break;
                }
            }
            if matches!(text, "Antigravity" | "agy") {
                return None;
            }
        }
        AgentKind::Lx => {
            if let Some((_, rest)) = text.split_once(" · ") {
                text = rest.trim();
            } else {
                return None;
            }
        }
    }
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

fn title_match_tier(session_title: Option<&str>, osc_norm: &str) -> u8 {
    let Some(raw) = session_title else {
        return 0;
    };
    let s_norm: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if s_norm.is_empty() {
        return 0;
    }
    if s_norm == osc_norm {
        return 2;
    }
    if strip_truncation_ellipsis(osc_norm).is_some_and(|prefix| s_norm == prefix) {
        return 1;
    }
    0
}

fn strip_truncation_ellipsis(text: &str) -> Option<&str> {
    text.strip_suffix('…')
        .or_else(|| text.strip_suffix("..."))
        .map(str::trim_end)
        .filter(|prefix| !prefix.is_empty())
}

fn prefix_long_enough(prefix: &str, truncated_with_ellipsis: bool) -> bool {
    if prefix.chars().count() >= 12 {
        return true;
    }
    // 被 Agent/终端按显示宽度截断并带省略号的 CJK 标题（如 6~11 个汉字 + `…`）按显示宽度达 12 列即放行。
    truncated_with_ellipsis && unicode_width::UnicodeWidthStr::width(prefix) >= 12
}

fn title_matches(session_title: Option<&str>, osc_norm: &str) -> bool {
    let Some(raw) = session_title else {
        return false;
    };
    let s_norm: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if s_norm.is_empty() {
        return false;
    }
    if s_norm == osc_norm {
        return true;
    }
    // 仅对终端/Agent 产出的 `osc_norm` 剥离截断省略号（数据库标题不追加省略号，字面 `...` 不得误剥）。
    if let Some(osc_prefix) = strip_truncation_ellipsis(osc_norm) {
        if s_norm == osc_prefix {
            return true;
        }
        return prefix_long_enough(osc_prefix, true) && s_norm.starts_with(osc_prefix);
    }
    let osc_chars = osc_norm.chars().count();
    let s_chars = s_norm.chars().count();
    (osc_chars >= 12 && s_norm.starts_with(osc_norm))
        || (s_chars >= 12 && osc_norm.starts_with(&s_norm))
}

fn lookup_title(sessions: &[AgentSessionSummary], session_id: &str) -> Option<String> {
    sessions
        .iter()
        .find(|s| s.id == session_id)
        .and_then(|s| s.title.clone())
}

/// 在同一 `(workspace_cwd, kind)` 内执行分级会话匹配与同工作区防串号去重。
///
/// - Level 1: `claude` PID 精确映射 / 一次性 `argv` 启动参数锚定（含 `Lx --session`）
/// - Level 2: 终端 OSC 标题匹配（运行中切会话主路径，跳过 `Lx`，优先未占用会话）
/// - Level 3: 活跃时间严格递增事件归属（仅限外部 CLI Agent 且仅归属正在或本轮刚结束 `Working` 的活跃窗格）
pub fn match_workspace_sessions(
    panes: &[PaneProbeInput],
    sessions: &[AgentSessionSummary],
    claude_pid_sessions: &HashMap<u32, String>,
    pre_claimed: &HashSet<String>,
    last_seen_activity_ts: &mut Option<i64>,
) -> Vec<SessionBindingUpdate> {
    if panes.is_empty() {
        return Vec::new();
    }

    let mut updates = Vec::new();
    let mut resolved_panes: HashSet<PaneId> = HashSet::new();
    let mut claimed_sessions: HashSet<String> = pre_claimed.clone();

    // Level 1: PID 精确源与一次性 argv 锚定。
    for pane in panes {
        if pane.kind == AgentKind::Claude
            && let Some(pid) = pane.pid
            && let Some(pid_session) = claude_pid_sessions.get(&pid)
        {
            claimed_sessions.insert(pid_session.clone());
            resolved_panes.insert(pane.pane_id);
            let session_changed = pane.current_session_id.as_deref() != Some(pid_session.as_str());
            // 切换到新会话时严禁继承上一会话的旧标题，兼容新会话尚无 title（返回 None）。
            let title = if session_changed {
                lookup_title(sessions, pid_session)
            } else {
                lookup_title(sessions, pid_session).or_else(|| pane.current_title.clone())
            };
            if session_changed || (title.is_some() && title != pane.current_title) {
                updates.push(SessionBindingUpdate {
                    pane_id: pane.pane_id,
                    kind: pane.kind,
                    session_id: Some(pid_session.clone()),
                    title,
                    expected_pid: pane.pid,
                    mark_argv_consumed: None,
                });
            }
            continue;
        }

        if let Some(pid) = pane.pid
            && let Some(argv_id) = parse_session_from_argv(pane.kind, &pane.argv)
        {
            let already_consumed = pane
                .consumed_argv_session
                .as_ref()
                .is_some_and(|(prev_pid, prev_id)| *prev_pid == pid && *prev_id == argv_id);
            if !already_consumed {
                claimed_sessions.insert(argv_id.clone());
                resolved_panes.insert(pane.pane_id);
                let session_changed = pane.current_session_id.as_deref() != Some(argv_id.as_str());
                let title = if session_changed {
                    lookup_title(sessions, &argv_id)
                } else {
                    lookup_title(sessions, &argv_id).or_else(|| pane.current_title.clone())
                };
                updates.push(SessionBindingUpdate {
                    pane_id: pane.pane_id,
                    kind: pane.kind,
                    session_id: Some(argv_id.clone()),
                    title,
                    expected_pid: pane.pid,
                    mark_argv_consumed: Some((pid, argv_id)),
                });
            }
        }
    }

    // Level 2: 终端 OSC 标题精确匹配（Lx 由实时 OSC 777;lx-session 驱动，严禁走标题启发式）。
    for pane in panes {
        if resolved_panes.contains(&pane.pane_id) || pane.kind == AgentKind::Lx {
            continue;
        }
        let Some(osc_norm) = pane
            .osc_title
            .as_deref()
            .and_then(|t| normalize_osc_title(pane.kind, t))
        else {
            // 外部 Agent 终端标题从具体会话标题回落到默认品牌/空标题（如 `/new`、`/clear`）：
            // 直接解绑旧会话，使侧栏立即回退 `(no title)`，避免残留旧标题或 `Restart` 拉回旧会话。
            if pane.osc_reset_to_default && pane.current_session_id.is_some() {
                resolved_panes.insert(pane.pane_id);
                updates.push(SessionBindingUpdate {
                    pane_id: pane.pane_id,
                    kind: pane.kind,
                    session_id: None,
                    title: None,
                    expected_pid: pane.pid,
                    mark_argv_consumed: None,
                });
            }
            continue;
        };

        let mut candidates: Vec<&AgentSessionSummary> = sessions
            .iter()
            .filter(|s| title_matches(s.title.as_deref(), &osc_norm))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        // 优先：未被同工作区其他窗格占用 > 精确标题/去省略号精确匹配 > 当前已绑定会话 > 最近活跃时间。
        candidates.sort_by(|a, b| {
            let a_tier = title_match_tier(a.title.as_deref(), &osc_norm);
            let b_tier = title_match_tier(b.title.as_deref(), &osc_norm);
            let a_current = pane.current_session_id.as_deref() == Some(a.id.as_str());
            let b_current = pane.current_session_id.as_deref() == Some(b.id.as_str());
            let a_available = !claimed_sessions.contains(&a.id) || a_current;
            let b_available = !claimed_sessions.contains(&b.id) || b_current;
            b_available
                .cmp(&a_available)
                .then_with(|| b_tier.cmp(&a_tier))
                .then_with(|| b_current.cmp(&a_current))
                .then_with(|| b.activity_ts_ms().cmp(&a.activity_ts_ms()))
        });
        let matched = candidates[0];
        if claimed_sessions.contains(&matched.id)
            && pane.current_session_id.as_deref() != Some(matched.id.as_str())
        {
            continue;
        }
        claimed_sessions.insert(matched.id.clone());
        resolved_panes.insert(pane.pane_id);

        if pane.current_session_id.as_deref() != Some(matched.id.as_str())
            || (matched.title.is_some() && matched.title != pane.current_title)
        {
            updates.push(SessionBindingUpdate {
                pane_id: pane.pane_id,
                kind: pane.kind,
                session_id: Some(matched.id.clone()),
                title: matched.title.clone(),
                expected_pid: pane.pid,
                mark_argv_consumed: None,
            });
        }
    }

    // Lx 永不走精确 ID 标题刷新或 Level 3 时间增量猜测。
    if panes.iter().all(|p| p.kind == AgentKind::Lx) {
        return updates;
    }

    // Level 2.5: 对未在 Level 1/2 解析、但已绑定精确 `session_id` 的外部 CLI Agent 窗格刷新异步标题
    //（不改变 `session_id`，零串号风险），同时记入已占用集合供 Level 3 避让。
    for pane in panes {
        if resolved_panes.contains(&pane.pane_id) {
            continue;
        }
        let Some(sid) = pane.current_session_id.as_ref() else {
            continue;
        };
        claimed_sessions.insert(sid.clone());
        if pane.kind == AgentKind::Lx {
            continue;
        }
        let new_title = lookup_title(sessions, sid);
        if new_title.is_some() && new_title != pane.current_title {
            updates.push(SessionBindingUpdate {
                pane_id: pane.pane_id,
                kind: pane.kind,
                session_id: Some(sid.clone()),
                title: new_title,
                expected_pid: pane.pid,
                mark_argv_consumed: None,
            });
        }
    }

    // Level 3: 活跃时间增量追踪（仅允许归属到真正在工作或本轮刚结束工作的活跃窗格，绝不盲绑空闲新窗格）。
    let max_ts = sessions
        .iter()
        .map(AgentSessionSummary::activity_ts_ms)
        .max()
        .unwrap_or(0);
    let Some(prev_ts) = *last_seen_activity_ts else {
        *last_seen_activity_ts = Some(max_ts);
        return updates;
    };
    if max_ts <= prev_ts {
        return updates;
    }

    let unresolved: Vec<&PaneProbeInput> = panes
        .iter()
        .filter(|p| p.kind != AgentKind::Lx && !resolved_panes.contains(&p.pane_id) && !p.manual)
        .collect();
    if unresolved.is_empty() {
        *last_seen_activity_ts = Some(max_ts);
        return updates;
    }

    // 归属仲裁：仅当本同步窗口内活跃窗格（正在工作或本轮刚结束工作）唯一时允许归属；
    // 多路并发活跃时禁止串号：若仍有窗格正在工作则保留时间戳待后续消歧，否则推进时间戳但不绑定。
    let active_in_window: Vec<&PaneProbeInput> = unresolved
        .iter()
        .copied()
        .filter(|p| p.is_working || p.was_working_since_sync)
        .collect();
    let working_now_any = active_in_window.iter().any(|p| p.is_working);
    let target = match active_in_window.as_slice() {
        [only] => Some(*only),
        [] => None,
        _ => {
            if working_now_any {
                return updates;
            }
            None
        }
    };

    *last_seen_activity_ts = Some(max_ts);

    let Some(pane) = target else {
        return updates;
    };
    let Some(newest) = sessions
        .iter()
        .filter(|s| s.activity_ts_ms() > prev_ts)
        .filter(|s| {
            !claimed_sessions.contains(&s.id)
                || pane.current_session_id.as_deref() == Some(s.id.as_str())
        })
        .max_by_key(|s| s.activity_ts_ms())
    else {
        return updates;
    };

    if pane.current_session_id.as_deref() != Some(newest.id.as_str())
        || (newest.title.is_some() && newest.title != pane.current_title)
    {
        if let Some(existing) = updates.iter_mut().find(|u| u.pane_id == pane.pane_id) {
            existing.session_id = Some(newest.id.clone());
            existing.title = newest.title.clone();
        } else {
            updates.push(SessionBindingUpdate {
                pane_id: pane.pane_id,
                kind: pane.kind,
                session_id: Some(newest.id.clone()),
                title: newest.title.clone(),
                expected_pid: pane.pid,
                mark_argv_consumed: None,
            });
        }
    }

    updates
}

#[cfg(test)]
mod tests;

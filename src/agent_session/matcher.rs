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
    pub is_focused: bool,
    pub is_working: bool,
    pub current_session_id: Option<String>,
    pub current_title: Option<String>,
    /// 当前绑定是否由用户手动指定（保护不被 Level 3 启发式覆盖）。
    pub manual: bool,
    /// 本进程已经消费过的 `(pid, argv_session_id)`：防止用户切走会话后被静态启动参数拉回。
    pub consumed_argv_session: Option<(u32, String)>,
}

/// 匹配器产出的单个窗格绑定更新指令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBindingUpdate {
    pub pane_id: PaneId,
    pub kind: AgentKind,
    pub session_id: String,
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

fn title_exact_matches(session_title: Option<&str>, osc_norm: &str) -> bool {
    let Some(raw) = session_title else {
        return false;
    };
    let s_norm: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    !s_norm.is_empty() && s_norm == osc_norm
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
    // 终端可能截断超长 OSC 标题；至少 12 个字符时允许前缀匹配。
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

/// 在同一 `(workspace_cwd, kind)` 内执行 4 级会话匹配与同工作区防串号去重。
///
/// - Level 1: `claude` PID 精确映射 / 一次性 `argv` 启动参数锚定
/// - Level 2: 终端 OSC 标题匹配（运行中切会话主路径，优先未占用会话）
/// - Level 3: 活跃时间严格递增事件归属（冷启动先记录基线、绝不盲绑旧会话）
pub fn match_workspace_sessions(
    panes: &[PaneProbeInput],
    sessions: &[AgentSessionSummary],
    claude_pid_sessions: &HashMap<u32, String>,
    last_seen_activity_ts: &mut Option<i64>,
) -> Vec<SessionBindingUpdate> {
    if panes.is_empty() {
        return Vec::new();
    }

    let mut updates = Vec::new();
    let mut resolved_panes: HashSet<PaneId> = HashSet::new();
    let mut claimed_sessions: HashSet<String> = HashSet::new();

    // Level 1: PID 精确源与一次性 argv 锚定。
    for pane in panes {
        if pane.kind == AgentKind::Claude
            && let Some(pid) = pane.pid
            && let Some(pid_session) = claude_pid_sessions.get(&pid)
        {
            claimed_sessions.insert(pid_session.clone());
            resolved_panes.insert(pane.pane_id);
            let title = lookup_title(sessions, pid_session).or_else(|| pane.current_title.clone());
            if pane.current_session_id.as_deref() != Some(pid_session.as_str())
                || (title.is_some() && title != pane.current_title)
            {
                updates.push(SessionBindingUpdate {
                    pane_id: pane.pane_id,
                    kind: pane.kind,
                    session_id: pid_session.clone(),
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
                let title = lookup_title(sessions, &argv_id).or_else(|| pane.current_title.clone());
                updates.push(SessionBindingUpdate {
                    pane_id: pane.pane_id,
                    kind: pane.kind,
                    session_id: argv_id.clone(),
                    title,
                    expected_pid: pane.pid,
                    mark_argv_consumed: Some((pid, argv_id)),
                });
            }
        }
    }

    // Level 2: 终端 OSC 标题精确匹配（支持运行中切会话自动跟随改绑）。
    for pane in panes {
        if resolved_panes.contains(&pane.pane_id) {
            continue;
        }
        let Some(osc_norm) = pane
            .osc_title
            .as_deref()
            .and_then(|t| normalize_osc_title(pane.kind, t))
        else {
            continue;
        };

        let mut candidates: Vec<&AgentSessionSummary> = sessions
            .iter()
            .filter(|s| title_matches(s.title.as_deref(), &osc_norm))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        // 优先：精确标题 > 未被同工作区其他窗格占用 > 当前已绑定会话 > 最近活跃时间。
        candidates.sort_by(|a, b| {
            let a_exact = title_exact_matches(a.title.as_deref(), &osc_norm);
            let b_exact = title_exact_matches(b.title.as_deref(), &osc_norm);
            let a_unclaimed = !claimed_sessions.contains(&a.id);
            let b_unclaimed = !claimed_sessions.contains(&b.id);
            let a_current = pane.current_session_id.as_deref() == Some(a.id.as_str());
            let b_current = pane.current_session_id.as_deref() == Some(b.id.as_str());
            b_exact
                .cmp(&a_exact)
                .then_with(|| b_unclaimed.cmp(&a_unclaimed))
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
                session_id: matched.id.clone(),
                title: matched.title.clone(),
                expected_pid: pane.pid,
                mark_argv_consumed: None,
            });
        }
    }

    // 将其余已绑定但尚未被占用的当前会话也记入已占用集合，供 Level 3 避让。
    for pane in panes {
        if !resolved_panes.contains(&pane.pane_id)
            && let Some(id) = pane.current_session_id.as_ref()
        {
            claimed_sessions.insert(id.clone());
        }
    }

    // Level 3: 活跃时间增量追踪（冷启动先建立基线 `Some(max_ts)`，不盲绑旧历史；空目录建 `Some(0)`）。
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
        .filter(|p| !resolved_panes.contains(&p.pane_id) && !p.manual)
        .collect();
    if unresolved.is_empty() {
        *last_seen_activity_ts = Some(max_ts);
        return updates;
    }

    // 选出刚刚活跃且尚未被同工作区其他窗格占用的最新会话。
    let Some(newest) = sessions
        .iter()
        .filter(|s| s.activity_ts_ms() > prev_ts)
        .filter(|s| {
            !claimed_sessions.contains(&s.id)
                || (unresolved.len() == 1
                    && unresolved[0].current_session_id.as_deref() == Some(s.id.as_str()))
        })
        .max_by_key(|s| s.activity_ts_ms())
    else {
        *last_seen_activity_ts = Some(max_ts);
        return updates;
    };

    // 优先尚未绑定任何会话的空闲新窗格，避免已绑定窗格抢夺兄弟窗格的新建会话。
    let unassigned: Vec<&PaneProbeInput> = unresolved
        .iter()
        .copied()
        .filter(|p| p.current_session_id.is_none())
        .collect();
    let pool = if !unassigned.is_empty() {
        unassigned
    } else {
        unresolved
    };

    // 归属仲裁：唯一候选窗格 > 唯一 working 窗格（多路 working 并发时严格不动）> 唯一 focused 窗格。
    let target = if panes.len() == 1 && pool.len() == 1 {
        Some(pool[0])
    } else {
        let working: Vec<&PaneProbeInput> = pool.iter().copied().filter(|p| p.is_working).collect();
        if working.len() > 1 {
            // 多路同时 working 且无标题/PID 区分：存在并发歧义，保持不动且不吞掉时间戳。
            return updates;
        } else if working.len() == 1 {
            Some(working[0])
        } else {
            let focused: Vec<&PaneProbeInput> =
                pool.iter().copied().filter(|p| p.is_focused).collect();
            match focused.as_slice() {
                [only] => Some(*only),
                _ => None,
            }
        }
    };

    *last_seen_activity_ts = Some(max_ts);

    if let Some(pane) = target
        && (pane.current_session_id.as_deref() != Some(newest.id.as_str())
            || (newest.title.is_some() && newest.title != pane.current_title))
    {
        updates.push(SessionBindingUpdate {
            pane_id: pane.pane_id,
            kind: pane.kind,
            session_id: newest.id.clone(),
            title: newest.title.clone(),
            expected_pid: pane.pid,
            mark_argv_consumed: None,
        });
    }

    updates
}

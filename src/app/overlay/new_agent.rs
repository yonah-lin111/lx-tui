//! 侧栏 Agents「New agent」单选模态弹窗状态与模糊过滤。

use std::path::Path;

use crate::detect::InstalledAgent;

use super::TextInput;

/// 侧栏 Agents：选择已安装的 CLI Agent 新建标签。
///
/// 候选在打开时按 PATH 扫描结果快照，弹窗存续期间不重新扫描；目标工作区随菜单固定。
#[derive(Debug)]
pub struct NewAgentDialog {
    pub workspace: usize,
    pub agents: Vec<InstalledAgent>,
    /// 搜索输入；空串显示全部候选。
    pub query: TextInput,
    /// 当前高亮行（`filtered_indices` 中的下标）；空列表时为 0 且不指向任何条目。
    pub selected: usize,
    /// 滚轮/滚动条滚动后的显式窗口起点；键盘移动、点选或改搜索词后清空。
    pub viewport: Option<usize>,
}

impl NewAgentDialog {
    /// 构造弹窗：默认高亮第一项。
    pub fn new(workspace: usize, agents: Vec<InstalledAgent>) -> Self {
        Self {
            workspace,
            agents,
            query: TextInput::new(String::new()),
            selected: 0,
            viewport: None,
        }
    }

    /// 搜索命中的候选下标：对全部启动别名与可执行文件名做分层模糊打分，
    /// 按得分降序排列，同分保持原安装顺序；空查询保持原始顺序。
    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.text().trim().to_lowercase();
        if query.is_empty() {
            return (0..self.agents.len()).collect();
        }
        let mut scored: Vec<(usize, u32)> = self
            .agents
            .iter()
            .enumerate()
            .filter_map(|(index, agent)| {
                agent_match_score(agent, &query).map(|score| (index, score))
            })
            .collect();
        scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        scored.into_iter().map(|(index, _)| index).collect()
    }

    /// 搜索词变更后重置高亮到过滤结果首行，并恢复窗口自动跟随。
    pub fn normalize_selection(&mut self) {
        self.selected = 0;
        self.viewport = None;
    }

    /// 当前高亮的候选；空列表或无匹配返回 None。
    pub fn selected_agent(&self) -> Option<&InstalledAgent> {
        let index = *self.filtered_indices().get(self.selected)?;
        self.agents.get(index)
    }

    /// 按步长移动高亮（钳制，不循环）；返回是否变化。
    pub fn move_selection(&mut self, delta: isize) -> bool {
        let len = self.filtered_indices().len();
        if len == 0 {
            self.viewport = None;
            return false;
        }
        let last = len - 1;
        let next = if delta.is_negative() {
            self.selected.min(last).saturating_sub(delta.unsigned_abs())
        } else {
            self.selected
                .min(last)
                .saturating_add(delta.unsigned_abs())
                .min(last)
        };
        let moved = next != self.selected || self.viewport.is_some();
        self.selected = next;
        self.viewport = None;
        moved
    }

    /// 选中一行（越界忽略）；返回是否变化。
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.filtered_indices().len() {
            return false;
        }
        let changed = index != self.selected || self.viewport.is_some();
        self.selected = index;
        self.viewport = None;
        changed
    }

    /// 滚轮滚动过滤列表视口（高亮不变，越界钳制）；返回是否变化。
    pub fn scroll_viewport(&mut self, delta: isize, start: usize, visible: usize) -> bool {
        let visible = visible.max(1);
        let max_start = self.filtered_indices().len().saturating_sub(visible);
        let current = self.viewport.unwrap_or(start).min(max_start);
        let next = (current as isize + delta).clamp(0, max_start as isize) as usize;
        if next == current && self.viewport.is_some() {
            return false;
        }
        self.viewport = Some(next);
        next != current
    }

    /// 直接设置列表视口起点（滚动条点击/拖拽）；返回是否变化。
    pub fn set_viewport(&mut self, offset: usize, visible: usize) -> bool {
        let visible = visible.max(1);
        let max_start = self.filtered_indices().len().saturating_sub(visible);
        let next = offset.min(max_start);
        if self.viewport == Some(next) {
            return false;
        }
        self.viewport = Some(next);
        true
    }
}

/// 从启动命令中提取用于模糊匹配的命令名（剥离外层引号、参数与父目录路径）。
///
/// 例如：`'/Users/yonah/projects/agent/lx-tui/target/debug/lx-tui' chat` → `lx-tui`；
/// `opencode2` → `opencode2`。
fn command_match_target(command: &str) -> &str {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return "";
    }
    let first = if let Some(rest) = trimmed.strip_prefix('\'') {
        rest.split_once('\'').map_or(rest, |(head, _)| head)
    } else if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split_once('"').map_or(rest, |(head, _)| head)
    } else {
        trimmed.split_whitespace().next().unwrap_or(trimmed)
    };
    Path::new(first)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(first)
}

/// 计算单个已安装 Agent 相对小写查询词的最高模糊得分；未命中返回 None。
fn agent_match_score(agent: &InstalledAgent, query: &str) -> Option<u32> {
    let mut best: Option<u32> = None;
    for (idx, name) in crate::detect::launch_names(agent.kind).iter().enumerate() {
        let lower = name.to_lowercase();
        if let Some(score) = fuzzy_field_score(&lower, query) {
            // 主名称（index 0）在完全同分时略优于次级别名（+1 tie-breaker）。
            let adjusted = if idx == 0 {
                score.saturating_add(1)
            } else {
                score
            };
            best = Some(best.map_or(adjusted, |cur| cur.max(adjusted)));
        }
    }
    let cmd = command_match_target(&agent.command).to_lowercase();
    if !cmd.is_empty()
        && let Some(score) = fuzzy_field_score(&cmd, query)
    {
        let adjusted = score.saturating_add(1);
        best = Some(best.map_or(adjusted, |cur| cur.max(adjusted)));
    }
    best
}

/// 单个小写目标串的分层模糊打分：精确 > 前缀 > 连续子串 > 有序子序列（紧密度 + 词边界加权）。
fn fuzzy_field_score(target: &str, query: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(100);
    }
    if target == query {
        return Some(5_000);
    }
    if target.starts_with(query) {
        let tail_penalty = u32::try_from(target.len().saturating_sub(query.len()))
            .unwrap_or(u32::MAX)
            .min(500);
        return Some(4_000 - tail_penalty);
    }
    if let Some(pos) = target.find(query) {
        let pos_penalty = u32::try_from(pos).unwrap_or(u32::MAX).min(500);
        return Some(3_000 - pos_penalty);
    }
    let (span, boundary_hits) = subsequence_metrics(target, query)?;
    let span_penalty = u32::try_from(span).unwrap_or(u32::MAX).saturating_mul(10);
    let boundary_bonus = u32::try_from(boundary_hits)
        .unwrap_or(u32::MAX)
        .saturating_mul(40);
    Some(
        2_000_u32
            .saturating_add(boundary_bonus)
            .saturating_sub(span_penalty)
            .clamp(100, 2_490),
    )
}

/// 有序子序列匹配：返回 `(匹配字符跨度 span, 命中词边界次数)`；不匹配返回 None。
///
/// 词边界定义为首字符或紧跟 `-` / `_` 之后的字符（例如 `open-code` 的 `o`/`c`、`lx-tui` 的 `l`/`t`）。
fn subsequence_metrics(target: &str, query: &str) -> Option<(usize, usize)> {
    let mut query_chars = query.chars();
    let mut current = query_chars.next()?;
    let mut start = None;
    let mut boundary_hits = 0usize;
    let mut prev: Option<char> = None;

    for (pos, ch) in target.chars().enumerate() {
        if ch == current {
            let start_pos = *start.get_or_insert(pos);
            if prev.is_none_or(|p| p == '-' || p == '_') {
                boundary_hits += 1;
            }
            match query_chars.next() {
                Some(next) => current = next,
                None => return Some((pos - start_pos + 1, boundary_hits)),
            }
        }
        prev = Some(ch);
    }
    None
}

#[cfg(test)]
mod tests;

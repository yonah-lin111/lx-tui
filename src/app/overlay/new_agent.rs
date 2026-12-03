//! 侧栏 Agents「New agent」单选模态弹窗状态与模糊过滤。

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
    /// 滚轮/滚动条滚动后的显式窗口起点；键盘移动或改搜索词后清空。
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

    /// 选中一行（越界忽略）；保留鼠标滚动视口以免双击跳行，返回是否变化。
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.filtered_indices().len() {
            return false;
        }
        let changed = index != self.selected;
        self.selected = index;
        changed
    }

    /// 滚轮滚动过滤列表视口（高亮不变，越界钳制）；返回是否变化。
    pub fn scroll_viewport(&mut self, delta: isize, start: usize, visible: usize) -> bool {
        let visible = visible.max(1);
        let max_start = self.filtered_indices().len().saturating_sub(visible);
        if max_start == 0 && self.viewport.is_none() {
            return false;
        }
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

/// 解码命令行的首个 shell token（支持单引号内 `'\''` 拼接与双引号内 `\"` 转义，保留 Windows 反斜杠）。
fn decode_first_shell_token(command: &str) -> String {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let mut chars = trimmed.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;

    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                out.push(ch);
            }
        } else if in_double {
            if ch == '\\' && chars.peek() == Some(&'"') {
                chars.next();
                out.push('"');
            } else if ch == '"' {
                in_double = false;
            } else {
                out.push(ch);
            }
        } else if ch.is_whitespace() {
            break;
        } else if ch == '\'' {
            in_single = true;
        } else if ch == '"' {
            in_double = true;
        } else if ch == '\\'
            && let Some(&next) = chars.peek()
            && (next == '\'' || next == '"' || next.is_whitespace())
        {
            chars.next();
            out.push(next);
        } else {
            out.push(ch);
        }
    }
    out
}

/// 从启动命令中提取用于模糊匹配的命令名（解码外层引号、剥离参数、跨平台父目录与 Windows 可执行后缀）。
///
/// 例如：`'/Users/yonah/projects/agent/lx-tui/target/debug/lx-tui' chat` → `lx-tui`；
/// `"C:\Program Files\lx\lx-tui.exe" chat` → `lx-tui`；`"/usr/bin/"` → `""`。
fn command_match_target(command: &str) -> String {
    let token = decode_first_shell_token(command);
    if token.is_empty() || token.ends_with(['/', '\\']) {
        return String::new();
    }
    let basename = token.rsplit(['/', '\\']).next().unwrap_or("");
    if basename.is_empty() {
        return String::new();
    }
    let lower = basename.to_ascii_lowercase();
    let stem = [".exe", ".cmd", ".bat", ".ps1"]
        .iter()
        .find_map(|ext| {
            lower
                .ends_with(ext)
                .then(|| basename.get(..basename.len().saturating_sub(ext.len())))
                .flatten()
        })
        .unwrap_or(basename);
    stem.to_string()
}

/// 计算单个已安装 Agent 相对小写查询词的最高模糊得分；未命中返回 None。
fn agent_match_score(agent: &InstalledAgent, query: &str) -> Option<u32> {
    if !query.contains(char::is_whitespace) {
        return single_token_agent_score(agent, query);
    }
    if let Some(full) = single_token_agent_score(agent, query) {
        return Some(full);
    }
    let mut total: u64 = 0;
    let mut count: u64 = 0;
    for token in query.split_whitespace() {
        let score = single_token_agent_score(agent, token)?;
        total += u64::from(score);
        count += 1;
    }
    if count == 0 {
        return None;
    }
    let avg = total / count;
    // 略低于单串精确（5_000）与前缀（3_500..=4_000），保证整串精确或前缀命中在同分时占优。
    let scaled = u32::try_from((avg * 2) / 3).unwrap_or(u32::MAX);
    Some(scaled.max(100))
}

/// 单个查询词元对 Agent 全部候选名与实际命令名的最高得分。
fn single_token_agent_score(agent: &InstalledAgent, query: &str) -> Option<u32> {
    let mut best: Option<u32> = None;
    for (idx, name) in crate::detect::launch_names(agent.kind).iter().enumerate() {
        let lower = name.to_lowercase();
        if let Some(score) = fuzzy_field_score(&lower, query) {
            // 主名称（index 0）+2、实际命令名 +1、次级别名 +0，避免主别名与命令同分冲突。
            let tie = if idx == 0 { 2 } else { 0 };
            let adjusted = score.saturating_add(tie);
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

/// 单个小写目标串的分层模糊打分：精确 > 前缀 > 连续子串 > `fuzzy_score` 词边界回溯最优子序列。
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
    let score = crate::app::markdown::fuzzy::fuzzy_score(query, target)?;
    let scaled = 100 + (score.clamp(0.0, 1.0) * 2_390.0).round() as u32;
    Some(scaled.clamp(100, 2_490))
}

#[cfg(test)]
mod tests;

//! `edit` 补丁块定位与四级安全匹配引擎：
//!
//! 1. **正序优先**（对齐 Codex `apply_patch`）：优先按补丁声明顺序单调向前搜索，确保重复文本
//!    与链式编辑（后块匹配前块插入的新行）行为与模型训练分布一致；
//! 2. **乱序独立回退**：当多块补丁因顺序倒挂在正序路径上出现 `PatchContextMismatch` 时，回退到
//!    基于原文件的全局唯一不重叠定位，校验区间互不重叠后按行号倒序应用；
//! 3. **四级安全放宽**：精确 → 忽略行尾空白（`trim_end`）→ 忽略首尾空白（`trim`）→
//!    Unicode 标点 ASCII 归一化，每级都要求在搜索范围内恰好唯一匹配；
//! 4. **可操作错误提示**：失配时附带失败块序号、特征预览行与前置命中行提示。

use std::path::Path;

use super::super::patch::{Block, BodyLineKind};
use super::super::path;
use super::super::types::{ToolErrorCode, ToolFailure, ToolResult};
use super::diagnostics::{format_closest_mismatch, format_multi_match_preview, normalize_unicode};

/// Unified diff `line_hint` 安全消歧窗口（行数）。
const LINE_HINT_DISAMBIGUATION_WINDOW: usize = 30;

/// 四级递进匹配严格度（严格优先，首个唯一命中的级别胜出）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatchTier {
    Exact,
    Rstrip,
    TrimBoth,
    NormalizedUnicode,
}

const ALL_TIERS: [MatchTier; 4] = [
    MatchTier::Exact,
    MatchTier::Rstrip,
    MatchTier::TrimBoth,
    MatchTier::NormalizedUnicode,
];

/// 应用全部 `@@` 块到行集合；返回更新后的行。
pub(super) fn apply_blocks(
    lines: &[String],
    blocks: &[Block],
    target: &Path,
) -> ToolResult<Vec<String>> {
    match try_apply_sequential(lines, blocks, target) {
        Ok(updated) => Ok(updated),
        Err(first_err)
            if first_err.code == ToolErrorCode::PatchContextMismatch && blocks.len() > 1 =>
        {
            match try_apply_unordered(lines, blocks, target) {
                Ok(updated) => Ok(updated),
                Err(UnorderedFailure::Overlap(err)) => Err(err),
                Err(UnorderedFailure::Locate) => Err(first_err),
            }
        }
        Err(err) => Err(err),
    }
}

/// 路径 1：按补丁出现顺序单调向前匹配并原地修改（支持后块命中前块插入的新行）。
fn try_apply_sequential(
    lines: &[String],
    blocks: &[Block],
    target: &Path,
) -> ToolResult<Vec<String>> {
    let mut current: Vec<String> = lines.to_vec();
    let mut search_start = 0usize;
    let mut line_delta: isize = 0;
    for (idx, block) in blocks.iter().enumerate() {
        let adjusted_hint = block
            .line_hint
            .map(|hint| hint.saturating_add_signed(line_delta));
        let (position, old_lines, new_lines) = locate_and_prepare_block(
            &current,
            block,
            search_start,
            target,
            idx + 1,
            adjusted_hint,
        )?;
        let inserted = new_lines.len();
        // 追加到文件末尾的纯插入不移动搜索游标（与 codex 一致：空 `old_lines` 时保持
        // `line_index` 不变），否则排在它之后的块会从文件末尾之外开始搜索。
        let appended_tail = old_lines.is_empty() && position == current.len();
        current.splice(position..position + old_lines.len(), new_lines);
        if !appended_tail {
            search_start = position + inserted;
            if let (Ok(ins), Ok(rem)) =
                (isize::try_from(inserted), isize::try_from(old_lines.len()))
            {
                line_delta = line_delta.saturating_add(ins - rem);
            }
        }
    }
    Ok(current)
}

/// 定位单个 hunk；若匹配失败且 `old_lines` 以表示末尾换行的单个空行结尾，
/// 参考 Codex `file_update.rs` 剥离该尾随空行后重试一次。
fn locate_and_prepare_block(
    lines: &[String],
    block: &Block,
    search_start: usize,
    target: &Path,
    hunk_num: usize,
    line_hint: Option<usize>,
) -> ToolResult<(usize, Vec<String>, Vec<String>)> {
    let old_lines = block_old_lines(block);
    let new_lines = block_new_lines(block);
    match locate_block_with_hint(lines, block, search_start, target, hunk_num, line_hint) {
        Ok(pos) => Ok((pos, old_lines, new_lines)),
        Err(first_err) => {
            if old_lines.len() > 1 && old_lines.last().is_some_and(String::is_empty) {
                let mut trimmed_block = block.clone();
                if let Some(last_op) = trimmed_block.lines.last()
                    && matches!(last_op.kind, BodyLineKind::Context | BodyLineKind::Remove)
                    && last_op.text.is_empty()
                {
                    trimmed_block.lines.pop();
                    if let Ok(pos) = locate_block_with_hint(
                        lines,
                        &trimmed_block,
                        search_start,
                        target,
                        hunk_num,
                        line_hint,
                    ) {
                        let trimmed_old = block_old_lines(&trimmed_block);
                        let mut trimmed_new = new_lines;
                        if trimmed_new.last().is_some_and(String::is_empty) {
                            trimmed_new.pop();
                        }
                        return Ok((pos, trimmed_old, trimmed_new));
                    }
                }
            }
            Err(first_err)
        }
    }
}

struct PlannedReplacement {
    pos: usize,
    old_len: usize,
    new_lines: Vec<String>,
    hunk_num: usize,
    appended_tail: bool,
}

enum UnorderedFailure {
    Locate,
    Overlap(ToolFailure),
}

/// 路径 2：针对乱序但彼此独立的多 hunk 补丁，基于原文件全局唯一匹配定位，
/// 校验两两区间互不重叠后按位置倒序应用。
fn try_apply_unordered(
    lines: &[String],
    blocks: &[Block],
    target: &Path,
) -> std::result::Result<Vec<String>, UnorderedFailure> {
    let mut planned: Vec<PlannedReplacement> = Vec::with_capacity(blocks.len());
    for (idx, block) in blocks.iter().enumerate() {
        let hunk_num = idx + 1;
        let pos = locate_block_with_hint(lines, block, 0, target, hunk_num, block.line_hint)
            .map_err(|_| UnorderedFailure::Locate)?;
        let old_lines = block_old_lines(block);
        let new_lines = block_new_lines(block);
        let appended_tail = old_lines.is_empty() && pos == lines.len();
        planned.push(PlannedReplacement {
            pos,
            old_len: old_lines.len(),
            new_lines,
            hunk_num,
            appended_tail,
        });
    }
    // 按 `(pos, old_len, hunk_num)` 升序排序后在下方 `.rev()` 倒序应用：
    // 同起点纯尾插（`old_len == 0`）会先 splice 较大 `hunk_num` 到 `pos..pos`，
    // 再把较小 `hunk_num` splice 到同一 `pos..pos`（插到前者前面），最终保持声明正序。
    planned.sort_by_key(|item| (item.pos, item.old_len, item.hunk_num));
    for pair in planned.windows(2) {
        let prev = &pair[0];
        let next = &pair[1];
        let overlaps = prev.pos + prev.old_len > next.pos
            || (prev.old_len == 0
                && next.old_len == 0
                && prev.pos == next.pos
                && !(prev.appended_tail && next.appended_tail));
        if overlaps {
            return Err(UnorderedFailure::Overlap(ToolFailure::new(
                ToolErrorCode::PatchContextMismatch,
                format!(
                    "hunk #{} overlaps hunk #{} around line {} in {}; place @@ hunks in top-to-bottom file order",
                    prev.hunk_num,
                    next.hunk_num,
                    next.pos + 1,
                    path::display(target),
                ),
            )));
        }
    }
    let mut out = lines.to_vec();
    for item in planned.into_iter().rev() {
        out.splice(item.pos..item.pos + item.old_len, item.new_lines);
    }
    Ok(out)
}

/// 定位一个块在文件中的唯一替换位置。
fn locate_block_with_hint(
    lines: &[String],
    block: &Block,
    search_start: usize,
    target: &Path,
    hunk_num: usize,
    line_hint: Option<usize>,
) -> ToolResult<usize> {
    let mut start = search_start;
    if let Some(context) = &block.context {
        let needle = context.trim_end();
        let hits = find_context_hits(lines, needle, start);
        match hits.len() {
            0 => {
                // 带 unified diff 行号范围时，trailing 文本通常是 git `xfuncname` 函数摘要
                // （可能被截断或位于前一个 hunk 之前），不能强当作必选整行锚点；
                // 回退由 `line_hint` + `old_lines` 做唯一性定位。
                if line_hint.is_none() {
                    let earlier = if start > 0 {
                        find_context_hits(&lines[..start], needle, 0)
                    } else {
                        Vec::new()
                    };
                    let order_hint = if !earlier.is_empty() {
                        format!(
                            " (found earlier at {}; order @@ hunks top-to-bottom)",
                            format_candidate_lines(&earlier)
                        )
                    } else {
                        String::new()
                    };
                    return Err(ToolFailure::new(
                        ToolErrorCode::PatchContextMismatch,
                        format!(
                            "context '{needle}' for hunk #{hunk_num} not found in {}{order_hint}",
                            path::display(target)
                        ),
                    ));
                }
            }
            1 => start = hits[0] + 1,
            count => {
                if let Some(selected) = disambiguate_with_line_hint(&hits, line_hint) {
                    start = selected + 1;
                } else if line_hint.is_none() {
                    let preview = format_multi_match_preview(lines, &hits);
                    return Err(ToolFailure::new(
                        ToolErrorCode::PatchContextMismatch,
                        format!(
                            "context '{needle}' matches {count} places in {} ({}); add surrounding lines to make it unique:\n{preview}",
                            path::display(target),
                            format_candidate_lines(&hits),
                        ),
                    ));
                }
            }
        }
    }
    let old_lines = block_old_lines(block);
    if block.at_eof {
        // 唯一合法位置由「旧行贴住文件末尾」确定（空旧行即 `lines.len()`）。
        if let Some(candidate) = eof_candidate(lines, &old_lines, start) {
            return Ok(candidate);
        }
        return Err(ToolFailure::new(
            ToolErrorCode::PatchContextMismatch,
            format!(
                "block is marked '*** End of File' (hunk #{hunk_num}) but the file does not end with it: \
                 the last {} line(s) of {} do not match the hunk",
                old_lines.len(),
                path::display(target)
            ),
        ));
    }
    if old_lines.is_empty() {
        // 纯插入块：
        // - 携带 unified diff 行号（`@@ -a,0 +b,c @@`）且无上下文行时，绝不能静默追加到文件末尾；
        //   拒绝并要求模型至少提供一行上下文锚定插入位置。
        // - 原生 Codex 裸 `@@`（无 `context` 也无 `line_hint`）保留文件尾追加语义。
        if block.context.is_none() {
            if let Some(hint) = block.line_hint {
                return Err(ToolFailure::new(
                    ToolErrorCode::PatchContextMismatch,
                    format!(
                        "pure-insertion hunk #{hunk_num} near line {} in {} has no context lines to anchor insertion; \
                         include at least one unchanged context line (prefixed with a space)",
                        hint + 1,
                        path::display(target)
                    ),
                ));
            }
            return Ok(lines.len());
        }
        return Ok(start.min(lines.len()));
    }
    if old_lines.len() > lines.len() {
        return Err(context_mismatch(
            lines, block, &old_lines, start, target, hunk_num,
        ));
    }
    // 四级匹配：精确 → trim_end → trim → Unicode 标点归一化；任一级唯一命中即停。
    for tier in ALL_TIERS {
        let hits = find_matches(lines, &old_lines, start, tier);
        match hits.len() {
            1 => return Ok(hits[0]),
            0 => continue,
            count => {
                if let Some(selected) = disambiguate_with_line_hint(&hits, line_hint) {
                    return Ok(selected);
                }
                let preview = format_multi_match_preview(lines, &hits);
                return Err(ToolFailure::new(
                    ToolErrorCode::PatchContextMismatch,
                    format!(
                        "the changed lines of hunk #{hunk_num} match {count} places in {} ({}); extend the hunk with more context lines:\n{preview}",
                        path::display(target),
                        format_candidate_lines(&hits),
                    ),
                ));
            }
        }
    }
    Err(context_mismatch(
        lines, block, &old_lines, start, target, hunk_num,
    ))
}

/// 当多处命中且补丁头携带 `line_hint` 时进行安全消歧：
/// 仅当窗口（±30 行）内恰好有 1 个候选时才选中，否则交由调用方报错要求补齐上下文。
fn disambiguate_with_line_hint(hits: &[usize], line_hint: Option<usize>) -> Option<usize> {
    let hint = line_hint?;
    let in_window: Vec<usize> = hits
        .iter()
        .copied()
        .filter(|&pos| pos.abs_diff(hint) <= LINE_HINT_DISAMBIGUATION_WINDOW)
        .collect();
    (in_window.len() == 1).then(|| in_window[0])
}

/// 查找 `@@ <context>` 锚点行：先按 `trim_end`，无命中时放宽至 `trim` 与 Unicode 归一化。
fn find_context_hits(lines: &[String], needle: &str, start: usize) -> Vec<usize> {
    for tier in [
        MatchTier::Rstrip,
        MatchTier::TrimBoth,
        MatchTier::NormalizedUnicode,
    ] {
        let hits: Vec<usize> = (start..lines.len())
            .filter(|index| line_matches(&lines[*index], needle, tier))
            .collect();
        if !hits.is_empty() {
            return hits;
        }
    }
    Vec::new()
}

/// 在 `start..=lines.len()-expected.len()` 范围内找出 `expected` 的所有起始位置。
fn find_matches(
    lines: &[String],
    expected: &[String],
    start: usize,
    tier: MatchTier,
) -> Vec<usize> {
    let Some(limit) = lines.len().checked_sub(expected.len()) else {
        return Vec::new();
    };
    (start..=limit)
        .filter(|candidate| {
            expected
                .iter()
                .enumerate()
                .all(|(offset, line)| line_matches(&lines[candidate + offset], line, tier))
        })
        .collect()
}

/// 按指定严格度比较单行文本。
fn line_matches(actual: &str, expected: &str, tier: MatchTier) -> bool {
    match tier {
        MatchTier::Exact => actual == expected,
        MatchTier::Rstrip => actual.trim_end() == expected.trim_end(),
        MatchTier::TrimBoth => actual.trim() == expected.trim(),
        MatchTier::NormalizedUnicode => {
            normalize_unicode(actual.trim()) == normalize_unicode(expected.trim())
        }
    }
}

/// `*** End of File` 块的唯一合法位置：块的旧行贴住文件末尾（且不早于上一块的搜索起点）。
///
/// 旧行为空时该位置就是 `lines.len()`（纯插入到末尾）。返回 `None` 表示位置不存在或
/// 上下文不匹配。
fn eof_candidate(lines: &[String], old_lines: &[String], start: usize) -> Option<usize> {
    let candidate = lines.len().checked_sub(old_lines.len())?;
    if candidate < start {
        return None;
    }
    let matched = ALL_TIERS.iter().any(|&tier| {
        old_lines
            .iter()
            .enumerate()
            .all(|(offset, line)| line_matches(&lines[candidate + offset], line, tier))
    });
    matched.then_some(candidate)
}

/// 候选行号的 1-based 展示（最多 5 个，其余以 `…` 表示）。
pub(super) fn format_candidate_lines(hits: &[usize]) -> String {
    const LIMIT: usize = 5;
    let shown: Vec<String> = hits
        .iter()
        .take(LIMIT)
        .map(|index| (index + 1).to_string())
        .collect();
    let mut text = format!("lines {}", shown.join(", "));
    if hits.len() > LIMIT {
        text.push_str(", …");
    }
    text
}

/// 上下文失配错误：附带块号、特征预览与前置命中行提示（仅描述位置与补丁自身内容）。
fn context_mismatch(
    lines: &[String],
    block: &Block,
    old_lines: &[String],
    search_start: usize,
    target: &Path,
    hunk_num: usize,
) -> ToolFailure {
    let hint = block
        .context
        .as_deref()
        .map(|context| format!(" after context '{context}'"))
        .unwrap_or_default();
    let earlier_hits = if search_start > 0 && !old_lines.is_empty() {
        ALL_TIERS
            .iter()
            .map(|&tier| find_matches(&lines[..search_start], old_lines, 0, tier))
            .find(|hits| !hits.is_empty())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let order_note = if !earlier_hits.is_empty() {
        format!(
            " (found earlier at {}; place @@ hunks in top-to-bottom file order)",
            format_candidate_lines(&earlier_hits)
        )
    } else {
        String::new()
    };
    let preview = hunk_preview(old_lines);
    let preview_note = if preview.is_empty() {
        String::new()
    } else {
        format!("; expected:\n{preview}")
    };
    let closest_note = format_closest_mismatch(lines, old_lines, target)
        .map(|snippet| format!("\n\n{snippet}"))
        .unwrap_or_default();
    ToolFailure::new(
        ToolErrorCode::PatchContextMismatch,
        format!(
            "hunk #{hunk_num} lines{hint} do not match the current content of {}{order_note}{preview_note}{closest_note}",
            path::display(target)
        ),
    )
}

fn hunk_preview(old_lines: &[String]) -> String {
    const MAX_PREVIEW_LINES: usize = 3;
    const MAX_LINE_CHARS: usize = 120;
    let mut preview: Vec<String> = old_lines
        .iter()
        .take(MAX_PREVIEW_LINES)
        .map(|line| {
            let clipped: String = line.chars().take(MAX_LINE_CHARS).collect();
            if line.chars().count() > MAX_LINE_CHARS {
                format!("  {clipped}…")
            } else {
                format!("  {clipped}")
            }
        })
        .collect();
    if old_lines.len() > MAX_PREVIEW_LINES {
        preview.push(format!(
            "  … ({} more lines)",
            old_lines.len() - MAX_PREVIEW_LINES
        ));
    }
    preview.join("\n")
}

/// 块的旧行（上下文 + 删除行）。
pub(super) fn block_old_lines(block: &Block) -> Vec<String> {
    block
        .lines
        .iter()
        .filter(|line| line.kind != BodyLineKind::Add)
        .map(|line| line.text.clone())
        .collect()
}

/// 块的新行（上下文 + 新增行）。
fn block_new_lines(block: &Block) -> Vec<String> {
    block
        .lines
        .iter()
        .filter(|line| line.kind != BodyLineKind::Remove)
        .map(|line| line.text.clone())
        .collect()
}

#[cfg(test)]
mod tests;

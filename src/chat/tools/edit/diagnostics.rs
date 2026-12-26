//! 补丁与替换失配时的诊断辅助：Unicode 归一化、最接近源码片段定位与多命中预览。

use std::path::Path;

use super::super::path;

/// 最接近片段预览的最大行数。
const MAX_CLOSEST_LINES: usize = 12;
/// 最接近片段单行最大字符数（含省略符）。
const MAX_CLOSEST_LINE_CHARS: usize = 160;
/// 判定“足够接近”的归一化非空行最低重合比例（40%）。
const MIN_SIMILARITY_NUMERATOR: usize = 4;
const MIN_SIMILARITY_DENOMINATOR: usize = 10;
/// LCS 计算允许的最大非空行数上限，防止超大输入拖慢错误路径。
const MAX_LCS_LINES: usize = 80;
/// 多处命中预览最多展示的命中条数。
const MAX_MULTI_PREVIEW_HITS: usize = 5;
/// 多处命中单行预览最大字符数。
const MAX_MULTI_PREVIEW_CHARS: usize = 120;

/// 检测 `old_string` 是否疑似误带了 `read` / `grep` 的行号前缀（如 `12: code`、`12\tcode`、`12→code`）。
///
/// 至少含 1 个非空行且不少于半数非空行以 `^\s*\d+(: |\t|→)` 开头时返回 `true`。
pub(super) fn detect_line_number_prefix(old_string: &str) -> bool {
    let mut non_empty = 0usize;
    let mut prefixed = 0usize;
    for line in old_string.lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        non_empty += 1;
        let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 {
            let rest = &trimmed[digits..];
            if rest.starts_with(": ")
                || rest.starts_with('\t')
                || rest.starts_with('→')
                || rest == ":"
            {
                prefixed += 1;
            }
        }
    }
    non_empty > 0 && prefixed * 2 >= non_empty
}

/// 检测 `new_string` 是否已经存在于当前文件内容中（可能已被前序编辑生效），返回首个 1-based 行号。
pub(super) fn detect_already_applied(lf_content: &str, lf_new: &str) -> Option<usize> {
    if lf_new.trim().is_empty() {
        return None;
    }
    let byte_idx = lf_content.find(lf_new)?;
    let line = 1 + lf_content[..byte_idx]
        .bytes()
        .filter(|&b| b == b'\n')
        .count();
    Some(line)
}

/// 将常见 Unicode 排版标点与空白字符一对一映射为 ASCII 对应字符。
pub(super) fn normalize_unicode(raw: &str) -> String {
    raw.chars().map(normalize_unicode_char).collect()
}

/// 单个字符的 Unicode → ASCII 归一化映射（严格保持 1:1 字符对应）。
pub(super) fn normalize_unicode_char(ch: char) -> char {
    match ch {
        '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
        | '\u{2212}' => '-',
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
        '\u{00A0}' | '\u{2002}' | '\u{2003}' | '\u{2004}' | '\u{2005}' | '\u{2006}'
        | '\u{2007}' | '\u{2008}' | '\u{2009}' | '\u{200A}' | '\u{202F}' | '\u{205F}'
        | '\u{3000}' => ' ',
        other => other,
    }
}

/// 滑动窗口查找文件中与 `expected` 最接近的位置（归一化非空行重合率 >= 0.4），
/// 返回带 1-based 行号的真实文件内容片段（最多 12 行，单行截断 160 字符）。
pub(super) fn format_closest_mismatch(
    lines: &[String],
    expected: &[String],
    target: &Path,
) -> Option<String> {
    if lines.is_empty() || expected.is_empty() {
        return None;
    }
    let exp_norm: Vec<String> = expected.iter().map(|l| normalize_diag_line(l)).collect();
    let exp_non_empty: Vec<&str> = exp_norm
        .iter()
        .filter(|l| !l.is_empty())
        .map(String::as_str)
        .collect();
    let total_non_empty = exp_non_empty.len();
    if total_non_empty == 0 {
        return None;
    }

    let lines_norm: Vec<String> = lines.iter().map(|l| normalize_diag_line(l)).collect();
    let win_len = expected.len().min(lines.len());
    let max_start = lines.len().saturating_sub(win_len);

    // 评分元组：(LCS 命中数, 按位置对齐命中数, 是否含字母数字字符)
    let mut best: Option<(usize, usize, usize, bool)> = None;
    for start in 0..=max_start {
        let win_slice = &lines_norm[start..start + win_len];
        let win_non_empty: Vec<&str> = win_slice
            .iter()
            .filter(|l| !l.is_empty())
            .map(String::as_str)
            .collect();
        if win_non_empty.is_empty() {
            continue;
        }
        let lcs = if exp_non_empty.len() <= MAX_LCS_LINES && win_non_empty.len() <= MAX_LCS_LINES {
            lcs_matched_info(&win_non_empty, &exp_non_empty)
        } else {
            positional_matched_info(win_slice, &exp_norm)
        };
        if lcs.0 * MIN_SIMILARITY_DENOMINATOR < total_non_empty * MIN_SIMILARITY_NUMERATOR {
            continue;
        }
        let pos_matches = win_slice
            .iter()
            .zip(exp_norm.iter())
            .filter(|(actual, exp)| !exp.is_empty() && actual == exp)
            .count();
        let candidate = (start, lcs.0, pos_matches, lcs.1);
        let replaces = match best {
            None => true,
            Some((_, best_lcs, best_pos, best_alnum)) => {
                (candidate.1, candidate.2, candidate.3) > (best_lcs, best_pos, best_alnum)
            }
        };
        if replaces {
            best = Some(candidate);
        }
    }

    let (best_start, _, _, _) = best?;
    let best_end = (best_start + win_len).min(lines.len());
    let (display_start, display_end) = if best_end - best_start >= MAX_CLOSEST_LINES {
        (best_start, best_start + MAX_CLOSEST_LINES)
    } else {
        let start = best_start.saturating_sub(1);
        let mut end = (best_end + 1).min(lines.len());
        if end - start > MAX_CLOSEST_LINES {
            end = start + MAX_CLOSEST_LINES;
        }
        (start, end)
    };

    let mut out = Vec::with_capacity(1 + (display_end - display_start));
    out.push(format!(
        "closest match in {} around lines {}-{} (actual file content):",
        path::display(target),
        display_start + 1,
        display_end
    ));
    let mut tab_lines: Vec<String> = Vec::new();
    let mut cr_lines: Vec<String> = Vec::new();
    for (idx, line) in lines
        .iter()
        .enumerate()
        .take(display_end)
        .skip(display_start)
    {
        if line.contains('\t') {
            tab_lines.push((idx + 1).to_string());
        }
        if line.contains('\r') {
            cr_lines.push((idx + 1).to_string());
        }
        let clipped = clip_chars(line, MAX_CLOSEST_LINE_CHARS);
        out.push(format!("  {}: {clipped}", idx + 1));
    }
    if !tab_lines.is_empty() {
        out.push(format!(
            "Note: line(s) {} contain literal TAB (\\t); match the exact TAB character or check escapes.",
            tab_lines.join(", ")
        ));
    }
    if !cr_lines.is_empty() {
        out.push(format!(
            "Note: line(s) {} contain literal CR (\\r); match the exact carriage return or check escapes.",
            cr_lines.join(", ")
        ));
    }
    Some(out.join("\n"))
}

/// 为多处命中生成最多 5 条带 1-based 行号与单行裁剪预览的提示文本。
pub(super) fn format_multi_match_preview(lines: &[String], hits: &[usize]) -> String {
    let mut out: Vec<String> = hits
        .iter()
        .take(MAX_MULTI_PREVIEW_HITS)
        .map(|&idx| {
            let preview = lines.get(idx).map(|line| line.trim()).unwrap_or("");
            let clipped = clip_chars(preview, MAX_MULTI_PREVIEW_CHARS);
            format!("  line {}: {clipped}", idx + 1)
        })
        .collect();
    if hits.len() > MAX_MULTI_PREVIEW_HITS {
        out.push(format!(
            "  … ({} more matches)",
            hits.len() - MAX_MULTI_PREVIEW_HITS
        ));
    }
    out.join("\n")
}

/// 归一化诊断用单行文本：Unicode 替换 + 空白折叠为单空格 + 去首尾空白。
fn normalize_diag_line(line: &str) -> String {
    normalize_unicode(line)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// 计算非空归一化行序列的 LCS 长度，并返回匹配行中是否包含字母/数字字符。
fn lcs_matched_info(actual: &[&str], expected: &[&str]) -> (usize, bool) {
    let n = actual.len();
    let m = expected.len();
    let mut dp = vec![0usize; (n + 1) * (m + 1)];
    let width = m + 1;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * width + j] = if actual[i] == expected[j] {
                dp[(i + 1) * width + j + 1] + 1
            } else {
                dp[(i + 1) * width + j].max(dp[i * width + j + 1])
            };
        }
    }
    let len = dp[0];
    if len == 0 {
        return (0, false);
    }
    let mut has_alnum = false;
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if actual[i] == expected[j] {
            if actual[i].chars().any(char::is_alphanumeric) {
                has_alnum = true;
                break;
            }
            i += 1;
            j += 1;
        } else if dp[(i + 1) * width + j] >= dp[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    (len, has_alnum)
}

fn positional_matched_info(actual: &[String], expected: &[String]) -> (usize, bool) {
    let mut count = 0usize;
    let mut has_alnum = false;
    for (a, e) in actual.iter().zip(expected.iter()) {
        if !e.is_empty() && a == e {
            count += 1;
            has_alnum |= a.chars().any(char::is_alphanumeric);
        }
    }
    (count, has_alnum)
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    clipped.push('…');
    clipped
}

#[cfg(test)]
mod tests;

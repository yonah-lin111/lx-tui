//! `edit` 工具精确与宽容替换引擎（`old_string` / `new_string`）：
//!
//! 在 `SourceText` 标准化后的 LF 视图上执行三级递进匹配（对齐 `opencode-v2`）：
//! 1. **Exact**：精确子串匹配（非重叠）；
//! 2. **Unicode 归一化**：排版引号 / 破折号 / 特殊空格映射为 ASCII 后子串匹配，
//!    并精确映射回原字符串的 UTF-8 字节偏移；
//! 3. **行级放宽**：忽略每行尾随空白并叠加 Unicode 归一化，严格保留行边界与末尾换行语义。
//!
//! 命中策略：唯一命中直接替换；多处命中在 `replace_all == true` 时倒序全替，否则拒绝并
//! 附带多处预览；零命中时返回最接近的真实源码片段。写盘沿用 `ReadRegistry`、`sandbox_gate`、
//! `MutationRecorder` 原子替换并保留原文件的 BOM、CRLF/LF 与结尾换行风格。

use std::path::Path;

use super::super::args::Args;
use super::super::diff::diff_lines;
use super::super::lock;
use super::super::mutation::{self, MutationOperation, MutationRecorder, PathMutation};
use super::super::path;
use super::super::read_version;
use super::super::sandbox_gate;
use super::super::text::{SourceText, split_lines};
use super::super::types::{
    FileChange, FileChangeKind, ToolContext, ToolErrorCode, ToolExecutionResult, ToolFailure,
    ToolResult,
};
use super::diagnostics::{
    format_closest_mismatch, format_multi_match_preview, normalize_unicode, normalize_unicode_char,
};
use super::locate::format_candidate_lines;

/// 精确/宽容替换模式允许的参数白名单。
const ALLOWED: [&str; 5] = [
    "path",
    "old_string",
    "new_string",
    "replace_all",
    "read_version",
];

/// 执行 `edit` 替换模式，可注入 mutation recorder。
pub(super) fn run_with(
    ctx: &ToolContext,
    arguments_json: &str,
    recorder: Option<&dyn MutationRecorder>,
) -> ToolExecutionResult {
    match run_inner(ctx, arguments_json, recorder) {
        Ok(result) => result,
        Err(failure) => failure.into_result(Vec::new()),
    }
}

fn run_inner(
    ctx: &ToolContext,
    arguments_json: &str,
    recorder: Option<&dyn MutationRecorder>,
) -> ToolResult<ToolExecutionResult> {
    let args = Args::parse(arguments_json, &ALLOWED)?;
    let raw_path = args.required_str("path")?;
    let old_string = args.required_text("old_string")?;
    if old_string.is_empty() {
        return Err(ToolFailure::invalid(
            "old_string must not be empty; use write to create or overwrite a file",
        ));
    }
    let new_string = args.required_text("new_string")?;
    let replace_all = args.optional_bool("replace_all")?.unwrap_or(false);
    let expected = args.optional_str("read_version")?;
    if old_string == new_string {
        return Err(ToolFailure::new(
            ToolErrorCode::NoChanges,
            "new_string is identical to old_string; no changes made",
        ));
    }

    let target = path::resolve(ctx, raw_path)?;
    let resolved = path::write_target(&target);
    sandbox_gate::ensure_writable_resolved(ctx, &target, &resolved)?;

    let paths: Vec<&Path> = if resolved == target {
        vec![target.as_path()]
    } else {
        vec![target.as_path(), resolved.as_path()]
    };
    let _cross = mutation::lock_external(&paths)?;
    lock::with_path_locks(&paths, || {
        run_locked(
            ctx,
            target.as_path(),
            resolved.as_path(),
            old_string,
            new_string,
            replace_all,
            expected,
            recorder,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn run_locked(
    ctx: &ToolContext,
    target: &Path,
    resolved: &Path,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
    expected: Option<&str>,
    recorder: Option<&dyn MutationRecorder>,
) -> ToolResult<ToolExecutionResult> {
    let before_image =
        mutation::read_write_target(resolved).map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidInput => ToolFailure::new(
                ToolErrorCode::NotAFile,
                format!(
                    "'{}' is not a regular file; edit only modifies regular files",
                    path::display(target)
                ),
            ),
            _ => path::map_io_error(&error, "read", target),
        })?;
    if before_image.kind == crate::platform::RawKind::Missing {
        return Err(ToolFailure::new(
            ToolErrorCode::NotFound,
            format!("'{}' failed: file does not exist", path::display(target)),
        ));
    }
    if before_image.kind != crate::platform::RawKind::Regular {
        return Err(ToolFailure::new(
            ToolErrorCode::NotAFile,
            format!("'{}' failed: not a regular file", path::display(target)),
        ));
    }
    mutation::ensure_single_link(resolved)?;

    let version_check = match ctx.reads.as_ref() {
        Some(registry) => {
            let key = read_version::canonical_key(resolved);
            if let Some(declared) = expected {
                read_version::require_declared(registry, &key, &path::display(target), declared)?;
            }
            read_version::check_edit_version(registry, &key, &before_image)
        }
        None => read_version::EditVersionCheck {
            expected_version: crate::platform::version_token_of(&before_image),
            modified_externally: false,
        },
    };

    let before_bytes = before_image.bytes.clone();
    let source = SourceText::parse(&before_bytes)?;
    let lf_content = build_lf_view(&source);
    let lf_old = old_string.replace("\r\n", "\n");
    let lf_new = new_string.replace("\r\n", "\n");
    if lf_old == lf_new {
        return Err(ToolFailure::new(
            ToolErrorCode::NoChanges,
            "new_string is identical to old_string; no changes made",
        ));
    }

    let hits = find_tiered_matches(&lf_content, &lf_old);
    if hits.is_empty() {
        let expected_lines = split_lines(&lf_old);
        let (code, mut message) = if version_check.modified_externally {
            (
                ToolErrorCode::StaleRead,
                format!(
                    "{} changed on disk since it was read and old_string no longer matches; read it again before editing",
                    path::display(target)
                ),
            )
        } else {
            (
                ToolErrorCode::PatchContextMismatch,
                format!("old_string not found in {}", path::display(target)),
            )
        };
        if let Some(closest) = format_closest_mismatch(&source.lines, &expected_lines, target) {
            message.push_str("\n\n");
            message.push_str(&closest);
        }
        return Err(ToolFailure::new(code, message));
    }
    if hits.len() > 1 && !replace_all {
        let hit_lines: Vec<usize> = hits
            .iter()
            .map(|(start, _)| byte_offset_to_line(&lf_content, *start))
            .collect();
        let preview = format_multi_match_preview(&source.lines, &hit_lines);
        return Err(ToolFailure::new(
            ToolErrorCode::PatchContextMismatch,
            format!(
                "old_string matches {} places in {} ({}); provide more surrounding context or set replace_all to true:\n{preview}",
                hits.len(),
                path::display(target),
                format_candidate_lines(&hit_lines),
            ),
        ));
    }

    let mut lf_after = lf_content;
    for &(start, end) in hits.iter().rev() {
        lf_after.replace_range(start..end, &lf_new);
    }
    let after_lines = split_lines(&lf_after);
    let after_trailing = lf_after.ends_with('\n');
    if after_lines == source.lines && after_trailing == source.trailing_newline {
        return Err(ToolFailure::new(
            ToolErrorCode::NoChanges,
            "replacement produced no changes; file content already matches",
        ));
    }

    let encoder = SourceText {
        bom: source.bom,
        newline: source.newline,
        lines: Vec::new(),
        trailing_newline: after_trailing,
    };
    let encoded = encoder.encode(&after_lines);
    let (diff, counts) = diff_lines(
        &source.lines,
        &after_lines,
        source.trailing_newline,
        after_trailing,
        before_bytes.len(),
        encoded.len(),
    );

    let planned = mutation::planned_regular(&before_image, encoded.clone());
    let change = PathMutation {
        operation: MutationOperation::Update,
        path: target.to_path_buf(),
        target: resolved.to_path_buf(),
        before: before_image,
        planned_after: planned,
        expected_version: Some(version_check.expected_version),
    };
    mutation::capture(recorder, vec![change], || {
        super::write_bytes(resolved, &encoded)
    })?;
    if let Some(registry) = ctx.reads.as_ref() {
        read_version::refresh_from_disk(registry, resolved);
        if resolved != target {
            read_version::refresh_from_disk(registry, target);
        }
    }

    Ok(ToolExecutionResult::Edit {
        changes: vec![FileChange {
            path: target.to_path_buf(),
            added: counts.added,
            removed: counts.removed,
            kind: FileChangeKind::Updated,
            diff: Some(diff),
            external_change_warning: version_check.modified_externally,
        }],
        partial: false,
    })
}

/// 从 `SourceText` 重建 LF 视图，保持每一行与末尾换行语义一致。
fn build_lf_view(source: &SourceText) -> String {
    if source.lines.is_empty() {
        return String::new();
    }
    let mut out = source.lines.join("\n");
    if source.trailing_newline {
        out.push('\n');
    }
    out
}

/// 三级递进匹配：Exact → Unicode 归一化 → 行级（忽略行尾空白 + Unicode 归一化）。
fn find_tiered_matches(lf_content: &str, lf_old: &str) -> Vec<(usize, usize)> {
    let exact = find_exact_occurrences(lf_content, lf_old);
    if !exact.is_empty() {
        return exact;
    }
    let unicode = find_unicode_occurrences(lf_content, lf_old);
    if !unicode.is_empty() {
        return unicode;
    }
    find_line_occurrences(lf_content, lf_old)
}

/// Tier 1：精确非重叠子串匹配，返回 `lf_content` 的字节区间。
fn find_exact_occurrences(haystack: &str, needle: &str) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    let mut offset = 0usize;
    while let Some(rel) = haystack[offset..].find(needle) {
        let start = offset + rel;
        let end = start + needle.len();
        hits.push((start, end));
        offset = end;
    }
    hits
}

/// Tier 2：Unicode 标点/引号/破折号/空白归一化后非重叠匹配，并映射回原字符串的精确字节区间。
fn find_unicode_occurrences(haystack: &str, needle: &str) -> Vec<(usize, usize)> {
    let norm_needle = normalize_unicode(needle);
    if norm_needle.is_empty() {
        return Vec::new();
    }
    let mut norm_haystack = String::with_capacity(haystack.len());
    // 记录每个字符边界的 `(归一化字节偏移, 原字符串字节偏移)`，末尾附带总长哨兵。
    let mut norm_pairs: Vec<(usize, usize)> = Vec::with_capacity(haystack.chars().count() + 1);
    for (orig_idx, ch) in haystack.char_indices() {
        norm_pairs.push((norm_haystack.len(), orig_idx));
        norm_haystack.push(normalize_unicode_char(ch));
    }
    norm_pairs.push((norm_haystack.len(), haystack.len()));

    let mut hits = Vec::new();
    let mut offset = 0usize;
    while let Some(rel) = norm_haystack[offset..].find(&norm_needle) {
        let norm_start = offset + rel;
        let norm_end = norm_start + norm_needle.len();
        if let (Ok(start_i), Ok(end_i)) = (
            norm_pairs.binary_search_by_key(&norm_start, |(nb, _)| *nb),
            norm_pairs.binary_search_by_key(&norm_end, |(nb, _)| *nb),
        ) {
            hits.push((norm_pairs[start_i].1, norm_pairs[end_i].1));
        }
        offset = norm_end;
    }
    hits
}

struct LineSpan<'a> {
    start: usize,
    end: usize,
    content_end: usize,
    text: &'a str,
    has_newline: bool,
}

/// Tier 3：按行匹配（忽略行尾空白 + Unicode 归一化），精确保留行边界与尾随 `\n` 语义。
fn find_line_occurrences(lf_content: &str, lf_old: &str) -> Vec<(usize, usize)> {
    if lf_content.is_empty() || lf_old.is_empty() {
        return Vec::new();
    }
    let search_has_trailing_nl = lf_old.ends_with('\n');
    let expected_body = lf_old.strip_suffix('\n').unwrap_or(lf_old);
    let expected_norm: Vec<String> = expected_body
        .split('\n')
        .map(|line| normalize_unicode(line.trim_end()))
        .collect();
    if expected_norm.is_empty() {
        return Vec::new();
    }

    let mut spans = Vec::new();
    let mut offset = 0usize;
    for raw_seg in lf_content.split_inclusive('\n') {
        let has_newline = raw_seg.ends_with('\n');
        let content_len = if has_newline {
            raw_seg.len().saturating_sub(1)
        } else {
            raw_seg.len()
        };
        let start = offset;
        let content_end = offset + content_len;
        let end = offset + raw_seg.len();
        spans.push(LineSpan {
            start,
            end,
            content_end,
            text: &lf_content[start..content_end],
            has_newline,
        });
        offset = end;
    }

    let mut hits: Vec<(usize, usize)> = Vec::new();
    let mut last_end = 0usize;
    for window in spans.windows(expected_norm.len()) {
        let all_match = window
            .iter()
            .zip(expected_norm.iter())
            .all(|(actual, exp)| normalize_unicode(actual.text.trim_end()) == *exp);
        if !all_match {
            continue;
        }
        let Some(last) = window.last() else {
            continue;
        };
        if search_has_trailing_nl && !last.has_newline {
            continue;
        }
        let start = window[0].start;
        let end = if search_has_trailing_nl {
            last.end
        } else {
            last.content_end
        };
        if start < last_end {
            continue;
        }
        hits.push((start, end));
        last_end = end;
    }
    hits
}

/// 将 `lf_content` 的字节偏移换算为 0-based 行号。
fn byte_offset_to_line(lf_content: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(lf_content.len());
    lf_content[..clamped]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
}

#[cfg(test)]
mod tests;

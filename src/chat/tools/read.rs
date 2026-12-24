//! `read` 工具：读文本文件（带 1-based 行号与截断元数据）或列目录条目。
//!
//! `offset` 与返回行号都是 1-based；`offset` 超出文件行数返回 `OffsetOutOfRange`。
//! 空文件、末行无换行、CRLF、Unicode 宽字符都按原样保留（行号只加前缀，不改内容）。
//!
//! 输入侧有硬上限：单文件超过 [`MAX_READ_FILE_INPUT_BYTES`]（16 MiB）直接返回 `TooLarge`
//! 而不读入内存；目录最多收集 [`MAX_READ_DIR_ENTRIES`]（50 000）条，还有后续条目时置
//! `entries_truncated`。输出侧上限（行数/字节/单行宽度）与它们相互独立。

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::Mutex;

use super::args::{Args, clamp_limit};
use super::path;
use super::text::SourceText;
use super::types::{
    ReadKind, ToolContext, ToolErrorCode, ToolExecutionResult, ToolFailure, ToolResult,
};
use super::{
    MAX_READ_BYTES, MAX_READ_DIR_ENTRIES, MAX_READ_FILE_INPUT_BYTES, MAX_READ_LINE_CHARS,
    MAX_READ_LINES,
};

/// `read` 允许的参数集合。
const ALLOWED: [&str; 3] = ["path", "offset", "limit"];
/// 流式大文件单行原始字节缓冲上限（1 MiB），防止无换行压缩/混淆文件爆内存。
const MAX_STREAM_RAW_LINE_BYTES: usize = 1024 * 1024;
/// `not_found` 路径建议扫描父目录的条目上限。
const MAX_SUGGEST_DIR_SCAN: usize = 512;
/// `not_found` 最多返回的建议路径条数。
const MAX_SUGGEST_RESULTS: usize = 5;

/// 图片解码闸门：并行批次最多 4 个 `read`，单张大图解码峰值可达上百 MiB。
///
/// `read_image` 只从文件工具执行路径调用（生产在 `spawn_blocking` 中），这里串行化
/// 解码阶段，避免 4 路图片同时展开把峰值内存放大 4 倍；缓存命中的路径仍会短暂持锁。
static IMAGE_READ_GATE: Mutex<()> = Mutex::new(());

/// `read` 的输入上限快照；生产值即模块常量，测试可注入更小的上限。
#[derive(Debug, Clone, Copy)]
struct InputCaps {
    /// 单文件读入内存的字节上限。
    file_bytes: u64,
    /// 目录条目收集上限。
    dir_entries: usize,
}

impl Default for InputCaps {
    fn default() -> Self {
        Self {
            file_bytes: MAX_READ_FILE_INPUT_BYTES,
            dir_entries: MAX_READ_DIR_ENTRIES,
        }
    }
}

/// 执行 `read`。
pub(crate) fn run(ctx: &ToolContext, arguments_json: &str) -> ToolResult<ToolExecutionResult> {
    let args = Args::parse(arguments_json, &ALLOWED)?;
    let raw_path = args.required_str("path")?;
    let raw_offset = args.optional_non_negative("offset")?;
    let raw_limit = args.optional_positive("limit")?;
    let explicit_slice = raw_offset.is_some() || raw_limit.is_some();
    // 宽容把 offset=0 归一化为 1（严格保持 1-based 输出行号）。
    let offset = raw_offset.unwrap_or(1).max(1);
    let limit = clamp_limit(raw_limit, MAX_READ_LINES);
    let target = path::resolve(ctx, raw_path)?;

    let symlink_meta = std::fs::symlink_metadata(&target).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => not_found_with_suggestions(ctx, raw_path, &target),
        _ => path::map_io_error(&error, "stat", &target),
    })?;
    let is_symlink = symlink_meta.file_type().is_symlink();
    // 符号链接按目标类型处理（允许链接指向任意位置）。
    let metadata = if is_symlink {
        std::fs::metadata(&target).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => not_found_with_suggestions(ctx, raw_path, &target),
            _ => path::map_io_error(&error, "stat", &target),
        })?
    } else {
        symlink_meta
    };
    if metadata.is_dir() {
        return read_directory(&target, offset, limit, &InputCaps::default());
    }
    if !metadata.is_file() {
        return Err(ToolFailure::new(
            ToolErrorCode::NotAFile,
            format!("{} is not a regular file", path::display(&target)),
        ));
    }
    if crate::platform::sniff_image_file(&target) {
        if !ctx.supports_image_input {
            return Err(ToolFailure::new(
                ToolErrorCode::Binary,
                format!(
                    "ERROR: Cannot read \"{}\" (this model does not support image input). Inform the user.",
                    path::display(&target)
                ),
            ));
        }
        return read_image(ctx, &target, metadata.len());
    }
    read_file(
        ctx,
        &target,
        &metadata,
        is_symlink,
        offset,
        limit,
        explicit_slice,
        &InputCaps::default(),
    )
}

/// 读取并校验本地图片文件（上限 20 MiB，自动按最长边 2048px 缩放编码）。
fn read_image(ctx: &ToolContext, target: &Path, len: u64) -> ToolResult<ToolExecutionResult> {
    if len > crate::platform::MAX_IMAGE_RAW_BYTES as u64 {
        return Err(ToolFailure::new(
            ToolErrorCode::TooLarge,
            format!(
                "{} is {}, larger than the {} image read limit",
                path::display(target),
                human_size(len),
                human_size(crate::platform::MAX_IMAGE_RAW_BYTES as u64),
            ),
        ));
    }
    // 并行批次可能同时读取多张大图：解码阶段串行化，避免峰值内存随并发数放大。
    let _gate = IMAGE_READ_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let processed =
        crate::platform::load_and_process_image_file(target).map_err(|err| match err {
            crate::platform::ImagePrepareError::SingleTooLarge => ToolFailure::new(
                ToolErrorCode::TooLarge,
                format!("{} exceeds the 20 MiB image limit", path::display(target)),
            ),
            _ => ToolFailure::new(
                ToolErrorCode::Binary,
                format!(
                    "failed to decode image {}: {}",
                    path::display(target),
                    err.code()
                ),
            ),
        })?;
    let image = if ctx.session_id.is_empty() {
        None
    } else {
        crate::platform::archive_processed_image(&ctx.session_id, &processed)
            .ok()
            .map(|archived| crate::chat::tools::ArchivedImage {
                path: archived.archive_path,
                mime: archived.mime,
                width: archived.width,
                height: archived.height,
            })
    };
    Ok(ToolExecutionResult::Read {
        path: target.to_path_buf(),
        kind: ReadKind::Image,
        content: format!(
            "Read image {} ({}, {}x{} px)",
            path::display(target),
            processed.mime,
            processed.width,
            processed.height
        ),
        start_line: 0,
        end_line: 0,
        next_offset: None,
        truncated: false,
        line_truncated: false,
        entries_truncated: false,
        total_lines: 0,
        version: None,
        image,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    })
}

/// 读取文本文件的一段。
///
/// 未显式传入 `offset`/`limit` 且超过 [`InputCaps::file_bytes`]（16 MiB）时拒读整文件；
/// 显式传了 `offset` 或 `limit` 时走流式窗口读取（[`read_large_file_slice`]），避免把巨型文件整份读进内存。
#[allow(clippy::too_many_arguments)]
fn read_file(
    ctx: &ToolContext,
    target: &Path,
    metadata: &std::fs::Metadata,
    is_symlink: bool,
    offset: usize,
    limit: usize,
    explicit_slice: bool,
    caps: &InputCaps,
) -> ToolResult<ToolExecutionResult> {
    let len = metadata.len();
    if len > caps.file_bytes {
        if explicit_slice {
            return read_large_file_slice(target, offset, limit);
        }
        // 消息只含路径与大小，绝不含文件内容。
        return Err(ToolFailure::new(
            ToolErrorCode::TooLarge,
            format!(
                "{} is {}, larger than the {} whole-file read limit; pass offset and limit to read a slice, or use search first",
                path::display(target),
                human_size(len),
                human_size(caps.file_bytes),
            ),
        ));
    }
    let bytes =
        std::fs::read(target).map_err(|error| path::map_io_error(&error, "read", target))?;
    let source = SourceText::parse(&bytes)?;
    let total_lines = source.lines.len();
    let skill = crate::skills::match_registered_skill_path(target).map(Box::new);
    // 常规非软链文件直接复用已读字节构造 RawImage（避免重复读盘 3 次）；
    // 仅符号链接需额外读取目录项自身的链接目标元数据。
    let version = if let Some(reads) = ctx.reads.as_ref() {
        let followed = crate::platform::raw_regular_from_bytes(bytes, metadata);
        let entry = if is_symlink {
            crate::platform::read_raw(target, false)
                .map_err(|error| path::map_io_error(&error, "read", target))?
        } else {
            followed.clone()
        };
        Some(reads.record(
            &super::read_version::canonical_key(target),
            &path::display(target),
            &followed,
            &entry,
        ))
    } else {
        None
    };
    if total_lines == 0 {
        // 空文件：offset > 1 降级为软提示（带有效 file_version），不报工具红错。
        let offset_past_eof = (offset > 1).then_some(offset);
        return Ok(ToolExecutionResult::Read {
            path: target.to_path_buf(),
            kind: ReadKind::File,
            content: String::new(),
            start_line: 0,
            end_line: 0,
            next_offset: None,
            truncated: false,
            line_truncated: false,
            entries_truncated: false,
            total_lines: 0,
            version,
            image: None,
            offset_past_eof,
            large_file_slice: false,
            skill,
        });
    }
    if offset > total_lines {
        return Ok(ToolExecutionResult::Read {
            path: target.to_path_buf(),
            kind: ReadKind::File,
            content: String::new(),
            start_line: 0,
            end_line: 0,
            next_offset: None,
            truncated: false,
            line_truncated: false,
            entries_truncated: false,
            total_lines,
            version,
            image: None,
            offset_past_eof: Some(offset),
            large_file_slice: false,
            skill,
        });
    }

    let start_index = offset - 1;
    let mut content = String::new();
    let mut used_bytes = 0usize;
    let mut emitted = 0usize;
    let mut line_truncated = false;
    let budget = content_budget(target);
    for index in start_index..total_lines {
        if emitted >= limit {
            break;
        }
        let (rendered, truncated) = render_line(index + 1, &source.lines[index]);
        let cost = json_escaped_len(&rendered) + 2;
        // 至少输出一行，避免单行超限时死循环或空结果。
        if emitted > 0 && used_bytes + cost > budget {
            break;
        }
        line_truncated |= truncated;
        content.push_str(&rendered);
        content.push('\n');
        used_bytes += cost;
        emitted += 1;
    }
    let end_line = start_index + emitted;
    let next_offset = (end_line < total_lines).then_some(end_line + 1);
    Ok(ToolExecutionResult::Read {
        path: target.to_path_buf(),
        kind: ReadKind::File,
        content,
        start_line: start_index + 1,
        end_line,
        next_offset,
        truncated: next_offset.is_some() || line_truncated,
        line_truncated,
        entries_truncated: false,
        total_lines,
        version,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill,
    })
}

/// 超 16 MiB 大文件显式分页流式读取：仅扫描到目标窗口结束即停止，不把整文件读入内存。
fn read_large_file_slice(
    target: &Path,
    offset: usize,
    limit: usize,
) -> ToolResult<ToolExecutionResult> {
    let file =
        std::fs::File::open(target).map_err(|error| path::map_io_error(&error, "read", target))?;
    let mut reader = BufReader::new(file);
    let mut content = String::new();
    let mut used_bytes = 0usize;
    let mut emitted = 0usize;
    let mut line_truncated = false;
    let mut has_more = false;
    let mut seen_lines = 0usize;
    let mut raw_buf = Vec::new();
    let budget = content_budget(target);

    loop {
        raw_buf.clear();
        let n = read_line_bounded(&mut reader, &mut raw_buf, MAX_STREAM_RAW_LINE_BYTES)
            .map_err(|error| path::map_io_error(&error, "read", target))?;
        if n == 0 {
            break;
        }
        if raw_buf.contains(&0) {
            return Err(ToolFailure::new(
                ToolErrorCode::Binary,
                "file looks binary (contains NUL bytes); use a text editor instead",
            ));
        }
        // 仅跳过文件首部可选 UTF-8 BOM。
        let slice = if seen_lines == 0 && raw_buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
            &raw_buf[3..]
        } else {
            raw_buf.as_slice()
        };
        let mut line_bytes = slice;
        if line_bytes.ends_with(b"\n") {
            line_bytes = &line_bytes[..line_bytes.len() - 1];
            if line_bytes.ends_with(b"\r") {
                line_bytes = &line_bytes[..line_bytes.len() - 1];
            }
        }
        seen_lines += 1;
        if seen_lines < offset {
            continue;
        }
        if emitted >= limit {
            has_more = true;
            break;
        }
        let line_str = std::str::from_utf8(line_bytes).map_err(|err| {
            ToolFailure::new(
                ToolErrorCode::NotUtf8,
                format!(
                    "file is not valid UTF-8 (invalid byte at offset {})",
                    err.valid_up_to()
                ),
            )
        })?;
        let (rendered, truncated) = render_line(seen_lines, line_str);
        let cost = json_escaped_len(&rendered) + 2;
        if emitted > 0 && used_bytes + cost > budget {
            has_more = true;
            break;
        }
        line_truncated |= truncated;
        content.push_str(&rendered);
        content.push('\n');
        used_bytes += cost;
        emitted += 1;
    }

    if emitted == 0 {
        return Ok(ToolExecutionResult::Read {
            path: target.to_path_buf(),
            kind: ReadKind::File,
            content: String::new(),
            start_line: 0,
            end_line: 0,
            next_offset: None,
            truncated: false,
            line_truncated: false,
            entries_truncated: false,
            total_lines: seen_lines,
            version: None,
            image: None,
            offset_past_eof: (offset > seen_lines && (seen_lines > 0 || offset > 1))
                .then_some(offset),
            large_file_slice: false,
            skill: crate::skills::match_registered_skill_path(target).map(Box::new),
        });
    }

    let start_line = offset;
    let end_line = offset + emitted - 1;
    let next_offset = has_more.then_some(end_line + 1);
    Ok(ToolExecutionResult::Read {
        path: target.to_path_buf(),
        kind: ReadKind::File,
        content,
        start_line,
        end_line,
        next_offset,
        truncated: next_offset.is_some() || line_truncated,
        line_truncated,
        entries_truncated: false,
        total_lines: 0,
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: true,
        skill: crate::skills::match_registered_skill_path(target).map(Box::new),
    })
}

/// 有界按行读取：最多读 `max_bytes` 字节防止无换行大文件耗尽内存，超出部分丢弃直至下一个 `\n`。
fn read_line_bounded<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<usize> {
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            break;
        }
        let newline_pos = available.iter().position(|&b| b == b'\n');
        let consume = newline_pos.map_or(available.len(), |pos| pos + 1);
        let remaining_cap = max_bytes.saturating_sub(buf.len());
        if remaining_cap > 0 {
            let take = consume.min(remaining_cap);
            buf.extend_from_slice(&available[..take]);
        }
        reader.consume(consume);
        total += consume;
        if newline_pos.is_some() {
            break;
        }
    }
    // 若在 max_bytes 处按字节硬截断，回退末尾最多 3 字节以避免劈断合法多字节 UTF-8 字符。
    if total > buf.len() && !buf.is_empty() {
        trim_incomplete_utf8_tail(buf);
    }
    Ok(total)
}

fn trim_incomplete_utf8_tail(buf: &mut Vec<u8>) {
    let tail_start = buf.len().saturating_sub(4);
    if let Err(err) = std::str::from_utf8(&buf[tail_start..])
        && err.error_len().is_none()
    {
        buf.truncate(tail_start + err.valid_up_to());
    }
}

/// 单行输出：`{n}: {text}`，超长按字符截断并标记。
fn render_line(number: usize, line: &str) -> (String, bool) {
    let count = line.chars().count();
    if count <= MAX_READ_LINE_CHARS {
        return (format!("{number}: {line}"), false);
    }
    let head: String = line.chars().take(MAX_READ_LINE_CHARS).collect();
    (format!("{number}: {head}…[truncated]"), true)
}

/// 内容在落库 JSON 中的字节数（不含外层引号）。
///
/// `read` 的 50 KiB 输出预算按 JSON 转义后的字节计：否则一段全是引号/反斜杠的
/// 50 KiB 文本落库后会翻倍，重进会话时又会被 64 KiB 回放上限截断。
fn json_escaped_len(text: &str) -> usize {
    let mut len = text.len();
    for byte in text.bytes() {
        match byte {
            b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0c => len += 1,
            0x00..=0x1f => len += 5,
            _ => {}
        }
    }
    len
}

/// 落库 JSON 中除 `content` 外的固定元数据余量（字段名、区间、版本 token 等）。
const READ_RESULT_METADATA_BYTES: usize = 512;

/// 当前结果的 `content` 预算：总预算扣除 JSON 转义后的路径与固定元数据。
///
/// 路径也进落库 JSON；控制字符路径会按 6 字节/字符转义。把路径计入预算，
/// 才能保证整份 JSON 稳定低于 64 KiB 回放上限。
fn content_budget(target: &Path) -> usize {
    let path_bytes = json_escaped_len(&path::display(target));
    MAX_READ_BYTES.saturating_sub(path_bytes.saturating_add(READ_RESULT_METADATA_BYTES))
}

/// 字节数的人类可读格式（MB / KB 保留一位小数，字节原样）。
///
/// 只用于工具错误消息，不参与任何判定；因此无需精确到多个单位档位。
fn human_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= MIB {
        format!("{:.1} MB", value / MIB)
    } else if value >= KIB {
        format!("{:.1} KB", value / KIB)
    } else {
        format!("{bytes} bytes")
    }
}

/// 浅层子目录探测最多扫描的一级子目录数（防止超大目录慢扫描）。
const MAX_SHALLOW_SUBDIR_SCAN: usize = 64;

/// 浅层子目录探测跳过的常见构建/依赖噪音目录。
const SHALLOW_SKIP_DIRS: [&str; 6] = [
    "target",
    "node_modules",
    "dist",
    "build",
    "__pycache__",
    "vendor",
];

/// 文件不存在时附带 `cwd` 与工作区边界内的近邻路径建议
/// （行选择器误用、缺失中间目录最近父目录、Rust/JS 模块双形映射、父目录相近文件名、一级子目录同名文件）。
fn not_found_with_suggestions(ctx: &ToolContext, raw_path: &str, target: &Path) -> ToolFailure {
    let mut message = format!(
        "{} does not exist (current working directory: {})",
        path::display(target),
        path::display(&ctx.cwd)
    );
    if let Some((prefix, _selector)) = split_line_selector(raw_path)
        && let Ok(candidate) = path::resolve(ctx, prefix)
        && candidate.exists()
    {
        message.push_str(&format!(
            ". Did you mean '{}' (use offset/limit parameters instead of :line suffix)?",
            prefix
        ));
        return ToolFailure::new(ToolErrorCode::NotFound, message);
    }

    let mut suggestions = suggest_similar_paths(ctx, target);
    // 中间父目录不存在时（对齐 OpenCode `missingFolder`），仅在工作区边界内向上定位
    // 「首个缺失目录 + 最近存在父目录」，禁止越界扫描工作区外目录。
    if let Some(parent) = target.parent()
        && !parent.exists()
        && let Some((missing_dir, nearest_existing, dir_suggestions)) =
            diagnose_missing_folder(ctx, parent)
    {
        message.push_str(&format!(
            ". The folder {} does not exist. The nearest existing folder is {}",
            path::display(&missing_dir),
            path::display(&nearest_existing)
        ));
        for cand in dir_suggestions {
            if !suggestions.contains(&cand) && suggestions.len() < MAX_SUGGEST_RESULTS {
                suggestions.push(cand);
            }
        }
    }
    if !suggestions.is_empty() {
        message.push_str(&format!(". Did you mean: {}?", suggestions.join(", ")));
    }
    ToolFailure::new(ToolErrorCode::NotFound, message)
}

/// 词法归一化路径（折叠 `.` 与 `..`，不访问磁盘），用于防止 `../` 绕过 `starts_with(&ctx.cwd)` 边界校验。
fn normalize_lexical(path: &Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// 在工作区边界内向上查找首个缺失目录及其最近存在的父目录，并在该父目录中推荐相近目录名。
fn diagnose_missing_folder(
    ctx: &ToolContext,
    missing_parent: &Path,
) -> Option<(std::path::PathBuf, std::path::PathBuf, Vec<String>)> {
    let norm_cwd = normalize_lexical(&ctx.cwd);
    let norm_missing = normalize_lexical(missing_parent);
    if !norm_missing.starts_with(&norm_cwd) {
        return None;
    }
    let mut child = norm_missing;
    while let Some(parent) = child.parent() {
        if !parent.starts_with(&norm_cwd) {
            break;
        }
        if parent.exists() {
            let needle = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let mut dir_suggestions = Vec::new();
            if !needle.is_empty()
                && let Ok(read_dir) = std::fs::read_dir(parent)
            {
                let needle_lower = needle.to_ascii_lowercase();
                let mut scored: Vec<(u8, usize, String)> = Vec::new();
                for entry in read_dir.take(MAX_SUGGEST_DIR_SCAN).flatten() {
                    if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let lower = name.to_ascii_lowercase();
                    let dist = levenshtein(&needle_lower, &lower);
                    let max_dist = (needle_lower.chars().count() / 2).max(3);
                    let rank = if lower.contains(&needle_lower) || needle_lower.contains(&lower) {
                        0
                    } else if dist <= max_dist {
                        1
                    } else {
                        continue;
                    };
                    let display = parent
                        .join(&name)
                        .strip_prefix(&norm_cwd)
                        .map(path::display)
                        .unwrap_or(name);
                    scored.push((rank, dist, display));
                }
                scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
                for (_, _, cand) in scored.into_iter().take(MAX_SUGGEST_RESULTS) {
                    if !dir_suggestions.contains(&cand) {
                        dir_suggestions.push(cand);
                    }
                }
            }
            let nearest = parent.to_path_buf();
            return Some((child, nearest, dir_suggestions));
        }
        if parent == norm_cwd {
            break;
        }
        child = parent.to_path_buf();
    }
    None
}

/// 识别 `foo.rs:10` 或 `foo.rs:10-20` 形式的行选择器误用（排除 Windows 单字母盘符如 `C:`）。
fn split_line_selector(raw_path: &str) -> Option<(&str, &str)> {
    let trimmed = raw_path.trim();
    let (prefix, suffix) = trimmed.rsplit_once(':')?;
    if prefix.is_empty()
        || (prefix.len() == 1 && prefix.bytes().all(|b| b.is_ascii_alphabetic()))
        || suffix.is_empty()
        || suffix.contains('/')
        || suffix.contains('\\')
    {
        return None;
    }
    let valid = if let Some((start, end)) = suffix.split_once('-') {
        !start.is_empty()
            && !end.is_empty()
            && start.bytes().all(|b| b.is_ascii_digit())
            && end.bytes().all(|b| b.is_ascii_digit())
    } else {
        suffix.bytes().all(|b| b.is_ascii_digit())
    };
    valid.then_some((prefix, suffix))
}

/// 为不存在的路径生成最多 [`MAX_SUGGEST_RESULTS`] 条近邻候选建议。
fn suggest_similar_paths(ctx: &ToolContext, target: &Path) -> Vec<String> {
    let mut suggestions: Vec<String> = Vec::new();
    let mut push_unique = |cand: String| {
        if !suggestions.contains(&cand) && suggestions.len() < MAX_SUGGEST_RESULTS {
            suggestions.push(cand);
        }
    };

    // 1. 常见模块双形映射：`<dir>/mod.rs` ↔ `<dir>.rs`、`<dir>/index.{ts,tsx,js}` ↔ `<dir>.{ts,tsx,js}`。
    if let Some(file_name) = target.file_name().and_then(|n| n.to_str()) {
        if file_name == "mod.rs"
            && let Some(parent) = target.parent()
            && let Some(stem) = parent.file_name().and_then(|n| n.to_str())
        {
            let flat = parent.with_file_name(format!("{stem}.rs"));
            if flat.exists() {
                push_unique(path::display(&flat));
            }
        } else if let Some(stem) = file_name.strip_suffix(".rs") {
            let nested = target.with_file_name(stem).join("mod.rs");
            if nested.exists() {
                push_unique(path::display(&nested));
            }
        }
        for ext in ["ts", "tsx", "js", "jsx"] {
            if file_name == format!("index.{ext}")
                && let Some(parent) = target.parent()
                && let Some(stem) = parent.file_name().and_then(|n| n.to_str())
            {
                let flat = parent.with_file_name(format!("{stem}.{ext}"));
                if flat.exists() {
                    push_unique(path::display(&flat));
                }
            } else if let Some(stem) = file_name.strip_suffix(&format!(".{ext}")) {
                let nested = target.with_file_name(stem).join(format!("index.{ext}"));
                if nested.exists() {
                    push_unique(path::display(&nested));
                }
            }
        }
    }

    // 2. 扫描直接父目录（上限 512 条；对显式绝对路径保持既有同级匹配能力），
    //    先仅填入子串/编辑距离命中（rank <= 1），将同扩展名兜底（rank == 2）留到步骤 3 之后，
    //    避免同扩展名文件占满槽位饿死一级子目录精确同名文件探测。
    let mut same_ext_fallback: Vec<String> = Vec::new();
    if let Some(parent) = target.parent()
        && let Some(needle) = target.file_name().and_then(|n| n.to_str())
        && let Ok(read_dir) = std::fs::read_dir(parent)
    {
        let needle_lower = needle.to_ascii_lowercase();
        let needle_ext = Path::new(needle)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        let mut scored: Vec<(u8, usize, String)> = Vec::new();
        for entry in read_dir.take(MAX_SUGGEST_DIR_SCAN).flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            let dist = levenshtein(&needle_lower, &lower);
            let max_dist = (needle_lower.chars().count() / 2).max(3);
            let same_ext = needle_ext.as_deref().is_some_and(|ext| {
                Path::new(&name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            });
            let rank = if lower.contains(&needle_lower) || needle_lower.contains(&lower) {
                0
            } else if dist <= max_dist {
                1
            } else if same_ext {
                2
            } else {
                continue;
            };
            scored.push((rank, dist, name));
        }
        scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        for (rank, _, name) in scored {
            if rank <= 1 {
                push_unique(name);
            } else {
                same_ext_fallback.push(name);
            }
        }
    }

    // 3. 工作区边界内的有界 1 级子目录同名文件探测（词法归一化防 `..` 绕过，先排序再截断保证确定性）。
    let norm_cwd = normalize_lexical(&ctx.cwd);
    if suggestions.len() < MAX_SUGGEST_RESULTS
        && let Some(parent) = target.parent()
        && normalize_lexical(parent).starts_with(&norm_cwd)
        && let Some(file_name) = target.file_name().and_then(|n| n.to_str())
        && let Ok(read_dir) = std::fs::read_dir(parent)
    {
        let mut subdirs: Vec<std::path::PathBuf> = Vec::new();
        for entry in read_dir.take(MAX_SUGGEST_DIR_SCAN).flatten() {
            if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                continue;
            }
            let dir_name = entry.file_name().to_string_lossy().into_owned();
            if dir_name.starts_with('.') || SHALLOW_SKIP_DIRS.contains(&dir_name.as_str()) {
                continue;
            }
            subdirs.push(entry.path());
        }
        subdirs.sort();
        subdirs.truncate(MAX_SHALLOW_SUBDIR_SCAN);
        for subdir in subdirs {
            let candidate = subdir.join(file_name);
            if candidate.is_file() {
                let display = normalize_lexical(&candidate)
                    .strip_prefix(&norm_cwd)
                    .map(path::display)
                    .unwrap_or_else(|_| path::display(&candidate));
                if !suggestions.contains(&display) && suggestions.len() < MAX_SUGGEST_RESULTS {
                    suggestions.push(display);
                }
            }
        }
    }

    // 4. 仍有空位时补填步骤 2 的同扩展名兜底建议。
    for name in same_ext_fallback {
        if !suggestions.contains(&name) && suggestions.len() < MAX_SUGGEST_RESULTS {
            suggestions.push(name);
        }
    }
    suggestions
}

/// 轻量 Levenshtein 编辑距离（仅用于短文件名近邻匹配）。
fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

/// 列目录条目：按名称排序，`[dir]` / `[file]` 前缀，每行一个。
///
/// `offset` / `limit` 与文件读取同口径（1-based 条目序号），便于继续列出大型目录。
/// 收集阶段最多取 [`InputCaps::dir_entries`] 条，还有后续条目时停止并置 `entries_truncated`；此时
/// `total_lines` 是**已列出的条目数**而非目录的真实条目数（真实数需要全量遍历才能知道，
/// 而这正是要避免的开销），`format_for_model` 的 `truncated` 行会说明这一点。
fn read_directory(
    target: &Path,
    offset: usize,
    limit: usize,
    caps: &InputCaps,
) -> ToolResult<ToolExecutionResult> {
    let entries = std::fs::read_dir(target)
        .map_err(|error| path::map_io_error(&error, "list directory", target))?;
    let mut names: Vec<(String, bool)> = Vec::new();
    let mut entries_truncated = false;
    for entry in entries {
        if names.len() >= caps.dir_entries {
            entries_truncated = true;
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            // 单个条目读取失败按跳过处理（父目录仍可列）。
            Err(_) => continue,
        };
        let is_dir = match entry.file_type() {
            Ok(kind) if kind.is_dir() => true,
            Ok(kind) if kind.is_symlink() => std::fs::metadata(entry.path())
                .map(|meta| meta.is_dir())
                .unwrap_or(false),
            _ => false,
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        names.push((name, is_dir));
    }
    names.sort_by(|left, right| left.0.cmp(&right.0));
    let total_lines = names.len();
    if total_lines == 0 {
        return Ok(ToolExecutionResult::Read {
            path: target.to_path_buf(),
            kind: ReadKind::Directory,
            content: String::new(),
            start_line: 0,
            end_line: 0,
            next_offset: None,
            truncated: entries_truncated,
            line_truncated: false,
            entries_truncated,
            total_lines: 0,
            version: None,
            image: None,
            offset_past_eof: (offset > 1).then_some(offset),
            large_file_slice: false,
            skill: None,
        });
    }
    if offset > total_lines {
        return Ok(ToolExecutionResult::Read {
            path: target.to_path_buf(),
            kind: ReadKind::Directory,
            content: String::new(),
            start_line: 0,
            end_line: 0,
            next_offset: None,
            truncated: false,
            line_truncated: false,
            entries_truncated,
            total_lines,
            version: None,
            image: None,
            offset_past_eof: Some(offset),
            large_file_slice: false,
            skill: None,
        });
    }
    let start_index = offset - 1;
    let mut content = String::new();
    let mut used_bytes = 0usize;
    let mut emitted = 0usize;
    let budget = content_budget(target);
    for (name, is_dir) in names.iter().skip(start_index) {
        if emitted >= limit {
            break;
        }
        let rendered = format!("{} {name}", if *is_dir { "[dir]" } else { "[file]" });
        let cost = json_escaped_len(&rendered) + 2;
        if emitted > 0 && used_bytes + cost > budget {
            break;
        }
        content.push_str(&rendered);
        content.push('\n');
        used_bytes += cost;
        emitted += 1;
    }
    let end_line = start_index + emitted;
    let next_offset = (end_line < total_lines).then_some(end_line + 1);
    Ok(ToolExecutionResult::Read {
        path: target.to_path_buf(),
        kind: ReadKind::Directory,
        content,
        start_line: start_index + 1,
        end_line,
        next_offset,
        // 条目上限（收集阶段）与分页截断（输出阶段）是两件事，分别落字段。
        truncated: next_offset.is_some() || entries_truncated,
        line_truncated: false,
        entries_truncated,
        total_lines,
        // 目录不是写入目标，不产生版本 token。
        version: None,
        image: None,
        offset_past_eof: None,
        large_file_slice: false,
        skill: None,
    })
}

#[cfg(test)]
mod tests;

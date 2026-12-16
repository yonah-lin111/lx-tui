//! 只读文件预览模型：64 KiB 硬上限、二进制检测与语言推断。

use super::path::FilesPath;

/// 预览读取字节硬上限（64 KiB）。
pub const FILES_PREVIEW_MAX_BYTES: usize = 64 * 1024;
/// 二进制嗅探前缀窗口（8 KiB）。
const BINARY_SNIFF_BYTES: usize = 8 * 1024;

/// 预览载荷内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewContent {
    Loading {
        ticket: u64,
    },
    Text {
        lines: Vec<String>,
        lang: Option<String>,
        truncated: bool,
    },
    Binary {
        size: Option<u64>,
    },
    Empty,
    Failed(String),
}

/// 面板内只读文件预览状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePreviewState {
    pub path: FilesPath,
    pub file_name: String,
    pub size: Option<u64>,
    pub content: PreviewContent,
    pub scroll: usize,
}

impl FilePreviewState {
    pub fn loading(path: FilesPath, file_name: String, size: Option<u64>, ticket: u64) -> Self {
        Self {
            path,
            file_name,
            size,
            content: PreviewContent::Loading { ticket },
            scroll: 0,
        }
    }

    /// 当前预览总行数（用于滚动钳制）。
    pub fn total_lines(&self) -> usize {
        match &self.content {
            PreviewContent::Text { lines, .. } => lines.len(),
            _ => 0,
        }
    }
}

/// 将原始字节解码为受控预览内容（最多消费 `FILES_PREVIEW_MAX_BYTES`，自动识别二进制与语言）。
pub fn decode_preview_bytes(raw: &[u8], size: Option<u64>, file_name: &str) -> PreviewContent {
    if raw.is_empty() {
        return PreviewContent::Empty;
    }
    let truncated = raw.len() > FILES_PREVIEW_MAX_BYTES;
    let slice = if truncated {
        &raw[..FILES_PREVIEW_MAX_BYTES]
    } else {
        raw
    };
    let sniff = &slice[..slice.len().min(BINARY_SNIFF_BYTES)];
    if is_likely_binary(sniff) {
        return PreviewContent::Binary { size };
    }
    // 截断边界可能落在多字节 UTF-8 字符中间：按有效前缀安全解码。
    let text = match std::str::from_utf8(slice) {
        Ok(s) => s.to_string(),
        Err(err) => {
            if truncated && err.error_len().is_none() && err.valid_up_to() > 0 {
                String::from_utf8_lossy(&slice[..err.valid_up_to()]).into_owned()
            } else {
                let lossy = String::from_utf8_lossy(slice);
                let replacement_count = lossy.chars().filter(|&c| c == '\u{FFFD}').count();
                if replacement_count * 10 > slice.len().max(1) {
                    return PreviewContent::Binary { size };
                }
                lossy.into_owned()
            }
        }
    };
    let lines: Vec<String> = text
        .lines()
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect();
    if lines.is_empty() {
        return PreviewContent::Empty;
    }
    PreviewContent::Text {
        lines,
        lang: infer_highlight_lang(file_name).map(str::to_string),
        truncated,
    }
}

/// 判断字节前缀是否疑似二进制文件（含 NUL 字节或高比例非法控制字符）。
fn is_likely_binary(bytes: &[u8]) -> bool {
    if bytes.contains(&0) {
        return true;
    }
    let mut suspicious = 0usize;
    for &b in bytes {
        if b < 0x09 || (b > 0x0d && b < 0x20 && b != 0x1b) {
            suspicious += 1;
        }
    }
    suspicious * 10 > bytes.len().max(1)
}

/// 根据文件名或扩展名推断语法高亮语言标识（对齐 `ui::markdown_render::highlight::highlight_line`）。
pub fn infer_highlight_lang(file_name: &str) -> Option<&'static str> {
    let lower = file_name.to_ascii_lowercase();
    if lower == "dockerfile" || lower.ends_with(".dockerfile") {
        return Some("bash");
    }
    if lower == "makefile" || lower == "justfile" {
        return Some("bash");
    }
    let ext = lower.rsplit('.').next()?;
    if ext == lower {
        return None;
    }
    match ext {
        "rs" => Some("rust"),
        "ts" | "mts" | "cts" | "tsx" => Some("ts"),
        "js" | "mjs" | "cjs" | "jsx" => Some("js"),
        "py" | "pyi" => Some("python"),
        "go" => Some("go"),
        "json" | "jsonc" => Some("json"),
        "toml" => Some("toml"),
        "yaml" | "yml" => Some("yaml"),
        "sh" | "bash" | "zsh" => Some("bash"),
        "ps1" | "psm1" => Some("bash"),
        "sql" => Some("sql"),
        "c" | "h" => Some("c"),
        "cc" | "cpp" | "cxx" | "hpp" => Some("cpp"),
        "java" => Some("java"),
        "html" | "htm" | "xml" | "svg" => Some("html"),
        "css" | "scss" => Some("css"),
        "md" | "markdown" => Some("markdown"),
        _ => None,
    }
}

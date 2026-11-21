//! OpenClaw 多模态附件 MIME 检测、大小校验、base64 打包与超限降级逻辑。

pub mod remote;

use std::path::{Path, PathBuf};

use base64::Engine;
use serde::Serialize;

use crate::openclaw::protocol::GatewayPolicy;

pub use remote::{
    MAX_REMOTE_FOLDER_BUNDLE_BYTES, MAX_REMOTE_FOLDER_FILES, MAX_REMOTE_FOLDER_SINGLE_FILE_BYTES,
    MAX_REMOTE_IMAGE_SOURCE_BYTES, PreparedRemoteMessage, RemoteAttachmentFailure,
    pack_remote_attachments, rewrite_remote_outgoing_paths,
};

/// 附件传输模式：本机 loopback 保留路径降级兜底，远程主机走严格防失真打包管线。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentTransportMode {
    Local,
    Remote,
}

/// 预留给 JSON 信封与消息正文的线传输预算（512 KiB），防止触碰 WS 帧硬上限。
pub(crate) const FRAME_HEADROOM_BYTES: usize = 512 * 1024;

/// `chat.send` 携带的单个附件结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcChatAttachment {
    #[serde(rename = "type")]
    pub kind: String,
    pub mime_type: String,
    pub file_name: String,
    pub content: String,
}

/// 打包完成后的消息正文、直传附件与降级路径列表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedOpenClawMessage {
    pub message: String,
    pub attachments: Vec<RpcChatAttachment>,
    /// 因超限或读取失败而降级为本机绝对路径引用的文件列表（用于弹 Warning Toast）。
    pub degraded_paths: Vec<String>,
}

/// 根据文件头魔数与扩展名推断 MIME 类型。
pub fn detect_mime(path: &Path, head: &[u8]) -> &'static str {
    if head.starts_with(&[0x89, b'P', b'N', b'G']) {
        return "image/png";
    }
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg";
    }
    if head.starts_with(b"GIF8") {
        return "image/gif";
    }
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return "image/webp";
    }
    if head.starts_with(b"%PDF-") {
        return "application/pdf";
    }
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("mp4" | "m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("m4a") => "audio/mp4",
        Some("ogg") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("pdf") => "application/pdf",
        Some("json") => "application/json",
        Some("md") => "text/markdown",
        Some("csv") => "text/csv",
        Some("txt" | "rs" | "ts" | "js" | "py" | "toml" | "yaml" | "yml") => "text/plain",
        _ => "application/octet-stream",
    }
}

/// 按 `GatewayPolicy` 限额打包附件：限额内 base64 直传，超限文件与目录自动降级为绝对路径引用。
pub fn pack_attachments(
    mut message: String,
    paths: &[PathBuf],
    policy: &GatewayPolicy,
) -> PreparedOpenClawMessage {
    let mut attachments = Vec::new();
    let mut degraded_paths = Vec::new();
    let mut remaining_wire_budget = policy
        .max_payload_bytes
        .saturating_sub(FRAME_HEADROOM_BYTES);

    for path in paths {
        let Ok(meta) = std::fs::metadata(path) else {
            append_line(
                &mut message,
                &format!("[Referenced local file: {}]", path.display()),
            );
            degraded_paths.push(path.display().to_string());
            continue;
        };
        if meta.is_dir() {
            append_line(
                &mut message,
                &format!("[Referenced local folder: {}]", path.display()),
            );
            continue;
        }
        if !meta.is_file() {
            append_line(
                &mut message,
                &format!("[Referenced local file: {}]", path.display()),
            );
            degraded_paths.push(path.display().to_string());
            continue;
        }
        let ext_mime = detect_mime(path, &[]);
        let pre_limit = if ext_mime.starts_with("image/") {
            policy.max_image_bytes
        } else if ext_mime == "application/octet-stream" {
            policy.max_attachment_bytes.max(policy.max_image_bytes)
        } else {
            policy.max_attachment_bytes
        };
        let estimated_encoded_len = meta.len().div_ceil(3).saturating_mul(4);
        if meta.len() > pre_limit as u64 || estimated_encoded_len > remaining_wire_budget as u64 {
            append_line(
                &mut message,
                &format!("[Referenced local file: {}]", path.display()),
            );
            degraded_paths.push(path.display().to_string());
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            append_line(
                &mut message,
                &format!("[Referenced local file: {}]", path.display()),
            );
            degraded_paths.push(path.display().to_string());
            continue;
        };

        let head = &bytes[..bytes.len().min(16)];
        let mime = detect_mime(path, head);
        let is_image = mime.starts_with("image/");
        let limit = if is_image {
            policy.max_image_bytes
        } else {
            policy.max_attachment_bytes
        };
        let encoded_len = bytes.len().div_ceil(3).saturating_mul(4);

        if bytes.len() > limit || encoded_len > remaining_wire_budget {
            append_line(
                &mut message,
                &format!("[Referenced local file: {}]", path.display()),
            );
            degraded_paths.push(path.display().to_string());
            continue;
        }

        remaining_wire_budget = remaining_wire_budget.saturating_sub(encoded_len);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_string();
        attachments.push(RpcChatAttachment {
            kind: if is_image {
                "image".to_string()
            } else {
                "file".to_string()
            },
            mime_type: mime.to_string(),
            file_name,
            content: base64::engine::general_purpose::STANDARD.encode(&bytes),
        });
    }

    PreparedOpenClawMessage {
        message,
        attachments,
        degraded_paths,
    }
}

fn append_line(buf: &mut String, line: &str) {
    if !buf.is_empty() && !buf.ends_with('\n') {
        buf.push('\n');
    }
    buf.push_str(line);
}

//! 远程 OpenClaw 网关的 `@文件 / @图片 / @文件夹` 智能打包与防失真管线。
//!
//! 与本机 loopback 降级路径不同，远程主机无法读取本机磁盘路径：
//! - 限额内图片与普通文件直接 base64 直传；
//! - 超 `max_image_bytes` 的图片（≤ 64 MiB）在内存中按阶梯缩放重编码（绝不改写磁盘原图）；
//! - `@文件夹` 使用 `ignore::WalkBuilder` 收集目录树与 UTF-8 源码，打包为 `<folder>.bundle.txt`；
//! - 任一附件超限、不可读或超出 WS 帧预算时原子返回 `Err`，绝不回退本机绝对路径文本；
//! - 全部成功后将出站文本中的本机路径引用改写为 `[Attached ...]` 占位描述。

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::{Cursor, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};

use base64::Engine;
use ignore::WalkBuilder;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, RgbImage};

use super::{FRAME_HEADROOM_BYTES, RpcChatAttachment, detect_mime};
use crate::openclaw::protocol::GatewayPolicy;

/// 允许尝试内存压缩的原图大小硬上限（64 MiB），防止超高分辨率原图耗尽内存。
pub const MAX_REMOTE_IMAGE_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// 远程 `@folder` 单次打包最多收录的文本文件数。
pub const MAX_REMOTE_FOLDER_FILES: usize = 80;
/// 远程 `@folder` 内单个文本文件大小上限（256 KiB）。
pub const MAX_REMOTE_FOLDER_SINGLE_FILE_BYTES: u64 = 256 * 1024;
/// 远程 `@folder` 打包输出文本上限（2 MiB，同时受 `remaining_wire_budget / 2` 约束）。
pub const MAX_REMOTE_FOLDER_BUNDLE_BYTES: usize = 2 * 1024 * 1024;

const IMAGE_MAX_EDGE_STEPS: [u32; 6] = [2560, 1920, 1440, 1024, 768, 512];
const JPEG_QUALITY_STEPS: [u8; 3] = [85, 75, 65];
const FOLDER_PEEK_BYTES: usize = 8192;
const BINARY_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tiff", "ico", "pdf", "mp4", "m4v", "mov", "webm",
    "mkv", "mp3", "wav", "m4a", "ogg", "flac", "zip", "tar", "gz", "bz2", "xz", "7z", "rar", "exe",
    "dll", "so", "dylib", "wasm", "o", "a", "rlib", "rmeta", "sqlite", "db", "pyc", "class",
];
/// 打包目录时额外跳过的高敏感扩展名与文件名，避免私钥/凭据进入附件。
const SENSITIVE_EXTENSIONS: &[&str] = &["pem", "key", "p12", "pfx", "kdbx"];
const SENSITIVE_NAMES: &[&str] = &[
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
    "credentials.json",
    ".npmrc",
    ".netrc",
];

/// 单个远程附件打包失败详情（面向用户展示的英文原因）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAttachmentFailure {
    pub path: PathBuf,
    pub reason: String,
}

/// 远程附件全部校验/压缩/打包完成后的发送载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedRemoteMessage {
    pub message: String,
    pub attachments: Vec<RpcChatAttachment>,
    /// 被自动缩放压缩过的图片记录 `(file_name, original_bytes, compressed_bytes)`。
    pub compressed_images: Vec<(String, u64, usize)>,
    /// 被打包的文件夹摘要 `(folder_name, included_files, skipped_files)`。
    pub bundled_folders: Vec<(String, usize, usize)>,
}

struct PackedAttachment {
    attachment: RpcChatAttachment,
    encoded_len: usize,
    compressed_bytes: Option<usize>,
    outgoing_label: String,
}

/// 按 `GatewayPolicy` 为远程主机打包所有附件，全部成功后改写出站正文中的本机路径引用。
///
/// 任一附件失败或超出帧预算时原子返回 `Err(failures)`，绝不生成本机路径降级文本。
pub fn pack_remote_attachments(
    raw_message: String,
    paths: &[PathBuf],
    policy: &GatewayPolicy,
) -> Result<PreparedRemoteMessage, Vec<RemoteAttachmentFailure>> {
    let mut attachments = Vec::new();
    let mut compressed_images = Vec::new();
    let mut bundled_folders = Vec::new();
    let mut failures = Vec::new();
    let mut path_to_label: Vec<(PathBuf, String)> = Vec::new();

    // 预留协议帧头与消息正文后的可用线传输预算。
    let mut remaining_wire_budget = policy
        .max_payload_bytes
        .saturating_sub(FRAME_HEADROOM_BYTES)
        .saturating_sub(raw_message.len());

    for path in paths {
        let mut push_err = |reason: String| {
            failures.push(RemoteAttachmentFailure {
                path: path.clone(),
                reason,
            });
        };

        let Ok(meta) = std::fs::metadata(path) else {
            push_err(format!(
                "Attachment '{}' does not exist or cannot be accessed.",
                path.display()
            ));
            continue;
        };
        if meta.is_dir() {
            match bundle_remote_folder(path, policy.max_attachment_bytes, remaining_wire_budget) {
                Ok((packed, folder_name, included, skipped)) => {
                    remaining_wire_budget =
                        remaining_wire_budget.saturating_sub(packed.encoded_len);
                    attachments.push(packed.attachment);
                    bundled_folders.push((folder_name, included, skipped));
                    path_to_label.push((path.clone(), packed.outgoing_label));
                }
                Err(reason) => push_err(reason),
            }
            continue;
        }
        if !meta.is_file() {
            push_err(format!(
                "Attachment '{}' is not a regular file or directory.",
                path.display()
            ));
            continue;
        }
        let head = match peek_file_head(path, 16) {
            Ok(bytes) => bytes,
            Err(err) => {
                push_err(format!(
                    "Failed to read attachment '{}': {err}.",
                    path.display()
                ));
                continue;
            }
        };

        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("attachment")
            .to_string();
        let packed_res = if detect_mime(path, &head).starts_with("image/") {
            pack_remote_image(
                path,
                &file_name,
                meta.len(),
                policy.max_image_bytes,
                remaining_wire_budget,
            )
        } else {
            pack_remote_file(
                path,
                &file_name,
                meta.len(),
                policy.max_attachment_bytes,
                remaining_wire_budget,
            )
        };
        match packed_res {
            Ok(packed) => {
                remaining_wire_budget = remaining_wire_budget.saturating_sub(packed.encoded_len);
                if let Some(compressed_bytes) = packed.compressed_bytes {
                    compressed_images.push((file_name, meta.len(), compressed_bytes));
                }
                attachments.push(packed.attachment);
                path_to_label.push((path.clone(), packed.outgoing_label));
            }
            Err(reason) => push_err(reason),
        }
    }

    if !failures.is_empty() {
        return Err(failures);
    }

    let message = rewrite_remote_outgoing_paths(&raw_message, &path_to_label);
    Ok(PreparedRemoteMessage {
        message,
        attachments,
        compressed_images,
        bundled_folders,
    })
}

fn encode_attachment(
    kind: &str,
    mime: &str,
    file_name: &str,
    bytes: &[u8],
    compressed_bytes: Option<usize>,
    outgoing_label: String,
) -> PackedAttachment {
    PackedAttachment {
        attachment: RpcChatAttachment {
            kind: kind.to_string(),
            mime_type: mime.to_string(),
            file_name: file_name.to_string(),
            content: base64::engine::general_purpose::STANDARD.encode(bytes),
        },
        encoded_len: bytes.len().div_ceil(3).saturating_mul(4),
        compressed_bytes,
        outgoing_label,
    }
}

/// 打包单张远程图片：限额内直接 base64，超过 `max_image_bytes` 时在内存中降采样重编码。
fn pack_remote_image(
    path: &Path,
    file_name: &str,
    disk_len: u64,
    max_image_bytes: usize,
    remaining_wire_budget: usize,
) -> Result<PackedAttachment, String> {
    let est_encoded = disk_len.div_ceil(3).saturating_mul(4);
    if disk_len <= max_image_bytes as u64 && est_encoded <= remaining_wire_budget as u64 {
        let bytes = std::fs::read(path)
            .map_err(|err| format!("Failed to read image '{file_name}': {err}."))?;
        let actual_mime = detect_mime(path, &bytes[..bytes.len().min(16)]);
        let actual_encoded = bytes.len().div_ceil(3).saturating_mul(4);
        if bytes.len() <= max_image_bytes && actual_encoded <= remaining_wire_budget {
            return Ok(encode_attachment(
                "image",
                actual_mime,
                file_name,
                &bytes,
                None,
                format!("[Attached image: {file_name}]"),
            ));
        }
        return pack_oversized_remote_image(
            path,
            file_name,
            bytes.len() as u64,
            max_image_bytes,
            remaining_wire_budget,
        );
    }

    if disk_len <= max_image_bytes as u64 {
        return Err(format!(
            "Image '{file_name}' ({} encoded) exceeds the remaining WebSocket frame budget ({}).",
            format_bytes(est_encoded),
            format_bytes(remaining_wire_budget as u64),
        ));
    }

    pack_oversized_remote_image(
        path,
        file_name,
        disk_len,
        max_image_bytes,
        remaining_wire_budget,
    )
}

/// 在内存中缩放/重编码超限图片，绝不修改磁盘原文件。
fn pack_oversized_remote_image(
    path: &Path,
    file_name: &str,
    original_bytes: u64,
    max_image_bytes: usize,
    remaining_wire_budget: usize,
) -> Result<PackedAttachment, String> {
    if original_bytes > MAX_REMOTE_IMAGE_SOURCE_BYTES {
        return Err(format!(
            "Image '{file_name}' ({}) exceeds the maximum source size ({}) allowed for in-memory compression.",
            format_bytes(original_bytes),
            format_bytes(MAX_REMOTE_IMAGE_SOURCE_BYTES),
        ));
    }

    let img = image::open(path).map_err(|err| {
        format!(
            "Image '{file_name}' ({}) exceeds the remote image limit ({}) and could not be decoded for compression: {err}.",
            format_bytes(original_bytes),
            format_bytes(max_image_bytes as u64),
        )
    })?;

    let (mime, compressed) = compress_image_to_budget(
        &img,
        file_name,
        original_bytes,
        max_image_bytes,
        remaining_wire_budget,
    )?;
    let compressed_len = compressed.len();
    Ok(encode_attachment(
        "image",
        mime,
        file_name,
        &compressed,
        Some(compressed_len),
        format!("[Attached image: {file_name}]"),
    ))
}

/// 按最大边阶梯与质量阶梯尝试内存编码，返回首个同时满足图片限额和线预算的结果。
fn compress_image_to_budget(
    img: &DynamicImage,
    file_name: &str,
    original_bytes: u64,
    max_image_bytes: usize,
    remaining_wire_budget: usize,
) -> Result<(&'static str, Vec<u8>), String> {
    let fits = |len: usize| {
        len <= max_image_bytes && len.div_ceil(3).saturating_mul(4) <= remaining_wire_budget
    };
    let resize = |edge: u32| -> Cow<'_, DynamicImage> {
        if img.width() <= edge && img.height() <= edge {
            Cow::Borrowed(img)
        } else {
            Cow::Owned(img.resize(edge, edge, FilterType::Triangle))
        }
    };
    let has_transparency = img.color().has_alpha()
        && match img {
            DynamicImage::ImageRgba8(buf) => buf.pixels().any(|p| p.0[3] < 255),
            DynamicImage::ImageLumaA8(buf) => buf.pixels().any(|p| p.0[1] < 255),
            _ => img.to_rgba8().pixels().any(|p| p.0[3] < 255),
        };

    if has_transparency {
        // 含真实透明像素的图片优先保留 PNG 透明度；仍超限再铺白底转 JPEG。
        for edge in IMAGE_MAX_EDGE_STEPS {
            let mut buf = Vec::new();
            if resize(edge)
                .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
                .is_ok()
                && fits(buf.len())
            {
                return Ok(("image/png", buf));
            }
        }
    }

    for edge in IMAGE_MAX_EDGE_STEPS {
        let resized = resize(edge);
        let rgb: Cow<'_, RgbImage> = if has_transparency {
            Cow::Owned(flatten_alpha_on_white(resized.as_ref()))
        } else {
            match resized.as_ref() {
                DynamicImage::ImageRgb8(existing) => Cow::Borrowed(existing),
                other => Cow::Owned(other.to_rgb8()),
            }
        };
        for quality in JPEG_QUALITY_STEPS {
            let mut buf = Vec::new();
            let mut encoder = JpegEncoder::new_with_quality(&mut buf, quality);
            if encoder.encode_image(rgb.as_ref()).is_ok() && fits(buf.len()) {
                return Ok(("image/jpeg", buf));
            }
        }
    }

    Err(format!(
        "Image '{file_name}' ({}) could not be compressed within the remote image limit ({}) and remaining frame budget ({}).",
        format_bytes(original_bytes),
        format_bytes(max_image_bytes as u64),
        format_bytes(remaining_wire_budget as u64),
    ))
}

/// 将带透明通道的图像合成到纯白背景上，以便输出为 JPEG。
fn flatten_alpha_on_white(img: &DynamicImage) -> RgbImage {
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    RgbImage::from_fn(width, height, |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        if a == 255 {
            image::Rgb([r, g, b])
        } else if a == 0 {
            image::Rgb([255, 255, 255])
        } else {
            let (alpha, inv) = (u16::from(a), 255 - u16::from(a));
            image::Rgb([
                ((u16::from(r) * alpha + 255 * inv + 127) / 255) as u8,
                ((u16::from(g) * alpha + 255 * inv + 127) / 255) as u8,
                ((u16::from(b) * alpha + 255 * inv + 127) / 255) as u8,
            ])
        }
    })
}

/// 打包非图片普通文件：严守 `max_attachment_bytes` 与剩余线预算。
fn pack_remote_file(
    path: &Path,
    file_name: &str,
    disk_len: u64,
    max_attachment_bytes: usize,
    remaining_wire_budget: usize,
) -> Result<PackedAttachment, String> {
    check_file_budget(
        file_name,
        disk_len,
        max_attachment_bytes,
        remaining_wire_budget,
    )?;
    let bytes = std::fs::read(path)
        .map_err(|err| format!("Failed to read attachment '{file_name}': {err}."))?;
    check_file_budget(
        file_name,
        bytes.len() as u64,
        max_attachment_bytes,
        remaining_wire_budget,
    )?;
    let mime = detect_mime(path, &bytes[..bytes.len().min(16)]);
    Ok(encode_attachment(
        "file",
        mime,
        file_name,
        &bytes,
        None,
        format!("[Attached file: {file_name}]"),
    ))
}

fn check_file_budget(
    file_name: &str,
    raw_len: u64,
    max_attachment_bytes: usize,
    remaining_wire_budget: usize,
) -> Result<(), String> {
    if raw_len > max_attachment_bytes as u64 {
        return Err(format!(
            "File '{file_name}' ({}) exceeds the remote attachment limit ({}).",
            format_bytes(raw_len),
            format_bytes(max_attachment_bytes as u64),
        ));
    }
    let encoded_len = raw_len.div_ceil(3).saturating_mul(4);
    if encoded_len > remaining_wire_budget as u64 {
        return Err(format!(
            "File '{file_name}' ({} encoded) exceeds the remaining WebSocket frame budget ({}).",
            format_bytes(encoded_len),
            format_bytes(remaining_wire_budget as u64),
        ));
    }
    Ok(())
}

enum FolderFileRead {
    Text(String),
    Skip,
}

fn read_folder_text_file(
    file_path: &Path,
    meta_len: u64,
    folder_name: &str,
    rel_path: &str,
) -> Result<FolderFileRead, String> {
    let is_binary_ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            let lower = ext.to_ascii_lowercase();
            BINARY_EXTENSIONS.contains(&lower.as_str())
                || SENSITIVE_EXTENSIONS.contains(&lower.as_str())
        });
    let name = file_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let sensitive = is_binary_ext || SENSITIVE_NAMES.iter().any(|n| name.eq_ignore_ascii_case(n));
    if sensitive {
        return Ok(FolderFileRead::Skip);
    }
    if meta_len > MAX_REMOTE_FOLDER_SINGLE_FILE_BYTES {
        // 先读 8 KiB 嗅探：二进制大文件直接跳过，确定为大文本再按单文件超限阻断。
        let Ok(head) = peek_file_head(file_path, FOLDER_PEEK_BYTES) else {
            return Ok(FolderFileRead::Skip);
        };
        let invalid_prefix = head.contains(&0)
            || std::str::from_utf8(&head)
                .is_err_and(|err| (head.len() as u64) >= meta_len || err.error_len().is_some());
        if invalid_prefix {
            return Ok(FolderFileRead::Skip);
        }
        return Err(format!(
            "Folder '{folder_name}' contains file '{rel_path}' ({}) exceeding the {} single-file bundle limit; please reference a narrower subfolder or single file.",
            format_bytes(meta_len),
            format_bytes(MAX_REMOTE_FOLDER_SINGLE_FILE_BYTES),
        ));
    }
    let Ok(raw) = std::fs::read(file_path) else {
        return Ok(FolderFileRead::Skip);
    };
    if raw.contains(&0) {
        return Ok(FolderFileRead::Skip);
    }
    Ok(String::from_utf8(raw).map_or(FolderFileRead::Skip, FolderFileRead::Text))
}

/// 将目录按 `.gitignore` 规则收集为单份 `<folder_name>.bundle.txt` 结构化文本附件。
fn bundle_remote_folder(
    root: &Path,
    max_attachment_bytes: usize,
    remaining_wire_budget: usize,
) -> Result<(PackedAttachment, String, usize, usize), String> {
    let folder_name = root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("folder")
        .to_string();
    let bundle_name = format!("{folder_name}.bundle.txt");
    let bundle_byte_limit = MAX_REMOTE_FOLDER_BUNDLE_BYTES
        .min(max_attachment_bytes)
        .min(remaining_wire_budget / 2);

    // 仅当目录位于 git 仓库内时才向上查找父级 `.gitignore`，避免无 git 临时目录被 `~/.gitignore` 吞空。
    let has_git_ancestor = root
        .ancestors()
        .any(|ancestor| ancestor.join(".git").exists());
    let walker = WalkBuilder::new(root)
        .hidden(true)
        .ignore(true)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(false)
        .parents(has_git_ancestor)
        .require_git(has_git_ancestor)
        .follow_links(false)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(|entry| {
            entry.depth() == 0
                || (!entry.file_type().is_some_and(|k| k.is_symlink())
                    && !matches!(
                        entry.file_name().to_str(),
                        Some(".git" | "node_modules" | "target")
                    ))
        })
        .build();

    let mut sections: Vec<(String, String)> = Vec::new();
    let mut skipped_files = 0usize;

    for entry_res in walker {
        let Ok(entry) = entry_res else {
            skipped_files += 1;
            continue;
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            skipped_files += 1;
            continue;
        };
        let rel_path = entry
            .path()
            .strip_prefix(root)
            .unwrap_or(entry.path())
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        match read_folder_text_file(entry.path(), meta.len(), &folder_name, &rel_path)? {
            FolderFileRead::Skip => skipped_files += 1,
            FolderFileRead::Text(text) => {
                if sections.len() >= MAX_REMOTE_FOLDER_FILES {
                    return Err(format!(
                        "Folder '{folder_name}' exceeds the {MAX_REMOTE_FOLDER_FILES}-file bundle limit; please reference a narrower subfolder or single file."
                    ));
                }
                sections.push((rel_path, text));
            }
        }
    }

    let included_files = sections.len();
    if included_files == 0 {
        return Err(format!(
            "Folder '{folder_name}' contains no readable text files to bundle (skipped {skipped_files} binary or unreadable files); please reference a narrower subfolder or single file."
        ));
    }

    let bundle_text = format_folder_bundle(&folder_name, &sections, skipped_files);
    if bundle_text.len() > bundle_byte_limit {
        return Err(format!(
            "Folder '{folder_name}' bundle ({}) exceeds the {} limit; please reference a narrower subfolder or single file.",
            format_bytes(bundle_text.len() as u64),
            format_bytes(bundle_byte_limit as u64),
        ));
    }

    let label = format!("[Attached folder bundle: {bundle_name} ({included_files} files)]");
    let packed = encode_attachment(
        "file",
        "text/plain",
        &bundle_name,
        bundle_text.as_bytes(),
        None,
        label,
    );
    Ok((packed, folder_name, included_files, skipped_files))
}

fn format_folder_bundle(folder: &str, sections: &[(String, String)], skipped: usize) -> String {
    let mut out = format!(
        "# Folder Bundle: {folder}\nFiles included: {} (skipped binary/unreadable: {skipped})\n\n## Directory Tree\n{folder}/\n",
        sections.len()
    );
    let mut printed_dirs: BTreeSet<String> = BTreeSet::new();
    for (rel, _) in sections {
        let parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
        let mut dir_prefix = String::new();
        for (depth, dir) in parts.iter().take(parts.len().saturating_sub(1)).enumerate() {
            if !dir_prefix.is_empty() {
                dir_prefix.push('/');
            }
            dir_prefix.push_str(dir);
            if printed_dirs.insert(dir_prefix.clone()) {
                out.push_str(&format!("{}{dir}/\n", "  ".repeat(depth + 1)));
            }
        }
        if let Some(name) = parts.last() {
            out.push_str(&format!("{}{name}\n", "  ".repeat(parts.len())));
        }
    }
    out.push_str("\n## File Contents\n");
    for (rel_path, content) in sections {
        out.push_str(&format!("\n=== BEGIN FILE: {rel_path} ===\n{content}"));
        if !content.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&format!("=== END FILE: {rel_path} ===\n"));
    }
    out
}

fn peek_file_head(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0u8; max_bytes];
    let n = file.read(&mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} B")
    }
}

/// 将发往远程网关的出站正文中的本机路径引用改写为可读附件占位文本，避免远端模型误判本机路径存在。
///
/// 仅在一次性扫描原文后统一替换非重叠区间，防止替换文案本身被二次命中；代码围栏内文本保持原样。
pub fn rewrite_remote_outgoing_paths(
    raw_message: &str,
    replacements: &[(PathBuf, String)],
) -> String {
    if raw_message.is_empty() || replacements.is_empty() {
        return raw_message.to_string();
    }

    let entries: Vec<RewriteEntry> = replacements
        .iter()
        .map(|(path, label)| RewriteEntry {
            raw: path.clone(),
            canonical: std::fs::canonicalize(path).ok(),
            label: label.clone(),
        })
        .collect();

    let mut claimed: Vec<(Range<usize>, String)> = Vec::new();
    collect_refer_token_spans(raw_message, &entries, &mut claimed);
    collect_at_mention_spans(raw_message, &entries, &mut claimed);

    // 收集原始与 canonical 路径文本变体，按长度降序优先匹配更具体路径。
    let mut raw_candidates: Vec<(String, &str)> = Vec::new();
    for entry in &entries {
        for candidate_path in std::iter::once(&entry.raw).chain(entry.canonical.iter()) {
            let s = trim_trailing_slash_str(&candidate_path.to_string_lossy()).to_string();
            if !s.is_empty() && !raw_candidates.iter().any(|(existing, _)| existing == &s) {
                raw_candidates.push((s, entry.label.as_str()));
            }
        }
    }
    raw_candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.0.len()));

    collect_quoted_path_spans(raw_message, &raw_candidates, &mut claimed);
    collect_raw_path_spans(raw_message, &raw_candidates, &mut claimed);

    if claimed.is_empty() {
        return raw_message.to_string();
    }

    claimed.sort_by_key(|(range, _)| range.start);
    let mut out = String::with_capacity(raw_message.len());
    let mut cursor = 0;
    for (range, label) in claimed {
        if range.start < cursor || range.end > raw_message.len() {
            continue;
        }
        out.push_str(&raw_message[cursor..range.start]);
        out.push_str(&label);
        cursor = range.end;
    }
    out.push_str(&raw_message[cursor..]);
    out
}

struct RewriteEntry {
    raw: PathBuf,
    canonical: Option<PathBuf>,
    label: String,
}

fn overlaps_claimed(claimed: &[(Range<usize>, String)], range: &Range<usize>) -> bool {
    claimed
        .iter()
        .any(|(r, _)| r.start < range.end && range.start < r.end)
}

fn collect_refer_token_spans(
    text: &str,
    entries: &[RewriteEntry],
    claimed: &mut Vec<(Range<usize>, String)>,
) {
    const PREFIX: &str = "@[refer-";
    let mut index = 0;
    while let Some(offset) = text[index..].find(PREFIX) {
        let at = index + offset;
        let line_start = text[..at].rfind('\n').map_or(0, |idx| idx + 1);
        if !open_fence(&text[..at])
            && !inline_code_open(&text[line_start..at])
            && let Some((range, kind, decoded_path)) = parse_refer_token(text, at)
            && matches!(kind, "file" | "image" | "folder")
            && !overlaps_claimed(claimed, &range)
            && let Some(label) = match_entry_label(&decoded_path, entries)
        {
            index = range.end;
            claimed.push((range, label.to_string()));
            continue;
        }
        index = at + PREFIX.len();
    }
}

fn parse_refer_token(text: &str, at: usize) -> Option<(Range<usize>, &str, String)> {
    const PREFIX: &str = "@[refer-";
    let rest = text.get(at + PREFIX.len()..)?;
    let type_end = rest.find(']')?;
    let kind = rest.get(..type_end)?;
    if rest.as_bytes().get(type_end + 1) != Some(&b'(') {
        return None;
    }
    let body_start = at + PREFIX.len() + type_end + 2;
    let mut escaped = false;
    let mut body_end = None;
    let mut decoded = String::new();
    for (offset, ch) in text.get(body_start..)?.char_indices() {
        if escaped {
            if !matches!(ch, '\\' | '(' | ')' | ' ') {
                decoded.push('\\');
            }
            decoded.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            ')' => {
                body_end = Some(body_start + offset);
                break;
            }
            _ => decoded.push(ch),
        }
    }
    Some((at..body_end? + 1, kind, decoded))
}

fn collect_at_mention_spans(
    text: &str,
    entries: &[RewriteEntry],
    claimed: &mut Vec<(Range<usize>, String)>,
) {
    let mut index = 0;
    while let Some(offset) = text[index..].find('@') {
        let at = index + offset;
        let boundary = text[..at]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
        if !boundary || open_fence(&text[..at]) {
            index = at + 1;
            continue;
        }
        let mut end = at + 1;
        for ch in text[end..].chars() {
            if ch.is_whitespace() || ch == '@' || ",;:!?()[]{}，。；：！？、…".contains(ch)
            {
                break;
            }
            end += ch.len_utf8();
        }
        let range = at..end;
        let raw = &text[range.clone()];
        if end > at + 1
            && !raw.starts_with("@[refer-")
            && !raw.starts_with("@ref/")
            && !overlaps_claimed(claimed, &range)
        {
            if let Some(label) = match_entry_label(&raw[1..], entries) {
                claimed.push((range, label.to_string()));
            } else if raw[1..].ends_with('.')
                && raw.len() > 2
                && let Some(label) = match_entry_label(&raw[1..raw.len() - 1], entries)
            {
                let trimmed = at..end - 1;
                if !overlaps_claimed(claimed, &trimmed) {
                    claimed.push((trimmed, label.to_string()));
                }
            }
        }
        index = end;
    }
}

fn collect_quoted_path_spans(
    text: &str,
    candidates: &[(String, &str)],
    claimed: &mut Vec<(Range<usize>, String)>,
) {
    for (needle, label) in candidates {
        for pattern in [
            format!("\"{needle}\""),
            format!("\"{needle}/\""),
            format!("'{needle}'"),
            format!("'{needle}/'"),
        ] {
            let mut search_from = 0;
            while let Some(offset) = text[search_from..].find(&pattern) {
                let start = search_from + offset;
                let end = start + pattern.len();
                let range = start..end;
                let line_start = text[..start].rfind('\n').map_or(0, |idx| idx + 1);
                if !open_fence(&text[..start])
                    && !inline_code_open(&text[line_start..start])
                    && !overlaps_claimed(claimed, &range)
                {
                    claimed.push((range, (*label).to_string()));
                }
                search_from = end;
            }
        }
    }
}

fn collect_raw_path_spans(
    text: &str,
    candidates: &[(String, &str)],
    claimed: &mut Vec<(Range<usize>, String)>,
) {
    let is_path_char =
        |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '/' | '\\');
    for (needle, label) in candidates {
        let mut search_from = 0;
        while let Some(offset) = text[search_from..].find(needle.as_str()) {
            let mut start = search_from + offset;
            let mut end = start + needle.len();
            // `@/path with spaces` 的 `@` 一并替换，避免残留孤立 `@`。
            if start > 0 && text.as_bytes()[start - 1] == b'@' {
                start -= 1;
            }
            let line_start = text[..start].rfind('\n').map_or(0, |idx| idx + 1);
            if open_fence(&text[..start])
                || inline_code_open(&text[line_start..start])
                || !text[..start]
                    .chars()
                    .next_back()
                    .is_none_or(|ch| !is_path_char(ch) && ch != '.')
            {
                search_from = end;
                continue;
            }
            // 文件夹尾部可带可选 `/`；若 `/` 后紧接路径字符说明它是更长路径的前缀，不可替换。
            let right_ok = if text[end..].starts_with('/') && !needle.ends_with('/') {
                if text[end + 1..]
                    .chars()
                    .next()
                    .is_some_and(|ch| is_path_char(ch) || ch == '.')
                {
                    false
                } else {
                    end += 1;
                    true
                }
            } else {
                match text[end..].chars().next() {
                    None => true,
                    Some('.') => !text[end + 1..].chars().next().is_some_and(is_path_char),
                    Some(ch) => !is_path_char(ch),
                }
            };
            let range = start..end;
            if right_ok && !overlaps_claimed(claimed, &range) {
                claimed.push((range, (*label).to_string()));
            }
            search_from = end;
        }
    }
}

fn match_entry_label<'a>(candidate: &str, entries: &'a [RewriteEntry]) -> Option<&'a str> {
    let normalized = trim_trailing_slash_str(candidate);
    if normalized.is_empty() {
        return None;
    }
    let cand_path = Path::new(normalized);

    for entry in entries {
        let raw_trimmed = entry.raw.to_str().map_or(entry.raw.as_path(), |s| {
            Path::new(trim_trailing_slash_str(s))
        });
        if raw_trimmed == cand_path {
            return Some(entry.label.as_str());
        }
    }
    if let Ok(cand_canon) = std::fs::canonicalize(cand_path) {
        for entry in entries {
            if entry.canonical.as_ref() == Some(&cand_canon) {
                return Some(entry.label.as_str());
            }
        }
    }
    if cand_path.is_relative() {
        let mut matched: Option<&str> = None;
        for entry in entries {
            if entry.raw.ends_with(cand_path) {
                if matched.is_some() {
                    return None;
                }
                matched = Some(entry.label.as_str());
            }
        }
        return matched;
    }
    None
}

fn trim_trailing_slash_str(raw: &str) -> &str {
    if raw == "/" {
        raw
    } else {
        raw.trim_end_matches('/')
    }
}

fn open_fence(text: &str) -> bool {
    let mut open: Option<(u8, usize)> = None;
    for line in text.lines() {
        let trimmed = line.trim_start_matches(' ');
        let Some(marker) = trimmed.bytes().next().filter(|&b| b == b'`' || b == b'~') else {
            continue;
        };
        let len = trimmed.bytes().take_while(|&b| b == marker).count();
        if line.len() - trimmed.len() <= 3 && len >= 3 {
            open = match open {
                None => Some((marker, len)),
                Some((om, ol)) if om == marker && len >= ol => None,
                current => current,
            };
        }
    }
    open.is_some()
}

fn inline_code_open(line_prefix: &str) -> bool {
    let (mut rest, mut open_ticks) = (line_prefix, None::<usize>);
    while let Some(pos) = rest.find('`') {
        let ticks = rest[pos..].bytes().take_while(|&b| b == b'`').count();
        open_ticks = match open_ticks {
            None => Some(ticks),
            Some(n) if n == ticks => None,
            current => current,
        };
        rest = &rest[pos + ticks..];
    }
    open_ticks.is_some()
}

#[cfg(test)]
mod tests;

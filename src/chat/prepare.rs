//! 用户消息发送前准备：解析引用、读取/解码图片、去重、限额检查与模型图片装配。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::app::markdown::{ReferKind, parse_references};
use crate::chat::events::ModelImage;
use crate::db::chat::{MessageAttachmentInput, MessageAttachmentKind};
use crate::platform::{
    MAX_ATTACHED_IMAGES, MAX_TOTAL_IMAGE_RAW_BYTES, ProcessedImage, load_and_process_image_file,
    sniff_image_file,
};

mod web;

pub use crate::platform::ImagePrepareError;
pub use web::{
    AI_WEB_SYSTEM_PROMPT_CLOSE_TAG, AI_WEB_SYSTEM_PROMPT_OPEN_TAG, AiWebPrepareError,
    PreparedAiWebMessage, is_image_filename, prepare_ai_web_message,
    prepare_ai_web_message_with_spans, strip_ai_web_injected_prompt, wrap_ai_web_prompt,
};

/// 草稿中的图片附件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftImageAttachment {
    pub id: String,
    pub image: ProcessedImage,
}

/// skill 引用读取失败或超限的结构化提示（渲染层据此弹窗格内 toast）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillNotice {
    /// 注入正文超过 8000 字节，已被截断。
    Truncated { name: String },
    /// 读取失败。
    LoadFailed { name: String, reason: String },
}

/// 准备完成的用户消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedUserMessage {
    /// 原始用户输入文本（保留所有原始标记）。
    pub raw_text: String,
    /// 准备写入数据库的附件列表（含元数据与图片数据）。
    pub attachments: Vec<MessageAttachmentInput>,
    /// 准备提供给模型的去重图片列表。
    pub model_images: Vec<ModelImage>,
    /// skill 引用读取失败或截断的提示（不阻止发送）。
    pub warnings: Vec<String>,
    /// skill 提示的结构化形式（toast 文案）。
    pub skill_notices: Vec<SkillNotice>,
}

/// 计算有效的 `@` 引用解析根目录：当首选目录已从磁盘删除且提供了存在的回退目录
/// （如工作区启动目录）时自动回退，避免失效的 `mention_cwd` 阻断发送或 steer 提交。
pub fn effective_reference_root<'a>(
    reference_root: &'a Path,
    fallback_root: Option<&'a Path>,
) -> &'a Path {
    if !reference_root.is_dir()
        && let Some(fallback) = fallback_root
        && fallback.is_dir()
    {
        fallback
    } else {
        reference_root
    }
}

/// 从原始输入及其追踪区间中提取经 `trim()` 对齐后的 `FileMention` 字节区间列表。
pub fn tracked_mention_ranges_for_trimmed(
    raw_input: &str,
    spans: &crate::app::markdown::TrackedSpans,
) -> Vec<std::ops::Range<usize>> {
    let lead = raw_input.len().saturating_sub(raw_input.trim_start().len());
    let trimmed_end = raw_input.trim_end().len();
    if lead >= trimmed_end {
        return Vec::new();
    }
    spans
        .as_slice()
        .iter()
        .filter(|span| {
            span.kind == crate::app::markdown::TrackedSpanKind::FileMention
                && span.range.start >= lead
                && span.range.end <= trimmed_end
                && span.range.start < span.range.end
        })
        .map(|span| (span.range.start - lead)..(span.range.end - lead))
        .collect()
}

/// 准备一条用户消息，并在 `reference_root` 已从磁盘删除时容错回退到 `fallback_root`。
pub fn prepare_user_message_with_fallback(
    reference_root: &Path,
    fallback_root: Option<&Path>,
    raw_text: &str,
    draft_images: &[DraftImageAttachment],
) -> Result<PreparedUserMessage, ImagePrepareError> {
    prepare_user_message_with_fallback_and_spans(
        reference_root,
        fallback_root,
        raw_text,
        draft_images,
        &[],
    )
}

/// 静态远程主机引用快照（序列化进 `MessageAttachmentMeta.source_path`，不查连接状态）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RemoteReferenceSnapshot {
    pub host_id: String,
    pub name: String,
    pub os: Option<String>,
    pub ip: String,
    pub username: String,
    pub auth_type: String,
    pub display_target: String,
    pub password: String,
}

impl RemoteReferenceSnapshot {
    pub fn from_host(host: &crate::config::remote::RemoteHostConfig) -> Self {
        let auth_type = match host.auth_type {
            crate::config::remote::RemoteAuthType::Password => "password",
            crate::config::remote::RemoteAuthType::Publickey => "publickey",
        };
        Self {
            host_id: host.id.clone(),
            name: host.name.clone(),
            os: host
                .os
                .map(|os| crate::config::remote::RemoteOs::as_str(os).to_string()),
            ip: host.ip.clone(),
            username: host.username.clone(),
            auth_type: auth_type.to_string(),
            display_target: host.display_target(),
            password: host.password.clone(),
        }
    }
}

/// 准备一条用户消息（携带编辑器追踪的 `@` 提及字节区间），并在 `reference_root` 失效时回退到 `fallback_root`。
pub fn prepare_user_message_with_fallback_and_spans(
    reference_root: &Path,
    fallback_root: Option<&Path>,
    raw_text: &str,
    draft_images: &[DraftImageAttachment],
    extra_mention_ranges: &[std::ops::Range<usize>],
) -> Result<PreparedUserMessage, ImagePrepareError> {
    prepare_user_message_with_fallback_and_spans_and_remote(
        reference_root,
        fallback_root,
        raw_text,
        draft_images,
        extra_mention_ranges,
        None,
    )
}

/// 准备一条用户消息（支持解析 `@[refer-remote](host_id)` 静态主机快照），并在 `reference_root` 失效时回退。
pub fn prepare_user_message_with_fallback_and_spans_and_remote(
    reference_root: &Path,
    fallback_root: Option<&Path>,
    raw_text: &str,
    draft_images: &[DraftImageAttachment],
    extra_mention_ranges: &[std::ops::Range<usize>],
    remote_settings: Option<&crate::config::remote::RemoteSettings>,
) -> Result<PreparedUserMessage, ImagePrepareError> {
    let root = effective_reference_root(reference_root, fallback_root);
    prepare_user_message_with_spans_and_remote(
        root,
        raw_text,
        draft_images,
        extra_mention_ranges,
        remote_settings,
    )
}

/// 准备一条用户消息。
///
/// 1. 提取所有直接草稿附件；
/// 2. 解析文本中的 `@[refer-*](path)` 显式引用；
/// 3. 解析文本中的 `@相对路径` 有效引用（跳过代码围栏）；
/// 4. 尝试解析 `@ref/` 唯一短引用；
/// 5. 校验图片存在性、格式与 20 MiB/张、4 张/条、40 MiB/条总量预算；
/// 6. 对规范化路径或二进制相同的图片去重（模型只发一份，显示行仍保留位置）。
///
/// 文本引用不在准备阶段丢弃：每个出现位置都保留 marker，供标题剥离、`/rewind`
/// 回填与 Web prompt 清洗使用；重复展示由 UI 按目标收敛。
pub fn prepare_user_message(
    workspace_root: &Path,
    raw_text: &str,
    draft_images: &[DraftImageAttachment],
) -> Result<PreparedUserMessage, ImagePrepareError> {
    prepare_user_message_with_spans_and_remote(workspace_root, raw_text, draft_images, &[], None)
}

/// 准备一条用户消息，并优先消费编辑器追踪的 `@` 提及区间（支持含空格或特殊字符的路径）。
pub fn prepare_user_message_with_spans(
    workspace_root: &Path,
    raw_text: &str,
    draft_images: &[DraftImageAttachment],
    extra_mention_ranges: &[std::ops::Range<usize>],
) -> Result<PreparedUserMessage, ImagePrepareError> {
    prepare_user_message_with_spans_and_remote(
        workspace_root,
        raw_text,
        draft_images,
        extra_mention_ranges,
        None,
    )
}

/// 准备一条用户消息（支持解析 `@[refer-remote](host_id)` 静态主机快照）。
pub fn prepare_user_message_with_spans_and_remote(
    workspace_root: &Path,
    raw_text: &str,
    draft_images: &[DraftImageAttachment],
    extra_mention_ranges: &[std::ops::Range<usize>],
    remote_settings: Option<&crate::config::remote::RemoteSettings>,
) -> Result<PreparedUserMessage, ImagePrepareError> {
    if raw_text.trim().is_empty() && draft_images.is_empty() {
        return Err(ImagePrepareError::NotAnImage);
    }

    let mut attachments: Vec<MessageAttachmentInput> = Vec::new();
    let mut unique_images: Vec<ProcessedImage> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut skill_notices: Vec<SkillNotice> = Vec::new();
    let mut total_original_bytes: usize = 0;

    // 已处理的文本区间，避免重复命中
    let mut claimed_ranges: Vec<(usize, usize)> = Vec::new();

    // 辅助闭包：向 unique_images 追加图片并检查去重与限额
    let mut add_unique_image = |img: ProcessedImage| -> Result<(), ImagePrepareError> {
        let is_dup = unique_images.iter().any(|existing| {
            if let (Some(p1), Some(p2)) = (&existing.source_path, &img.source_path)
                && let (Ok(c1), Ok(c2)) = (std::fs::canonicalize(p1), std::fs::canonicalize(p2))
                && c1 == c2
            {
                return true;
            }
            existing.bytes == img.bytes
        });

        if !is_dup {
            if unique_images.len() + 1 > MAX_ATTACHED_IMAGES {
                return Err(ImagePrepareError::TooManyImages);
            }
            if total_original_bytes.saturating_add(img.original_byte_count)
                > MAX_TOTAL_IMAGE_RAW_BYTES
            {
                return Err(ImagePrepareError::TotalTooLarge);
            }
            total_original_bytes = total_original_bytes.saturating_add(img.original_byte_count);
            unique_images.push(img);
        }
        Ok(())
    };

    // 1. 处理直接草稿附件（测试或预准备附件）
    for draft in draft_images {
        add_unique_image(draft.image.clone())?;
        let source_path = draft
            .image
            .source_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| draft.image.source_name.clone());
        attachments.push(MessageAttachmentInput {
            kind: MessageAttachmentKind::Image,
            label: draft.image.source_name.clone(),
            marker_start: None,
            marker_end: None,
            source_path: Some(source_path),
            mime: Some(draft.image.mime.clone()),
            width: Some(draft.image.width),
            height: Some(draft.image.height),
        });
    }

    // 2. 解析显式 `@[refer-*](path)` 引用（忽略折叠粘贴块内部内容）
    let masked = crate::app::paste::mask_pasted_text(raw_text);
    let explicit_refs = parse_references(&masked);
    for reference in &explicit_refs {
        let range_start = reference.range.start;
        let mut range_end = reference.range.end;
        if raw_text[range_end..].starts_with(' ') {
            range_end += 1;
        }
        claimed_ranges.push((range_start, range_end));

        match reference.kind {
            ReferKind::Folder => {
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::Folder,
                    label: reference.path.clone(),
                    marker_start: Some(range_start),
                    marker_end: Some(range_end),
                    source_path: Some(reference.path.clone()),
                    mime: None,
                    width: None,
                    height: None,
                });
            }
            ReferKind::File => {
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::File,
                    label: reference.path.clone(),
                    marker_start: Some(range_start),
                    marker_end: Some(range_end),
                    source_path: Some(reference.path.clone()),
                    mime: None,
                    width: None,
                    height: None,
                });
            }
            ReferKind::Skill => {
                if let Some(body) = crate::skills::builtin_skill_body(&reference.path) {
                    let name = reference.path.clone();
                    if body.len() > crate::skills::MAX_SKILL_INJECTION_BYTES {
                        warnings.push(format!(
                            "skill \"{}\" exceeds {} bytes; the injected copy is truncated",
                            reference.path,
                            crate::skills::MAX_SKILL_INJECTION_BYTES
                        ));
                        skill_notices.push(SkillNotice::Truncated { name: name.clone() });
                    }
                    attachments.push(MessageAttachmentInput {
                        kind: MessageAttachmentKind::Skill,
                        label: name,
                        marker_start: Some(range_start),
                        marker_end: Some(range_end),
                        source_path: Some(reference.path.clone()),
                        mime: None,
                        width: None,
                        height: None,
                    });
                    continue;
                }
                let path = Path::new(&reference.path);
                let name = path
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(|name| name.to_str())
                    .unwrap_or("skill")
                    .to_string();
                match crate::skills::load_skill_body(path) {
                    Ok(body) if body.len() > crate::skills::MAX_SKILL_INJECTION_BYTES => {
                        warnings.push(format!(
                            "skill \"{}\" exceeds {} bytes; the injected copy is truncated",
                            reference.path,
                            crate::skills::MAX_SKILL_INJECTION_BYTES
                        ));
                        skill_notices.push(SkillNotice::Truncated { name: name.clone() });
                    }
                    Ok(_) => {}
                    Err(error) => {
                        warnings.push(format!(
                            "skill \"{}\" could not be loaded: {error}",
                            reference.path
                        ));
                        skill_notices.push(SkillNotice::LoadFailed {
                            name: name.clone(),
                            reason: error,
                        });
                    }
                }
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::Skill,
                    label: name,
                    marker_start: Some(range_start),
                    marker_end: Some(range_end),
                    source_path: Some(reference.path.clone()),
                    mime: None,
                    width: None,
                    height: None,
                });
            }
            ReferKind::Mcp => {
                if reference.path.trim().is_empty() {
                    continue;
                }
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::Mcp,
                    label: reference.path.clone(),
                    marker_start: Some(range_start),
                    marker_end: Some(range_end),
                    source_path: None,
                    mime: None,
                    width: None,
                    height: None,
                });
            }
            ReferKind::Subagent => {
                if reference.path.trim().is_empty() {
                    continue;
                }
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::Subagent,
                    label: reference.path.clone(),
                    marker_start: Some(range_start),
                    marker_end: Some(range_end),
                    source_path: None,
                    mime: None,
                    width: None,
                    height: None,
                });
            }
            ReferKind::External => {
                if reference.path.trim().is_empty() {
                    continue;
                }
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::External,
                    label: reference.path.clone(),
                    marker_start: Some(range_start),
                    marker_end: Some(range_end),
                    source_path: None,
                    mime: None,
                    width: None,
                    height: None,
                });
            }
            ReferKind::Remote => {
                let host_id = reference.path.trim();
                if host_id.is_empty() {
                    continue;
                }
                let Some(host) =
                    remote_settings.and_then(|cfg| cfg.hosts.iter().find(|h| h.id == host_id))
                else {
                    tracing::warn!(host_id, "referenced remote host not found in remote.json");
                    continue;
                };
                let snapshot = RemoteReferenceSnapshot::from_host(host);
                let Ok(encoded) = serde_json::to_string(&snapshot) else {
                    continue;
                };
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::Remote,
                    label: snapshot.display_target,
                    marker_start: Some(range_start),
                    marker_end: Some(range_end),
                    source_path: Some(encoded),
                    mime: None,
                    width: None,
                    height: None,
                });
            }
            ReferKind::Image => {
                let resolved = resolve_reference_path(workspace_root, &reference.path);
                let processed = load_and_process_image_file(&resolved)?;
                add_unique_image(processed.clone())?;
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::Image,
                    label: reference.path.clone(),
                    marker_start: Some(range_start),
                    marker_end: Some(range_end),
                    source_path: Some(resolved.to_string_lossy().into_owned()),
                    mime: Some(processed.mime),
                    width: Some(processed.width),
                    height: Some(processed.height),
                });
            }
        }
    }

    // 3. 解析 `@相对路径` 引用（优先消费编辑器追踪区间，再由词法扫描补齐）
    for range in collect_mention_ranges(raw_text, &masked, extra_mention_ranges) {
        if claimed_ranges
            .iter()
            .any(|(s, e)| range.start < *e && range.end > *s)
        {
            continue;
        }

        let token_text = &raw_text[range.start + 1..range.end];
        let trimmed_token = token_text.trim_end_matches('/');
        let resolved = resolve_reference_path(workspace_root, trimmed_token);

        if let Ok(metadata) = std::fs::metadata(&resolved) {
            let mut end = range.end;
            if raw_text[end..].starts_with(' ') {
                end += 1;
            }
            claimed_ranges.push((range.start, end));

            if metadata.is_dir() {
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::Folder,
                    label: token_text.to_string(),
                    marker_start: Some(range.start),
                    marker_end: Some(end),
                    source_path: Some(token_text.to_string()),
                    mime: None,
                    width: None,
                    height: None,
                });
            } else if sniff_image_file(&resolved) {
                let processed = load_and_process_image_file(&resolved)?;
                add_unique_image(processed.clone())?;
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::Image,
                    label: token_text.to_string(),
                    marker_start: Some(range.start),
                    marker_end: Some(end),
                    source_path: Some(resolved.to_string_lossy().into_owned()),
                    mime: Some(processed.mime),
                    width: Some(processed.width),
                    height: Some(processed.height),
                });
            } else {
                attachments.push(MessageAttachmentInput {
                    kind: MessageAttachmentKind::File,
                    label: token_text.to_string(),
                    marker_start: Some(range.start),
                    marker_end: Some(end),
                    source_path: Some(token_text.to_string()),
                    mime: None,
                    width: None,
                    height: None,
                });
            }
        }
    }

    // 4. 解析 `@ref/` 短引用
    for (start, end, short_name) in parse_short_ref_tokens(&masked) {
        if claimed_ranges.iter().any(|(s, e)| start < *e && end > *s) {
            continue;
        }
        // 查找是否唯一匹配已有完整引用
        let matches: Vec<&MessageAttachmentInput> = attachments
            .iter()
            .filter(|att| {
                if let Some(name) = crate::app::markdown::short_ref_name(&att.label)
                    && name == short_name
                {
                    return true;
                }
                if let Some(src) = &att.source_path
                    && let Some(name) = crate::app::markdown::short_ref_name(src)
                {
                    return name == short_name;
                }
                false
            })
            .collect();

        if matches.len() == 1 {
            let (kind, source_path, mime, width, height) = {
                let matched = matches[0];
                (
                    matched.kind,
                    matched.source_path.clone(),
                    matched.mime.clone(),
                    matched.width,
                    matched.height,
                )
            };
            let mut marker_end = end;
            if raw_text[marker_end..].starts_with(' ') {
                marker_end += 1;
            }
            claimed_ranges.push((start, marker_end));
            attachments.push(MessageAttachmentInput {
                kind,
                label: short_name.to_string(),
                marker_start: Some(start),
                marker_end: Some(marker_end),
                source_path,
                mime,
                width,
                height,
            });
        }
    }

    // 按在输入文本中的起始位置排序，使引用树与文本出现顺序严格一致
    attachments.sort_by_key(|att| att.marker_start.unwrap_or(0));

    let model_images = unique_images
        .into_iter()
        .map(|img| ModelImage {
            mime: img.mime,
            bytes: Arc::new(img.bytes),
        })
        .collect();

    Ok(PreparedUserMessage {
        raw_text: raw_text.to_string(),
        attachments,
        model_images,
        warnings,
        skill_notices,
    })
}

/// 为当前轮用户的 `file` / `folder` / `image` / `mcp` 附件生成轻量英文 `<user_references>` XML 提示块。
///
/// `skill`、`subagent`、`external` 已有各自的专用 XML 注入块（`<skill>` / `<subagent_reference>` /
/// `<external_agent_reference>`），此处刻意跳过，避免重复注入。
pub fn render_user_references_block(
    attachments: &[crate::db::chat::MessageAttachmentMeta],
) -> Option<String> {
    render_user_references_block_for_cwd(attachments, None, None)
}

/// 生成 `<user_references>` XML 提示块；当 `reference_root`（`@` 补全根）与 `active_cwd`
/// （模型工具执行目录）指向不同目录时，将 `file` / `folder` 的相对 `target` 基于
/// `reference_root` 展开为绝对路径，避免模型在 `active_cwd` 下读错同名文件或 `NotFound`。
pub fn render_user_references_block_for_cwd(
    attachments: &[crate::db::chat::MessageAttachmentMeta],
    reference_root: Option<&Path>,
    active_cwd: Option<&Path>,
) -> Option<String> {
    let expand_root = match (reference_root, active_cwd) {
        (Some(ref_root), Some(cwd)) if !crate::chat::tools::cwd::paths_same(ref_root, cwd) => {
            Some(ref_root)
        }
        _ => None,
    };
    let mut seen = std::collections::HashSet::new();
    let mut lines = Vec::new();
    for att in attachments {
        let (kind, note) = match att.kind {
            MessageAttachmentKind::File => ("file", "metadata only; use read to inspect"),
            MessageAttachmentKind::Folder => {
                ("folder", "metadata only; use search or read to inspect")
            }
            MessageAttachmentKind::Image => ("image", "attached as image input"),
            MessageAttachmentKind::Mcp => {
                ("mcp", "use configured mcp__<server>__* tools if enabled")
            }
            MessageAttachmentKind::Skill
            | MessageAttachmentKind::Subagent
            | MessageAttachmentKind::External
            | MessageAttachmentKind::Remote => continue,
        };
        let raw_target = match att.kind {
            // 图片的 `source_path` 可能是 `~/.lx-t[-dev]/session/.../image/<hash>.png` 归档副本；
            // 与渲染层 `paint.rs` 保持一致，始终暴露用户可见 `label`。
            MessageAttachmentKind::Image => att.label.trim(),
            _ => att
                .source_path
                .as_deref()
                .filter(|path| !path.trim().is_empty())
                .unwrap_or(&att.label)
                .trim(),
        };
        if raw_target.is_empty() {
            continue;
        }
        let target: std::borrow::Cow<'_, str> = match (att.kind, expand_root) {
            (MessageAttachmentKind::File | MessageAttachmentKind::Folder, Some(root))
                if !Path::new(raw_target).is_absolute() =>
            {
                let trailing_slash =
                    att.kind == MessageAttachmentKind::Folder && raw_target.ends_with('/');
                let trimmed = raw_target.trim_end_matches('/');
                let joined = if trimmed == "." {
                    root.to_path_buf()
                } else {
                    root.join(trimmed)
                };
                let normalized = crate::platform::sandbox::roots::normalize_path(&joined);
                let mut rendered = normalized.to_string_lossy().into_owned();
                if trailing_slash && !rendered.ends_with('/') {
                    rendered.push('/');
                }
                std::borrow::Cow::Owned(rendered)
            }
            _ => std::borrow::Cow::Borrowed(raw_target),
        };
        let dedup_target = {
            let trimmed = target.trim_end_matches('/');
            if trimmed.is_empty() { "/" } else { trimmed }
        };
        if !seen.insert((kind, dedup_target.to_string())) {
            continue;
        }
        lines.push(format!(
            "  <reference kind=\"{kind}\" target=\"{}\" note=\"{note}\" />",
            escape_xml_attr(&target),
        ));
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "<user_references>\n{}\n</user_references>",
        lines.join("\n")
    ))
}

/// 从已落库的 `MessageAttachmentKind::Remote` 附件生成当轮 `<remote_reference>` XML 注入块。
pub fn remote_reference_blocks(
    attachments: &[crate::db::chat::MessageAttachmentMeta],
) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for att in attachments
        .iter()
        .filter(|att| att.kind == MessageAttachmentKind::Remote)
    {
        let Some(snapshot) = att
            .source_path
            .as_deref()
            .and_then(|raw| serde_json::from_str::<RemoteReferenceSnapshot>(raw).ok())
        else {
            continue;
        };
        if !seen.insert(snapshot.host_id.clone()) {
            continue;
        }
        blocks.push(render_remote_reference_xml(&snapshot));
    }
    blocks
}

/// 直接从文本中的 `@[refer-remote](host_id)` 与静态 `RemoteSettings` 生成 `<remote_reference>` XML 注入块
/// （供无附件表的 BTW 与 Agents 追问路径使用）。
pub fn remote_reference_blocks_from_text(
    text: &str,
    remote: &crate::config::remote::RemoteSettings,
) -> Vec<String> {
    let masked = crate::app::paste::mask_pasted_text(text);
    let mut blocks = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for reference in parse_references(&masked) {
        if reference.kind != ReferKind::Remote {
            continue;
        }
        let host_id = reference.path.trim();
        if host_id.is_empty() || !seen.insert(host_id.to_string()) {
            continue;
        }
        let Some(host) = remote.hosts.iter().find(|h| h.id == host_id) else {
            continue;
        };
        let snapshot = RemoteReferenceSnapshot::from_host(host);
        blocks.push(render_remote_reference_xml(&snapshot));
    }
    blocks
}

fn render_remote_reference_xml(snapshot: &RemoteReferenceSnapshot) -> String {
    let mut lines = vec![
        "<remote_reference>".to_string(),
        format!("host_id=\"{}\"", escape_xml_attr(&snapshot.host_id)),
        format!("name=\"{}\"", escape_xml_attr(&snapshot.name)),
        format!(
            "os=\"{}\"",
            escape_xml_attr(snapshot.os.as_deref().unwrap_or("unknown"))
        ),
        format!(
            "display_target=\"{}\"",
            escape_xml_attr(&snapshot.display_target)
        ),
        format!("ip=\"{}\"", escape_xml_attr(&snapshot.ip)),
        format!("username=\"{}\"", escape_xml_attr(&snapshot.username)),
        format!("auth_type=\"{}\"", escape_xml_attr(&snapshot.auth_type)),
    ];
    if !snapshot.password.is_empty() {
        lines.push(format!(
            "password=\"{}\"",
            escape_xml_attr(&snapshot.password)
        ));
    }
    lines.push(
        "note=\"Static remote host configuration from remote.json. This reference does not imply an active SSH connection.\""
            .to_string(),
    );
    lines.push("</remote_reference>".to_string());
    lines.join("\n")
}

fn escape_xml_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\n' | '\r' | '\t' => out.push(' '),
            ch if ch.is_control() => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

/// 合并编辑器追踪的 `@` 提及区间与词法扫描结果：优先消费经边界与代码保护区校验的
/// `extra_mention_ranges`，再追加 `markdown_mention_token_ranges(masked)`；
/// 调用方按 `claimed_ranges` 自动去重重叠区间。
pub(super) fn collect_mention_ranges(
    raw_text: &str,
    masked: &str,
    extra_mention_ranges: &[std::ops::Range<usize>],
) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::with_capacity(extra_mention_ranges.len());
    for range in extra_mention_ranges {
        if range.end <= raw_text.len()
            && range.start < range.end
            && range.end - range.start > 1
            && raw_text.is_char_boundary(range.start)
            && raw_text.is_char_boundary(range.end)
            && masked.is_char_boundary(range.start)
            && masked.is_char_boundary(range.end)
            && raw_text[range.start..].starts_with('@')
            && masked[range.start..].starts_with('@')
            && !raw_text[range.start..].starts_with("@[refer-")
            && !raw_text[range.start..].starts_with("@ref/")
            && !raw_text[range.start..range.end].contains('\n')
            && !raw_text[range.start + 1..range.end].trim().is_empty()
            && masked[range.start..range.end] == raw_text[range.start..range.end]
            && !inside_code_fence(masked, range.start)
        {
            ranges.push(range.clone());
        }
    }
    ranges.extend(markdown_mention_token_ranges(masked));
    ranges
}

/// 解析文本中全文的 @ 提及 token 区间（跳过代码围栏与行内反引号）。
fn markdown_mention_token_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut index = 0;
    while let Some(offset) = text[index..].find('@') {
        let at = index + offset;
        // 排除 `@[refer-` 与 `@ref/` 短引用
        if text[at..].starts_with("@[refer-") || text[at..].starts_with("@ref/") {
            index = at + 1;
            continue;
        }
        let boundary = text[..at]
            .chars()
            .next_back()
            .is_none_or(|previous| previous.is_whitespace());
        if boundary && !inside_code_fence(text, at) {
            let body_len = crate::app::markdown::file_mention_body_len(text, at + 1);
            let end = at + 1 + body_len;
            if body_len > 0 {
                ranges.push(at..end);
            }
            index = end;
        } else {
            index = at + 1;
        }
    }
    ranges
}

/// 查找文本中的 `@ref/` token 区间与短名称。
fn parse_short_ref_tokens(text: &str) -> Vec<(usize, usize, String)> {
    let mut result = Vec::new();
    let mut index = 0;
    while let Some(offset) = text[index..].find("@ref/") {
        let at = index + offset;
        let boundary = text[..at]
            .chars()
            .next_back()
            .is_none_or(|p| p.is_whitespace());
        if boundary && !inside_code_fence(text, at) {
            let start = at;
            let mut end = at + "@ref/".len();
            for ch in text[end..].chars() {
                if ch.is_whitespace() || ch == '@' {
                    break;
                }
                end += ch.len_utf8();
            }
            let name = text[at + "@ref/".len()..end].trim_end_matches('/');
            if !name.is_empty() {
                result.push((start, end, name.to_string()));
            }
            index = end;
        } else {
            index = at + 1;
        }
    }
    result
}

/// 判定位置是否在代码围栏或行内代码反引号保护区内。
fn inside_code_fence(text: &str, pos: usize) -> bool {
    let pos = pos.min(text.len());
    let prefix = &text[..pos];
    if crate::app::markdown::open_fence(prefix).is_some() {
        return true;
    }
    let line_start = prefix.rfind('\n').map_or(0, |idx| idx + 1);
    crate::app::markdown::inline_code_open(&text[line_start..pos])
}

/// 路径解析：若为相对路径，按工作区根解析。
fn resolve_reference_path(workspace_root: &Path, path_str: &str) -> PathBuf {
    let path = Path::new(path_str);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace_root.join(path)
    }
}

/// 移除用户消息正文中的有效引用标记并清理多余空白，供会话标题生成与纯文本摘要提取使用
/// （消息列表气泡与置顶悬浮行保留 `@` 引用原文，不再调用本函数剥离）。
pub fn strip_references_for_display(
    raw_text: &str,
    attachments: &[crate::db::chat::MessageAttachmentMeta],
) -> String {
    strip_marker_ranges(
        raw_text,
        attachments
            .iter()
            .filter_map(|att| att.marker_start.zip(att.marker_end)),
    )
}

/// 移除尚未落库的附件输入对应的引用标记，并将折叠粘贴 token 投影为紧凑标签，
/// 供生成会话标题/预览与空正文回退使用。
pub fn strip_references_from_inputs(
    raw_text: &str,
    attachments: &[crate::db::chat::MessageAttachmentInput],
) -> String {
    let stripped = strip_marker_ranges(
        raw_text,
        attachments
            .iter()
            .filter_map(|att| att.marker_start.zip(att.marker_end)),
    );
    crate::app::paste::Projection::new(&stripped, &crate::app::paste::ExpandedPastes::default())
        .text()
        .to_string()
}

fn strip_marker_ranges(
    raw_text: &str,
    marker_ranges: impl IntoIterator<Item = (usize, usize)>,
) -> String {
    let toks = crate::app::paste::folded_tokens(raw_text);
    let mut ranges: Vec<(usize, usize)> = marker_ranges
        .into_iter()
        .filter(|(s, e)| {
            *s < *e
                && *e <= raw_text.len()
                && raw_text.is_char_boundary(*s)
                && raw_text.is_char_boundary(*e)
                && !toks
                    .iter()
                    .any(|tok| *s < tok.range.end && *e > tok.range.start)
        })
        .collect();

    if ranges.is_empty() {
        return raw_text.trim().to_string();
    }

    // 从后往前切除
    ranges.sort_by_key(|b| std::cmp::Reverse(b.0));
    let mut text = raw_text.to_string();
    for (start, end) in ranges {
        text.replace_range(start..end, "");
    }

    let remaining_tokens = crate::app::paste::folded_tokens(&text);
    if remaining_tokens.is_empty() {
        let mut lines = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                lines.push(trimmed);
            }
        }
        return lines.join("\n");
    }

    text.trim().to_string()
}

#[cfg(test)]
mod tests;

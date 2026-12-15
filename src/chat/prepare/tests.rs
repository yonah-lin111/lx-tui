use std::path::PathBuf;

use super::*;
use crate::platform::process_image_bytes;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lx-test-prep-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create dir");
    dir
}

fn create_png_bytes(w: u32, h: u32) -> Vec<u8> {
    let img: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> =
        image::ImageBuffer::from_fn(w, h, |_, _| image::Rgba([100, 150, 200, 255]));
    let mut bytes = Vec::new();
    img.write_to(
        &mut std::io::Cursor::new(&mut bytes),
        image::ImageFormat::Png,
    )
    .expect("write png");
    bytes
}

#[test]
fn prepare_with_direct_attachment_and_text() {
    let dir = temp_dir("direct");
    let png = create_png_bytes(10, 10);
    let processed = process_image_bytes(&png, "pasted.png", None).expect("process");
    let drafts = vec![DraftImageAttachment {
        id: "d1".into(),
        image: processed,
    }];

    let prepared = prepare_user_message(&dir, "hello world", &drafts).expect("prepare");
    assert_eq!(prepared.raw_text, "hello world");
    assert_eq!(prepared.attachments.len(), 1);
    assert_eq!(prepared.model_images.len(), 1);
    assert_eq!(prepared.attachments[0].kind, MessageAttachmentKind::Image);
    assert_eq!(prepared.attachments[0].label, "pasted.png");
}

#[test]
fn prepare_with_explicit_image_reference() {
    let dir = temp_dir("explicit");
    let img_path = dir.join("shot.png");
    let png = create_png_bytes(20, 20);
    std::fs::write(&img_path, &png).expect("write file");

    let text = "Look at @[refer-image](shot.png) please";
    let prepared = prepare_user_message(&dir, text, &[]).expect("prepare");
    assert_eq!(prepared.attachments.len(), 1);
    assert_eq!(prepared.model_images.len(), 1);
    assert_eq!(prepared.attachments[0].kind, MessageAttachmentKind::Image);
    assert_eq!(prepared.attachments[0].label, "shot.png");
    assert!(prepared.attachments[0].marker_start.is_some());
}

#[test]
fn prepare_fails_on_missing_explicit_image() {
    let dir = temp_dir("missing");
    let text = "Look at @[refer-image](missing.png)";
    let err = prepare_user_message(&dir, text, &[]).unwrap_err();
    assert_eq!(err, ImagePrepareError::FileNotFound);
}

#[test]
fn prepare_skips_mentions_inside_code_fences() {
    let dir = temp_dir("fences");
    let img_path = dir.join("valid.png");
    std::fs::write(&img_path, create_png_bytes(10, 10)).expect("write");

    let text = "```\n@[refer-image](valid.png)\n@valid.png\n```\noutside @valid.png ";
    let prepared = prepare_user_message(&dir, text, &[]).expect("prepare");
    assert_eq!(prepared.attachments.len(), 1);
    assert_eq!(prepared.model_images.len(), 1);
}

#[test]
fn prepare_deduplicates_same_image() {
    let dir = temp_dir("dedup");
    let img_path = dir.join("same.png");
    let png = create_png_bytes(10, 10);
    std::fs::write(&img_path, &png).expect("write");

    let processed = process_image_bytes(&png, "same.png", Some(img_path.clone())).expect("process");
    let drafts = vec![DraftImageAttachment {
        id: "d1".into(),
        image: processed,
    }];

    // 同一张图片在直接草稿和文本引用中同时出现
    let text = "Look at @same.png ";
    let prepared = prepare_user_message(&dir, text, &drafts).expect("prepare");
    // 附件展示有 2 条（草稿 + 引用行）
    assert_eq!(prepared.attachments.len(), 2);
    // 但提供给模型的图片去重后只有 1 份！
    assert_eq!(prepared.model_images.len(), 1);
}

#[test]
fn prepare_keeps_repeated_text_reference_markers() {
    let dir = temp_dir("dedupe-ref");
    std::fs::write(dir.join("Cargo.toml"), "[package]").expect("write");

    let text = "@Cargo.toml 这个说什么\n\n@Cargo.toml 有什么功能";
    let prepared = prepare_user_message(&dir, text, &[]).expect("prepare");
    assert_eq!(
        prepared.attachments.len(),
        2,
        "每个出现位置都保留 marker，标题与 rewind 才能处理全部引用"
    );
    assert_eq!(prepared.attachments[0].marker_start, Some(0));
    assert_eq!(prepared.attachments[1].marker_start, Some(29));
    assert!(
        prepared
            .attachments
            .iter()
            .all(|att| att.kind == MessageAttachmentKind::File)
    );
    let stripped = strip_references_from_inputs(text, &prepared.attachments);
    assert!(
        !stripped.contains("@Cargo.toml"),
        "标题剥离必须覆盖重复引用: {stripped}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_keeps_same_target_across_syntaxes() {
    let dir = temp_dir("dedupe-syntax");
    std::fs::write(dir.join("src.rs"), "fn main() {}").expect("write");

    let text = "看 @src.rs 和 @[refer-file](src.rs)";
    let prepared = prepare_user_message(&dir, text, &[]).expect("prepare");
    assert_eq!(
        prepared.attachments.len(),
        2,
        "不同写法都保留 marker，展示层再按目标收敛"
    );
    assert_eq!(
        prepared.attachments[0].source_path.as_deref(),
        Some("src.rs")
    );
    assert_eq!(
        prepared.attachments[1].source_path.as_deref(),
        Some("src.rs")
    );
    assert!(
        prepared.attachments[0].marker_start < prepared.attachments[1].marker_start,
        "按正文出现顺序排列"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_keeps_duplicate_image_markers_but_sends_one_image() {
    let dir = temp_dir("dedupe-image");
    let png = create_png_bytes(10, 10);
    std::fs::write(dir.join("photo.png"), &png).expect("write image");

    let text = "看 @photo.png 和 @photo.png";
    let prepared = prepare_user_message(&dir, text, &[]).expect("prepare");
    assert_eq!(prepared.attachments.len(), 2, "两个 marker 都保留");
    assert!(
        prepared
            .attachments
            .iter()
            .all(|att| att.kind == MessageAttachmentKind::Image)
    );
    assert_eq!(prepared.model_images.len(), 1, "模型只收到一份图片");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_keeps_image_kind_when_explicit_file_reference_comes_first() {
    let dir = temp_dir("dedupe-kind");
    let png = create_png_bytes(10, 10);
    std::fs::write(dir.join("photo.png"), &png).expect("write image");

    let text = "看 @[refer-file](photo.png) 和 @photo.png";
    let prepared = prepare_user_message(&dir, text, &[]).expect("prepare");
    assert_eq!(prepared.attachments.len(), 2);
    assert_eq!(prepared.attachments[0].kind, MessageAttachmentKind::File);
    assert_eq!(
        prepared.attachments[1].kind,
        MessageAttachmentKind::Image,
        "显式 File 引用不得吞掉后面的 Image 附件"
    );
    assert_eq!(prepared.model_images.len(), 1, "模型图片仍按内容去重");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_rejects_more_than_four_unique_images() {
    let dir = temp_dir("limit");
    let mut drafts = Vec::new();
    for i in 0..5 {
        let png = create_png_bytes(10 + i, 10 + i);
        let processed = process_image_bytes(&png, &format!("{i}.png"), None).expect("process");
        drafts.push(DraftImageAttachment {
            id: format!("d{i}"),
            image: processed,
        });
    }

    let err = prepare_user_message(&dir, "hi", &drafts).unwrap_err();
    assert_eq!(err, ImagePrepareError::TooManyImages);
}

#[test]
fn strip_references_cleans_display_text() {
    let text = "Please review @[refer-file](src/main.rs) and @[refer-image](img.png) carefully.";
    let parsed = parse_references(text);
    let metas = vec![
        crate::db::chat::MessageAttachmentMeta {
            id: "1".into(),
            position: 0,
            kind: MessageAttachmentKind::File,
            label: "src/main.rs".into(),
            marker_start: Some(parsed[0].range.start),
            marker_end: Some(parsed[0].range.end + 1), // including space
            source_path: None,
            mime: None,
            width: None,
            height: None,
        },
        crate::db::chat::MessageAttachmentMeta {
            id: "2".into(),
            position: 1,
            kind: MessageAttachmentKind::Image,
            label: "img.png".into(),
            marker_start: Some(parsed[1].range.start),
            marker_end: Some(parsed[1].range.end + 1), // including space
            source_path: None,
            mime: None,
            width: None,
            height: None,
        },
    ];

    let stripped = strip_references_for_display(text, &metas);
    assert_eq!(stripped, "Please review and carefully.");
}

#[test]
fn prepare_sorts_attachments_by_marker_order_and_skips_inline_code() {
    let dir = temp_dir("order-and-code");
    std::fs::write(dir.join("early.rs"), "fn a() {}").expect("write early");
    std::fs::write(dir.join("late.rs"), "fn b() {}").expect("write late");

    // `@early.rs` 在文本前面，`@[refer-file](late.rs)` 在后面，且行内反引号里的 `@early.rs` 应被跳过
    let text = "先看 @early.rs 再看 `@early.rs` 最后看 @[refer-file](late.rs) ";
    let prepared = prepare_user_message(&dir, text, &[]).expect("prepare");
    assert_eq!(prepared.attachments.len(), 2);
    assert_eq!(prepared.attachments[0].label, "early.rs");
    assert_eq!(prepared.attachments[1].label, "late.rs");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_ai_web_message_handles_local_files_cloud_keep_files_and_rejects_folders() {
    let dir = temp_dir("ai-web-prepare");
    let file_path = dir.join("note.txt");
    let sub_dir = dir.join("sub");
    std::fs::create_dir_all(&sub_dir).expect("create sub dir");
    std::fs::write(&file_path, "hello").expect("write note");

    // 1. Local file + retained cloud image
    let raw = format!(
        "总结一下 @[refer-file]({}) @[refer-image](cloud_pic.png)",
        file_path.display()
    );
    let prepared =
        prepare_ai_web_message(&dir, "u-1", &raw, &["cloud_pic.png".to_string()]).expect("ok");
    assert_eq!(prepared.web_prompt, "总结一下");
    assert_eq!(prepared.files.len(), 1);
    assert_eq!(prepared.keep_files, vec!["cloud_pic.png".to_string()]);
    assert_eq!(prepared.attachments.len(), 2);
    assert_eq!(prepared.attachments[0].kind, MessageAttachmentKind::File);
    assert_eq!(prepared.attachments[1].kind, MessageAttachmentKind::Image);

    // 2. Folder reference is rejected
    let folder_raw = format!("看目录 @[refer-folder]({})", sub_dir.display());
    assert_eq!(
        prepare_ai_web_message(&dir, "u-2", &folder_raw, &[]),
        Err(AiWebPrepareError::FolderUnsupported)
    );

    // 3. Skill/MCP reference is rejected
    assert_eq!(
        prepare_ai_web_message(&dir, "u-3", "用 @[refer-skill](/tmp/s) 处理", &[]),
        Err(AiWebPrepareError::LocalReferenceUnsupported)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_ai_web_keeps_repeated_reference_markers_but_uploads_once() {
    let dir = temp_dir("ai-web-dedup");
    std::fs::write(dir.join("note.txt"), "hello").expect("write note");

    let prepared =
        prepare_ai_web_message(&dir, "u-1", "看 @note.txt 以及 @note.txt", &[]).expect("prepare");
    assert_eq!(prepared.attachments.len(), 2, "每个出现位置都保留 marker");
    assert_eq!(prepared.files.len(), 1, "上传路径去重");
    assert!(prepared.files[0].ends_with("note.txt"));
    assert_eq!(
        prepared.web_prompt, "看 以及",
        "重复引用标记都必须从网页 prompt 剥离"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_treats_legacy_ref_content_token_as_plain_text() {
    let dir = temp_dir("legacy-ref-content");
    std::fs::write(dir.join("refer.rs"), "fn main() {}").expect("write");

    let text = "看 @[ref-content]/refer.rs 这个";
    let prepared = prepare_user_message(&dir, text, &[]).expect("prepare");
    assert!(prepared.attachments.is_empty(), "旧 token 不再挂载文件");
    assert_eq!(prepared.raw_text, text, "正文原样保留");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_resolves_short_ref_when_full_reference_exists() {
    let dir = temp_dir("short-ref");
    std::fs::create_dir_all(dir.join("docs/feature/x")).expect("mkdir");
    std::fs::write(dir.join("docs/feature/x/design.md"), "design").expect("write");

    let text = "见 @docs/feature/x/design.md 和 @ref/x/design.md";
    let prepared = prepare_user_message(&dir, text, &[]).expect("prepare");
    assert_eq!(prepared.attachments.len(), 2, "完整引用 + 短引用各一条");
    assert_eq!(
        prepared.attachments[0].source_path.as_deref(),
        Some("docs/feature/x/design.md")
    );
    assert_eq!(
        prepared.attachments[1].source_path.as_deref(),
        Some("docs/feature/x/design.md")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_ai_web_keeps_duplicate_cloud_reference_without_error() {
    let dir = temp_dir("ai-web-cloud-dup");
    let prepared = prepare_ai_web_message(
        &dir,
        "u-1",
        "看 @[refer-image](cloud.png) 和 @[refer-image](cloud.png)",
        &["cloud.png".to_string()],
    )
    .expect("duplicate cloud reference is not an error");
    assert_eq!(prepared.attachments.len(), 2);
    assert_eq!(prepared.keep_files, vec!["cloud.png".to_string()]);
    assert!(prepared.files.is_empty());
    assert_eq!(prepared.web_prompt, "看 和");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_records_mcp_subagent_and_external_references_as_attachments() {
    let dir = temp_dir("mention-refs");
    let file_path = dir.join("main.rs");
    std::fs::write(&file_path, "fn main() {}\n").expect("write file");
    let text = "Use @[refer-external](opencode:gpt-5) with @[refer-mcp](codegraph) and @[refer-subagent](Turing:explorer) on @main.rs";
    let prepared = prepare_user_message(&dir, text, &[]).expect("prepare");
    assert_eq!(prepared.raw_text, text);
    assert!(prepared.model_images.is_empty());
    let summary: Vec<(MessageAttachmentKind, &str)> = prepared
        .attachments
        .iter()
        .map(|att| (att.kind, att.label.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (MessageAttachmentKind::External, "opencode:gpt-5"),
            (MessageAttachmentKind::Mcp, "codegraph"),
            (MessageAttachmentKind::Subagent, "Turing:explorer"),
            (MessageAttachmentKind::File, "main.rs"),
        ]
    );
    assert!(prepared.attachments[0].source_path.is_none());
    assert!(prepared.attachments[1].source_path.is_none());
    assert!(prepared.attachments[2].source_path.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_ai_web_rejects_subagent_reference() {
    let dir = temp_dir("ai-web-subagent");
    assert_eq!(
        prepare_ai_web_message(&dir, "u-1", "Ask @[refer-subagent](explorer) now", &[]),
        Err(AiWebPrepareError::LocalReferenceUnsupported)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn render_user_references_block_covers_file_folder_image_mcp_and_skips_specialized_blocks() {
    use crate::db::chat::MessageAttachmentMeta;
    let att = |kind: MessageAttachmentKind, label: &str, source_path: Option<&str>| {
        MessageAttachmentMeta {
            id: format!("id-{label}"),
            position: 0,
            kind,
            label: label.into(),
            marker_start: Some(0),
            marker_end: Some(5),
            source_path: source_path.map(str::to_string),
            mime: None,
            width: None,
            height: None,
        }
    };
    let only_specialized = vec![
        att(
            MessageAttachmentKind::Skill,
            "grill-me",
            Some("/s/SKILL.md"),
        ),
        att(MessageAttachmentKind::Subagent, "explorer", None),
        att(MessageAttachmentKind::External, "opencode:gpt-5", None),
    ];
    assert!(render_user_references_block(&only_specialized).is_none());

    let mixed = vec![
        att(MessageAttachmentKind::File, "AGENTS.md", Some("AGENTS.md")),
        att(MessageAttachmentKind::File, "AGENTS.md", Some("AGENTS.md")),
        att(MessageAttachmentKind::Folder, "src/ui/", Some("src/ui/")),
        att(
            MessageAttachmentKind::Image,
            "shot.png",
            Some("/Users/dev/.lx-t-dev/session/s1/image/deadbeef.png"),
        ),
        att(MessageAttachmentKind::Mcp, "codegraph", None),
        att(MessageAttachmentKind::External, "opencode:gpt-5", None),
    ];
    let xml = render_user_references_block(&mixed).expect("xml block");
    assert!(xml.starts_with("<user_references>\n"), "{xml}");
    assert!(xml.ends_with("\n</user_references>"), "{xml}");
    assert_eq!(xml.matches("target=\"AGENTS.md\"").count(), 1, "deduped");
    assert!(xml.contains("kind=\"file\" target=\"AGENTS.md\""), "{xml}");
    assert!(xml.contains("kind=\"folder\" target=\"src/ui/\""), "{xml}");
    assert!(xml.contains("kind=\"image\" target=\"shot.png\""), "{xml}");
    assert!(
        !xml.contains("deadbeef") && !xml.contains(".lx-t-dev/session/"),
        "internal archive path must never leak: {xml}"
    );
    assert!(xml.contains("kind=\"mcp\" target=\"codegraph\""), "{xml}");
    assert!(
        !xml.contains("opencode:gpt-5"),
        "external has its own block"
    );
}

#[test]
fn prepare_user_message_loads_builtin_skill_without_disk_read_or_error() {
    let dir = std::env::temp_dir().join("lx_prepare_builtin_skill_test");
    let _ = std::fs::create_dir_all(&dir);
    let prepared = prepare_user_message(
        &dir,
        "请使用 @[refer-skill](lx-grill) 评审方案，并参考 @[refer-skill](lx-guide)",
        &[],
    )
    .expect("prepare builtin skills");
    assert!(
        prepared.warnings.is_empty(),
        "内置 skill 不应产生任何读取警告：{:?}",
        prepared.warnings
    );
    assert!(
        prepared.skill_notices.is_empty(),
        "内置 skill 不应产生 LoadFailed 提示：{:?}",
        prepared.skill_notices
    );
    let skill_atts: Vec<_> = prepared
        .attachments
        .iter()
        .filter(|att| att.kind == MessageAttachmentKind::Skill)
        .collect();
    assert_eq!(skill_atts.len(), 2);
    assert_eq!(skill_atts[0].label, "lx-grill");
    assert_eq!(skill_atts[0].source_path.as_deref(), Some("lx-grill"));
    assert_eq!(skill_atts[1].label, "lx-guide");
    assert_eq!(skill_atts[1].source_path.as_deref(), Some("lx-guide"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn render_user_references_block_uses_image_label_never_archive_source_path() {
    use crate::db::chat::MessageAttachmentMeta;
    let img = MessageAttachmentMeta {
        id: "img-1".into(),
        position: 0,
        kind: MessageAttachmentKind::Image,
        label: "assets/diagram.png".into(),
        marker_start: Some(0),
        marker_end: Some(32),
        source_path: Some("/home/u/.lx-t/session/sess-9/image/0123abcd.png".into()),
        mime: Some("image/png".into()),
        width: Some(128),
        height: Some(64),
    };
    let xml = render_user_references_block(&[img]).expect("xml block");
    assert!(
        xml.contains("kind=\"image\" target=\"assets/diagram.png\""),
        "{xml}"
    );
    assert!(
        !xml.contains("0123abcd") && !xml.contains("/image/"),
        "archive path leaked: {xml}"
    );
}

#[test]
fn render_user_references_block_deduplicates_folders_ignoring_trailing_slash() {
    use crate::db::chat::MessageAttachmentMeta;
    let folder = |pos: i64, path: &str| MessageAttachmentMeta {
        id: format!("f-{pos}"),
        position: pos,
        kind: MessageAttachmentKind::Folder,
        label: path.into(),
        marker_start: Some(0),
        marker_end: Some(5),
        source_path: Some(path.into()),
        mime: None,
        width: None,
        height: None,
    };
    let xml = render_user_references_block(&[
        folder(0, "src/ui"),
        folder(1, "src/ui/"),
        folder(2, "src/chat/"),
        folder(3, "src/chat"),
    ])
    .expect("xml block");
    assert_eq!(xml.matches("kind=\"folder\"").count(), 2, "{xml}");
    assert!(xml.contains("target=\"src/ui\""), "{xml}");
    assert!(xml.contains("target=\"src/chat/\""), "{xml}");
}

#[test]
fn prepare_skips_empty_mcp_subagent_and_external_references() {
    let dir = temp_dir("empty-mention-refs");
    let text = "Ignore @[refer-mcp]() and @[refer-subagent]( ) and @[refer-external](   )";
    let prepared = prepare_user_message(&dir, text, &[]).expect("prepare");
    assert!(
        prepared.attachments.is_empty(),
        "empty explicit mention tags must not create attachments: {:?}",
        prepared.attachments
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn escape_xml_attr_sanitizes_tabs_newlines_and_control_chars() {
    let sanitized = escape_xml_attr("a\tb\nc\rd\x00e\x1b[31mf\"<&>");
    assert_eq!(sanitized, "a b c d e [31mf&quot;&lt;&amp;&gt;");
    assert!(!sanitized.chars().any(char::is_control));

    let att = crate::db::chat::MessageAttachmentMeta {
        id: "f-ctrl".into(),
        position: 0,
        kind: MessageAttachmentKind::File,
        label: "dir\tname\x07.txt".into(),
        marker_start: Some(0),
        marker_end: Some(5),
        source_path: Some("dir\tname\x07.txt".into()),
        mime: None,
        width: None,
        height: None,
    };
    let xml = render_user_references_block(&[att]).expect("xml");
    assert!(xml.contains("target=\"dir name .txt\""), "{xml}");
}

#[test]
fn wrap_and_strip_ai_web_prompt_round_trips_and_preserves_indentation() {
    let wrapped = wrap_ai_web_prompt(
        "  Be concise.\r\nUse bullets.  ",
        "  let x = 1;\n  let y = 2;",
    );
    assert_eq!(
        wrapped,
        "<system_prompt source=\"lx-web\">\nBe concise.\nUse bullets.\n</system_prompt>\n\n  let x = 1;\n  let y = 2;"
    );

    let (stripped, hit) = strip_ai_web_injected_prompt(&wrapped);
    assert!(hit);
    assert_eq!(stripped, "  let x = 1;\n  let y = 2;");

    // 云端折成 CRLF 或单换行时仍能还原
    let crlf_single =
        "<system_prompt source=\"lx-web\">\r\nBe concise.\r\n</system_prompt>\r\nHello";
    let (stripped_crlf, hit_crlf) = strip_ai_web_injected_prompt(crlf_single);
    assert!(hit_crlf);
    assert_eq!(stripped_crlf, "Hello");
}

#[test]
fn wrap_ai_web_prompt_handles_empty_injected_and_attachment_only_user_prompt() {
    assert_eq!(wrap_ai_web_prompt("   \r\n  ", "hello"), "hello");

    let attachment_only = wrap_ai_web_prompt("Analyze image carefully.", "");
    assert_eq!(
        attachment_only,
        "<system_prompt source=\"lx-web\">\nAnalyze image carefully.\n</system_prompt>"
    );
    let (stripped, hit) = strip_ai_web_injected_prompt(&attachment_only);
    assert!(hit);
    assert_eq!(stripped, "");
}

#[test]
fn strip_ai_web_injected_prompt_does_not_touch_plain_system_prompt_or_unclosed_tag() {
    let user_tag = "<system_prompt>\nuser custom\n</system_prompt>\n\nQuestion";
    assert_eq!(
        strip_ai_web_injected_prompt(user_tag),
        (user_tag.to_string(), false)
    );

    let spoofed = "<system_prompt source=\"lx-web\">extra\nbody</system_prompt>\nQuestion";
    assert_eq!(
        strip_ai_web_injected_prompt(spoofed),
        (spoofed.to_string(), false)
    );

    let unclosed = "<system_prompt source=\"lx-web\">\nno close tag";
    assert_eq!(
        strip_ai_web_injected_prompt(unclosed),
        (unclosed.to_string(), false)
    );
}

#[test]
fn render_user_references_block_for_cwd_preserves_relative_when_same_and_expands_when_different() {
    use crate::db::chat::MessageAttachmentMeta;
    let dir_a = temp_dir("refs-cwd-a");
    let dir_b = temp_dir("refs-cwd-b");
    let att = |kind: MessageAttachmentKind, label: &str, source_path: Option<&str>| {
        MessageAttachmentMeta {
            id: format!("id-{label}"),
            position: 0,
            kind,
            label: label.into(),
            marker_start: Some(0),
            marker_end: Some(5),
            source_path: source_path.map(str::to_string),
            mime: None,
            width: None,
            height: None,
        }
    };
    let attachments = vec![
        att(
            MessageAttachmentKind::File,
            "src/main.rs",
            Some("src/main.rs"),
        ),
        att(MessageAttachmentKind::Folder, "src/ui/", Some("src/ui/")),
        att(MessageAttachmentKind::Folder, "src/ui", Some("src/ui")),
        att(
            MessageAttachmentKind::File,
            "/abs/fixed.rs",
            Some("/abs/fixed.rs"),
        ),
        att(
            MessageAttachmentKind::Image,
            "assets/pic.png",
            Some("/archive/pic.png"),
        ),
        att(MessageAttachmentKind::Mcp, "codegraph", None),
    ];

    // 1. reference_root == active_cwd：保留相对路径。
    let same_xml = render_user_references_block_for_cwd(&attachments, Some(&dir_a), Some(&dir_a))
        .expect("same cwd xml");
    assert!(
        same_xml.contains("kind=\"file\" target=\"src/main.rs\""),
        "{same_xml}"
    );
    assert!(
        same_xml.contains("kind=\"folder\" target=\"src/ui/\""),
        "{same_xml}"
    );
    assert_eq!(same_xml.matches("kind=\"folder\"").count(), 1, "{same_xml}");
    assert!(
        same_xml.contains("kind=\"file\" target=\"/abs/fixed.rs\""),
        "{same_xml}"
    );
    assert!(
        same_xml.contains("kind=\"image\" target=\"assets/pic.png\""),
        "{same_xml}"
    );
    assert!(
        same_xml.contains("kind=\"mcp\" target=\"codegraph\""),
        "{same_xml}"
    );

    // 2. reference_root != active_cwd：File/Folder 相对路径按 reference_root 展开为绝对路径，
    //    已绝对路径、Image label 与 Mcp 保持原样，且 folder 仍按归一目标去重。
    let diff_xml = render_user_references_block_for_cwd(&attachments, Some(&dir_a), Some(&dir_b))
        .expect("diff cwd xml");
    let expected_file = dir_a.join("src/main.rs");
    let expected_folder = format!("{}/", dir_a.join("src/ui").display());
    assert!(
        diff_xml.contains(&format!(
            "kind=\"file\" target=\"{}\"",
            expected_file.display()
        )),
        "{diff_xml}"
    );
    assert!(
        diff_xml.contains(&format!("kind=\"folder\" target=\"{expected_folder}\"")),
        "{diff_xml}"
    );
    assert_eq!(diff_xml.matches("kind=\"folder\"").count(), 1, "{diff_xml}");
    assert!(
        diff_xml.contains("kind=\"file\" target=\"/abs/fixed.rs\""),
        "{diff_xml}"
    );
    assert!(
        diff_xml.contains("kind=\"image\" target=\"assets/pic.png\""),
        "{diff_xml}"
    );
    assert!(
        diff_xml.contains("kind=\"mcp\" target=\"codegraph\""),
        "{diff_xml}"
    );

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[test]
fn prepare_user_message_with_fallback_uses_workspace_when_mention_root_missing() {
    let fallback = temp_dir("prepare-fallback-ws");
    let missing = fallback.join("deleted-mention-root");
    let file_path = fallback.join("notes.txt");
    std::fs::write(&file_path, "hello").expect("write notes");

    let prepared =
        prepare_user_message_with_fallback(&missing, Some(&fallback), "check @notes.txt", &[])
            .expect("fallback prepare");
    assert_eq!(prepared.attachments.len(), 1);
    assert_eq!(prepared.attachments[0].kind, MessageAttachmentKind::File);
    assert_eq!(
        prepared.attachments[0].source_path.as_deref(),
        Some("notes.txt")
    );

    // 首选目录存在时不回退到 fallback。
    let live = temp_dir("prepare-live-mention");
    let live_file = live.join("only_in_live.txt");
    std::fs::write(&live_file, "live").expect("write live");
    let live_prepared = prepare_user_message_with_fallback(
        &live,
        Some(&fallback),
        "check @only_in_live.txt @notes.txt",
        &[],
    )
    .expect("live prepare");
    assert_eq!(live_prepared.attachments.len(), 1);
    assert_eq!(
        live_prepared.attachments[0].source_path.as_deref(),
        Some("only_in_live.txt")
    );

    let _ = std::fs::remove_dir_all(&fallback);
    let _ = std::fs::remove_dir_all(&live);
}

#[test]
fn prepare_user_message_with_spans_resolves_space_containing_file_and_image() {
    let dir = temp_dir("spans-spaces");
    std::fs::create_dir_all(dir.join("docs")).expect("mkdir docs");
    std::fs::create_dir_all(dir.join("assets")).expect("mkdir assets");
    // 故意同时创建无空格前缀文件 `docs/my`，验证 extra_mention_ranges 优先且不会被词法扫描重复切碎
    std::fs::write(dir.join("docs/my"), "prefix").expect("write prefix");
    std::fs::write(dir.join("docs/my file.md"), "# Space File").expect("write md");
    std::fs::write(dir.join("assets/my pic.png"), create_png_bytes(12, 12)).expect("write png");

    let text = "Inspect @docs/my file.md and @assets/my pic.png together";
    let file_start = text.find("@docs/my file.md").expect("file start");
    let file_end = file_start + "@docs/my file.md".len();
    let img_start = text.find("@assets/my pic.png").expect("img start");
    let img_end = img_start + "@assets/my pic.png".len();

    let prepared = prepare_user_message_with_spans(
        &dir,
        text,
        &[],
        &[file_start..file_end, img_start..img_end],
    )
    .expect("prepare with spans");

    assert_eq!(prepared.attachments.len(), 2);
    assert_eq!(prepared.attachments[0].kind, MessageAttachmentKind::File);
    assert_eq!(prepared.attachments[0].label, "docs/my file.md");
    assert_eq!(
        prepared.attachments[0].source_path.as_deref(),
        Some("docs/my file.md")
    );
    assert_eq!(prepared.attachments[1].kind, MessageAttachmentKind::Image);
    assert_eq!(prepared.attachments[1].label, "assets/my pic.png");
    assert_eq!(prepared.model_images.len(), 1);

    // 验证 with_fallback_and_spans 同样透传 extra_mention_ranges
    let missing = dir.join("missing-subdir");
    let fallback_prepared = prepare_user_message_with_fallback_and_spans(
        &missing,
        Some(&dir),
        text,
        &[],
        &[file_start..file_end, img_start..img_end],
    )
    .expect("fallback with spans");
    assert_eq!(fallback_prepared.attachments.len(), 2);
    assert_eq!(fallback_prepared.model_images.len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_ai_web_message_with_spans_resolves_space_containing_file() {
    let dir = temp_dir("web-spans-spaces");
    std::fs::create_dir_all(dir.join("docs")).expect("mkdir docs");
    std::fs::write(dir.join("docs/my file.md"), "space doc").expect("write doc");

    let text = "Summarize @docs/my file.md please";
    let start = text.find("@docs/my file.md").expect("start");
    let end = start + "@docs/my file.md".len();

    let prepared = prepare_ai_web_message_with_spans(
        &dir,
        "u-space",
        text,
        &[],
        std::slice::from_ref(&(start..end)),
    )
    .expect("ok");

    assert_eq!(prepared.attachments.len(), 1);
    assert_eq!(prepared.attachments[0].kind, MessageAttachmentKind::File);
    assert_eq!(prepared.attachments[0].label, "docs/my file.md");
    assert_eq!(prepared.files.len(), 1);
    assert!(
        prepared.files[0].ends_with("my file.md"),
        "unexpected files: {:?}",
        prepared.files
    );
    assert_eq!(prepared.web_prompt, "Summarize please");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_resolves_scoped_at_brackets_and_trailing_punctuation_lexically() {
    let dir = temp_dir("lexical-special-paths");
    std::fs::create_dir_all(dir.join("node_modules/@types/node")).expect("mkdir scoped");
    std::fs::create_dir_all(dir.join("src/app/(auth)")).expect("mkdir parens");
    std::fs::create_dir_all(dir.join("pages")).expect("mkdir pages");
    std::fs::write(dir.join("node_modules/@types/node/index.d.ts"), "declare").expect("write dts");
    std::fs::write(dir.join("src/app/(auth)/login.tsx"), "export {}").expect("write tsx");
    std::fs::write(dir.join("pages/[id].tsx"), "export default 1").expect("write bracket");
    std::fs::write(dir.join("src/main.rs"), "fn main() {}").expect("write rs");

    let text = "Check @node_modules/@types/node/index.d.ts @src/app/(auth)/login.tsx @pages/[id].tsx and @src/main.rs,";
    let prepared = prepare_user_message(&dir, text, &[]).expect("lexical prepare");
    let labels: Vec<&str> = prepared
        .attachments
        .iter()
        .map(|att| att.label.as_str())
        .collect();
    assert_eq!(
        labels,
        vec![
            "node_modules/@types/node/index.d.ts",
            "src/app/(auth)/login.tsx",
            "pages/[id].tsx",
            "src/main.rs",
        ]
    );

    let web_prepared = prepare_ai_web_message(&dir, "u-lex", text, &[]).expect("web lexical");
    assert_eq!(web_prepared.files.len(), 4);
    assert_eq!(web_prepared.web_prompt, "Check and ,");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tracked_mention_ranges_for_trimmed_maps_offsets_and_filters_kinds() {
    let raw =
        "  \n\t@docs/my file.md and /opt/my app and @[refer-file](a.rs) and @assets/my pic.png\t  ";
    let mut spans = crate::app::markdown::TrackedSpans::default();

    let file_start = raw.find("@docs/my file.md").expect("file");
    let file_end = file_start + "@docs/my file.md".len();
    spans.insert(
        file_start..file_end,
        crate::app::markdown::TrackedSpanKind::FileMention,
        raw,
    );

    let paste_start = raw.find("/opt/my app").expect("paste");
    let paste_end = paste_start + "/opt/my app".len();
    spans.insert(
        paste_start..paste_end,
        crate::app::markdown::TrackedSpanKind::PastedPath,
        raw,
    );

    let ref_start = raw.find("@[refer-file](a.rs)").expect("ref");
    let ref_end = ref_start + "@[refer-file](a.rs)".len();
    spans.insert(
        ref_start..ref_end,
        crate::app::markdown::TrackedSpanKind::Reference(ReferKind::File),
        raw,
    );

    let img_start = raw.find("@assets/my pic.png").expect("img");
    let img_end = img_start + "@assets/my pic.png".len();
    spans.insert(
        img_start..img_end,
        crate::app::markdown::TrackedSpanKind::FileMention,
        raw,
    );

    let trimmed = raw.trim();
    let ranges = tracked_mention_ranges_for_trimmed(raw, &spans);
    assert_eq!(ranges.len(), 2);
    assert_eq!(&trimmed[ranges[0].clone()], "@docs/my file.md");
    assert_eq!(&trimmed[ranges[1].clone()], "@assets/my pic.png");

    // 纯空白输入应安全返回空集合
    assert!(tracked_mention_ranges_for_trimmed("   \t\n ", &spans).is_empty());
}

#[test]
fn prepare_with_spans_ignores_fenced_inline_and_invalid_ranges() {
    let dir = temp_dir("spans-guards");
    std::fs::create_dir_all(dir.join("docs")).expect("mkdir");
    std::fs::write(dir.join("docs/my file.md"), "content").expect("write");

    let text = "```\n@docs/my file.md\n```\n`@docs/my file.md` ok 中文";
    let fenced_start = text.find("@docs/my file.md").expect("fenced");
    let fenced_end = fenced_start + "@docs/my file.md".len();
    let inline_start = text[fenced_end..]
        .find("@docs/my file.md")
        .map(|off| fenced_end + off)
        .expect("inline");
    let inline_end = inline_start + "@docs/my file.md".len();
    let non_boundary = text.find("中文").expect("cjk") + 1;

    let prepared = prepare_user_message_with_spans(
        &dir,
        text,
        &[],
        &[
            fenced_start..fenced_end,
            inline_start..inline_end,
            non_boundary..text.len(),
            0..text.len() + 10,
            5..5,
        ],
    )
    .expect("safe prepare");
    assert!(prepared.attachments.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prepare_and_render_remote_reference_includes_password_and_excludes_secrets() {
    use crate::config::remote::{RemoteAuthType, RemoteHostConfig, RemoteOs, RemoteSettings};
    use crate::db::chat::MessageAttachmentMeta;

    let dir = temp_dir("remote-ref");
    let settings = RemoteSettings {
        hosts: vec![
            RemoteHostConfig {
                id: "remote-1".into(),
                name: "prod-box".into(),
                os: Some(RemoteOs::Linux),
                ip: "10.0.0.1:2222".into(),
                username: "deploy".into(),
                auth_type: RemoteAuthType::Password,
                password: "p@ss\"<>&".into(),
                private_key_path: "/home/u/.ssh/id_ed25519".into(),
                passphrase: "secret-passphrase".into(),
                host_key_fingerprint: Some("SHA256:abcdef".into()),
            },
            RemoteHostConfig {
                id: "remote-2".into(),
                name: String::new(),
                os: Some(RemoteOs::Windows),
                ip: "10.0.0.2".into(),
                username: "admin".into(),
                auth_type: RemoteAuthType::Publickey,
                password: String::new(),
                private_key_path: "~/.ssh/key".into(),
                passphrase: String::new(),
                host_key_fingerprint: None,
            },
        ],
    };

    let text = "Check @[refer-remote](remote-1) and @[refer-remote](remote-1) and @[refer-remote](remote-2) and @[refer-remote](missing)";
    let prepared =
        prepare_user_message_with_spans_and_remote(&dir, text, &[], &[], Some(&settings))
            .expect("prepare remote");
    assert_eq!(prepared.attachments.len(), 3);
    assert_eq!(prepared.attachments[0].kind, MessageAttachmentKind::Remote);
    assert_eq!(prepared.attachments[0].label, "prod-box");

    let metas: Vec<MessageAttachmentMeta> = prepared
        .attachments
        .iter()
        .enumerate()
        .map(|(i, att)| MessageAttachmentMeta {
            id: format!("r-{i}"),
            position: i as i64,
            kind: att.kind,
            label: att.label.clone(),
            marker_start: att.marker_start,
            marker_end: att.marker_end,
            source_path: att.source_path.clone(),
            mime: None,
            width: None,
            height: None,
        })
        .collect();

    assert!(
        render_user_references_block(&metas).is_none(),
        "Remote attachments must not duplicate inside <user_references>"
    );

    let blocks = remote_reference_blocks(&metas);
    assert_eq!(blocks.len(), 2, "duplicate remote-1 must be deduped");
    assert!(blocks[0].contains("host_id=\"remote-1\""));
    assert!(blocks[0].contains("password=\"p@ss&quot;&lt;&gt;&amp;\""));
    assert!(!blocks[0].contains("id_ed25519"));
    assert!(!blocks[0].contains("secret-passphrase"));
    assert!(!blocks[0].contains("SHA256:abcdef"));

    assert!(blocks[1].contains("host_id=\"remote-2\""));
    assert!(blocks[1].contains("auth_type=\"publickey\""));
    assert!(
        !blocks[1].contains("password="),
        "empty password on publickey host must be omitted"
    );

    let text_blocks = remote_reference_blocks_from_text(text, &settings);
    assert_eq!(text_blocks, blocks);

    let _ = std::fs::remove_dir_all(&dir);
}

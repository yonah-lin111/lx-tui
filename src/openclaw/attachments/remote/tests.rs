use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine;
use image::{ImageBuffer, ImageFormat, Rgb, Rgba};

use super::*;
use crate::openclaw::attachments::AttachmentTransportMode;
use crate::openclaw::protocol::GatewayPolicy;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lx-openclaw-remote-test-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn noisy_rgb_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
        let h = (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663))
            .wrapping_add(x.wrapping_mul(y));
        Rgb([
            (h & 0xFF) as u8,
            ((h >> 8) & 0xFF) as u8,
            ((h >> 16) & 0xFF) as u8,
        ])
    });
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

fn transparent_rgba_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
        let h = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519);
        let alpha = if (x + y) % 5 == 0 { 128 } else { 255 };
        Rgba([
            (h & 0xFF) as u8,
            ((h >> 8) & 0xFF) as u8,
            ((h >> 16) & 0xFF) as u8,
            alpha,
        ])
    });
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

#[test]
fn transport_mode_and_reexports_are_available() {
    assert_ne!(
        AttachmentTransportMode::Local,
        AttachmentTransportMode::Remote
    );
    assert_eq!(MAX_REMOTE_IMAGE_SOURCE_BYTES, 64 * 1024 * 1024);
    assert_eq!(MAX_REMOTE_FOLDER_FILES, 80);
    assert_eq!(MAX_REMOTE_FOLDER_SINGLE_FILE_BYTES, 256 * 1024);
    assert_eq!(MAX_REMOTE_FOLDER_BUNDLE_BYTES, 2 * 1024 * 1024);
}

#[test]
fn rewrite_remote_outgoing_paths_handles_all_token_shapes_and_protections() {
    let dir = TempDirGuard::new("rewrite");
    let file_path = dir.path().join("main.rs");
    let img_path = dir.path().join("shot (1).png");
    let folder_path = dir.path().join("module");
    let sibling_file = folder_path.join("extra.rs");
    std::fs::create_dir_all(&folder_path).unwrap();
    std::fs::write(&file_path, "fn main() {}\n").unwrap();
    std::fs::write(&img_path, [0x89, b'P', b'N', b'G']).unwrap();
    std::fs::write(&sibling_file, "pub fn x() {}\n").unwrap();

    let replacements = vec![
        (file_path.clone(), "[Attached file: main.rs]".to_string()),
        (
            img_path.clone(),
            "[Attached image: shot (1).png]".to_string(),
        ),
        (
            folder_path.clone(),
            "[Attached folder bundle: module.bundle.txt (1 files)]".to_string(),
        ),
    ];

    let raw = format!(
        "See @[refer-file]({}) and @[refer-image]({}/shot\\ \\(1\\).png) and @[refer-folder]({}/)\n\
         Also check \"{}\", '{}', @{}, and @{}.\n\
         Do not touch `@[refer-file]({})`, @[refer-skill](/skills/rust/SKILL.md), or {}/extra.rs.\n\
         ```\n{}\n```",
        file_path.display(),
        dir.path().display(),
        folder_path.display(),
        file_path.display(),
        img_path.display(),
        folder_path.display(),
        file_path.display(),
        file_path.display(),
        folder_path.display(),
        file_path.display(),
    );

    let rewritten = rewrite_remote_outgoing_paths(&raw, &replacements);
    assert!(rewritten.contains("See [Attached file: main.rs] and [Attached image: shot (1).png] and [Attached folder bundle: module.bundle.txt (1 files)]"));
    assert!(rewritten.contains(
        "Also check [Attached file: main.rs], [Attached image: shot (1).png], [Attached folder bundle: module.bundle.txt (1 files)], and [Attached file: main.rs]."
    ));
    assert!(rewritten.contains(&format!("`@[refer-file]({})`", file_path.display())));
    assert!(rewritten.contains("@[refer-skill](/skills/rust/SKILL.md)"));
    assert!(rewritten.contains(&format!("{}/extra.rs", folder_path.display())));
    assert!(rewritten.contains(&format!("```\n{}\n```", file_path.display())));
}

#[test]
fn rewrite_remote_outgoing_paths_supports_relative_at_mentions_and_avoids_label_reentry() {
    let replacements = vec![
        (
            PathBuf::from("/workspace/src/lib.rs"),
            "[Attached file: lib.rs]".to_string(),
        ),
        (
            PathBuf::from("notes.txt"),
            "[Attached file: notes.txt]".to_string(),
        ),
    ];

    let msg = "Check @src/lib.rs and @[refer-file](notes.txt) and notes.txt";
    let rewritten = rewrite_remote_outgoing_paths(msg, &replacements);
    assert_eq!(
        rewritten,
        "Check [Attached file: lib.rs] and [Attached file: notes.txt] and [Attached file: notes.txt]"
    );
}

#[test]
fn oversized_generated_png_is_compressed_in_memory_without_modifying_disk_file() {
    let dir = TempDirGuard::new("compress-png");
    let big_png = dir.path().join("huge.png");

    // 1600x1600 随机噪声 PNG 超过 6 MiB 默认上限，测试真实默认策略压缩路径。
    let original_bytes = noisy_rgb_png_bytes(1600, 1600);
    assert!(
        original_bytes.len() > GatewayPolicy::default().max_image_bytes,
        "generated test PNG should exceed 6 MiB, got {} bytes",
        original_bytes.len()
    );
    std::fs::write(&big_png, &original_bytes).unwrap();

    let policy = GatewayPolicy::default();
    let msg = format!("Please inspect @[refer-image]({})", big_png.display());
    let prepared = pack_remote_attachments(msg, std::slice::from_ref(&big_png), &policy).unwrap();

    assert_eq!(
        prepared.message,
        "Please inspect [Attached image: huge.png]"
    );
    assert_eq!(prepared.attachments.len(), 1);
    assert_eq!(prepared.attachments[0].kind, "image");
    assert_eq!(prepared.attachments[0].mime_type, "image/jpeg");
    assert_eq!(prepared.attachments[0].file_name, "huge.png");

    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&prepared.attachments[0].content)
        .unwrap();
    assert!(decoded.len() <= policy.max_image_bytes);
    assert_eq!(prepared.compressed_images.len(), 1);
    assert_eq!(prepared.compressed_images[0].0, "huge.png");
    assert_eq!(prepared.compressed_images[0].1, original_bytes.len() as u64);
    assert_eq!(prepared.compressed_images[0].2, decoded.len());

    // 磁盘原文件绝不能被修改。
    let disk_after = std::fs::read(&big_png).unwrap();
    assert_eq!(disk_after, original_bytes);
}

#[test]
fn oversized_alpha_png_preserves_png_when_resized_fits_and_falls_back_to_jpeg_otherwise() {
    let dir = TempDirGuard::new("compress-alpha");
    let alpha_png = dir.path().join("overlay.png");
    let png_bytes = transparent_rgba_png_bytes(900, 900);
    std::fs::write(&alpha_png, &png_bytes).unwrap();

    // 极端小限额逼迫带透明通道 PNG 回退到白底 JPEG。
    let tight_policy = GatewayPolicy {
        max_payload_bytes: 2 * 1024 * 1024,
        tick_interval_ms: 30_000,
        max_attachment_bytes: 1_000_000,
        max_image_bytes: 200 * 1024,
    };
    assert!(png_bytes.len() > tight_policy.max_image_bytes);

    let prepared = pack_remote_attachments(
        format!("Check {}", alpha_png.display()),
        std::slice::from_ref(&alpha_png),
        &tight_policy,
    )
    .unwrap();
    assert_eq!(prepared.attachments.len(), 1);
    assert_eq!(prepared.attachments[0].kind, "image");
    assert_eq!(prepared.attachments[0].mime_type, "image/jpeg");
    assert_eq!(prepared.compressed_images.len(), 1);

    // 磁盘原图保持不变。
    assert_eq!(std::fs::read(&alpha_png).unwrap(), png_bytes);
}

#[test]
fn folder_bundle_respects_gitignore_skips_binary_and_builds_tree() {
    let dir = TempDirGuard::new("folder-ok");
    let repo = dir.path().join("my_project");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("node_modules/pkg")).unwrap();
    std::fs::create_dir_all(repo.join("target/debug")).unwrap();
    std::fs::create_dir_all(repo.join("ignored_dir")).unwrap();

    std::fs::write(repo.join(".gitignore"), "*.log\nignored_dir/\n").unwrap();
    std::fs::write(repo.join("README.md"), "# My Project\n").unwrap();
    std::fs::write(repo.join("src/lib.rs"), "pub fn hello() -> u32 { 42 }\n").unwrap();
    std::fs::write(repo.join("debug.log"), "should be gitignored\n").unwrap();
    std::fs::write(repo.join("ignored_dir/secret.txt"), "ignored\n").unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(
        repo.join("node_modules/pkg/index.js"),
        "module.exports = 1;\n",
    )
    .unwrap();
    std::fs::write(repo.join("target/debug/out.txt"), "build output\n").unwrap();
    std::fs::write(repo.join("src/blob.bin"), [0x00, 0x01, 0x02, 0xFF]).unwrap();

    let policy = GatewayPolicy::default();
    let prepared = pack_remote_attachments(
        format!("Review @[refer-folder]({})", repo.display()),
        std::slice::from_ref(&repo),
        &policy,
    )
    .unwrap();

    assert_eq!(
        prepared.message,
        "Review [Attached folder bundle: my_project.bundle.txt (2 files)]"
    );
    assert_eq!(prepared.attachments.len(), 1);
    assert_eq!(prepared.attachments[0].kind, "file");
    assert_eq!(prepared.attachments[0].mime_type, "text/plain");
    assert_eq!(prepared.attachments[0].file_name, "my_project.bundle.txt");
    assert_eq!(
        prepared.bundled_folders,
        vec![("my_project".to_string(), 2, 1)]
    );

    let bundle_bytes = base64::engine::general_purpose::STANDARD
        .decode(&prepared.attachments[0].content)
        .unwrap();
    let bundle_text = String::from_utf8(bundle_bytes).unwrap();
    assert!(bundle_text.contains("## Directory Tree"));
    assert!(bundle_text.contains("my_project/"));
    assert!(bundle_text.contains("README.md"));
    assert!(bundle_text.contains("src/"));
    assert!(bundle_text.contains("lib.rs"));
    assert!(bundle_text.contains("=== BEGIN FILE: src/lib.rs ==="));
    assert!(bundle_text.contains("pub fn hello() -> u32 { 42 }"));
    assert!(!bundle_text.contains("should be gitignored"));
    assert!(!bundle_text.contains("ignored_dir"));
    assert!(!bundle_text.contains("node_modules"));
    assert!(!bundle_text.contains("build output"));
    assert!(!bundle_text.contains("blob.bin"));
}

#[test]
fn folder_bundle_rejects_empty_binary_only_over_count_and_over_bytes() {
    let policy = GatewayPolicy::default();

    // 1. 空目录或仅含二进制文件
    let empty_dir = TempDirGuard::new("folder-empty");
    let bin_only = empty_dir.path().join("bin_only");
    std::fs::create_dir_all(&bin_only).unwrap();
    std::fs::write(bin_only.join("data.bin"), [0x00, 0xFE, 0xFF, 0x00]).unwrap();
    let err = pack_remote_attachments("go".to_string(), &[bin_only], &policy).unwrap_err();
    assert_eq!(err.len(), 1);
    assert!(err[0].reason.contains("no readable text files"));

    // 2. 超过 80 个文件上限
    let many_dir = TempDirGuard::new("folder-many");
    let root_many = many_dir.path().join("many");
    std::fs::create_dir_all(&root_many).unwrap();
    for i in 0..=MAX_REMOTE_FOLDER_FILES {
        std::fs::write(root_many.join(format!("f_{i:03}.txt")), "ok\n").unwrap();
    }
    let err = pack_remote_attachments("go".to_string(), &[root_many], &policy).unwrap_err();
    assert_eq!(err.len(), 1);
    assert!(err[0].reason.contains("80-file"));

    // 3. 单文件超过 256 KiB 上限
    let single_big_dir = TempDirGuard::new("folder-single-big");
    let root_single = single_big_dir.path().join("single_big");
    std::fs::create_dir_all(&root_single).unwrap();
    let oversized_text = "a".repeat((MAX_REMOTE_FOLDER_SINGLE_FILE_BYTES as usize) + 128);
    std::fs::write(root_single.join("huge.txt"), oversized_text).unwrap();
    let err = pack_remote_attachments("go".to_string(), &[root_single], &policy).unwrap_err();
    assert_eq!(err.len(), 1);
    assert!(err[0].reason.contains("single-file"));

    // 4. 总打包体积超过 remaining_wire_budget / 2
    let bundle_big_dir = TempDirGuard::new("folder-bundle-big");
    let root_bundle = bundle_big_dir.path().join("bundle_big");
    std::fs::create_dir_all(&root_bundle).unwrap();
    std::fs::write(root_bundle.join("a.txt"), "x".repeat(4096)).unwrap();
    let tiny_wire_policy = GatewayPolicy {
        max_payload_bytes: FRAME_HEADROOM_BYTES + 4096,
        tick_interval_ms: 30_000,
        max_attachment_bytes: 1_000_000,
        max_image_bytes: 1_000_000,
    };
    let err =
        pack_remote_attachments("go".to_string(), &[root_bundle], &tiny_wire_policy).unwrap_err();
    assert_eq!(err.len(), 1);
    assert!(err[0].reason.contains("exceeds"));
}

#[test]
fn rejects_oversized_non_image_file_and_wire_budget_overflow_atomically() {
    let dir = TempDirGuard::new("reject-atomic");
    let small_txt = dir.path().join("ok.txt");
    let big_pdf = dir.path().join("manual.pdf");
    std::fs::write(&small_txt, "hello world").unwrap();

    // 稀疏大文件触发 max_attachment_bytes 拦截而不实际读满内存
    let pdf_file = std::fs::File::create(&big_pdf).unwrap();
    pdf_file.set_len(20 * 1024 * 1024).unwrap();
    drop(pdf_file);

    let policy = GatewayPolicy::default();
    let msg = format!(
        "Read @[refer-file]({}) and @[refer-file]({})",
        small_txt.display(),
        big_pdf.display()
    );
    let err = pack_remote_attachments(msg, &[small_txt.clone(), big_pdf], &policy).unwrap_err();
    assert_eq!(err.len(), 1);
    assert!(err[0].reason.contains("manual.pdf"));
    assert!(
        err[0]
            .reason
            .contains("exceeds the remote attachment limit")
    );

    // 两个单文件都在 max_attachment_bytes 内，但合起来超过剩余 WS 帧预算 -> 原子拒绝
    let part1 = dir.path().join("part1.bin");
    let part2 = dir.path().join("part2.bin");
    std::fs::write(&part1, vec![0x42; 600]).unwrap();
    std::fs::write(&part2, vec![0x43; 600]).unwrap();

    let tight_frame_policy = GatewayPolicy {
        max_payload_bytes: FRAME_HEADROOM_BYTES + 1000,
        tick_interval_ms: 30_000,
        max_attachment_bytes: 900,
        max_image_bytes: 900,
    };
    let err = pack_remote_attachments("send".to_string(), &[part1, part2], &tight_frame_policy)
        .unwrap_err();
    assert_eq!(err.len(), 1);
    assert!(err[0].reason.contains("part2.bin"));
    assert!(err[0].reason.contains("WebSocket frame budget"));
}

#[test]
fn rejects_missing_path_and_over_64mib_source_image() {
    let dir = TempDirGuard::new("missing-and-huge-img");
    let missing = dir.path().join("does_not_exist.rs");
    let huge_png = dir.path().join("monster.png");
    let file = std::fs::File::create(&huge_png).unwrap();
    file.set_len(MAX_REMOTE_IMAGE_SOURCE_BYTES + 1024).unwrap();
    drop(file);

    let policy = GatewayPolicy::default();
    let err =
        pack_remote_attachments("check".to_string(), &[missing, huge_png], &policy).unwrap_err();
    assert_eq!(err.len(), 2);
    assert!(err[0].reason.contains("does not exist"));
    assert!(err[1].reason.contains("64.0 MiB"));
}

#[test]
fn folder_bundle_honors_max_attachment_bytes() {
    let dir = TempDirGuard::new("folder-attach-cap");
    let root = dir.path().join("capped");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "x".repeat(4096)).unwrap();

    let policy = GatewayPolicy {
        max_payload_bytes: 64 * 1024 * 1024,
        tick_interval_ms: 30_000,
        max_attachment_bytes: 900,
        max_image_bytes: 1024,
    };
    let err = pack_remote_attachments("go".to_string(), &[root], &policy).unwrap_err();
    assert_eq!(err.len(), 1);
    assert!(err[0].reason.contains("900 B"), "{}", err[0].reason);
}

#[test]
fn folder_bundle_skips_secret_files_by_name_and_extension() {
    let dir = TempDirGuard::new("folder-secrets");
    let root = dir.path().join("secrets");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("notes.txt"), "hello\n").unwrap();
    std::fs::write(root.join("creds.json"), "keep\n").unwrap();
    std::fs::write(root.join("server.pem"), "-----BEGIN-----\n").unwrap();
    std::fs::write(root.join(".npmrc"), "token=abc\n").unwrap();
    std::fs::write(root.join("id_rsa"), "private\n").unwrap();

    let prepared = pack_remote_attachments(
        "Review".to_string(),
        std::slice::from_ref(&root),
        &GatewayPolicy::default(),
    )
    .unwrap();

    assert_eq!(
        prepared.bundled_folders,
        vec![("secrets".to_string(), 2, 2)]
    );
    let bundle_text = String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(&prepared.attachments[0].content)
            .unwrap(),
    )
    .unwrap();
    assert!(bundle_text.contains("notes.txt"));
    assert!(bundle_text.contains("creds.json"));
    assert!(!bundle_text.contains("server.pem"));
    assert!(!bundle_text.contains(".npmrc"));
    assert!(!bundle_text.contains("id_rsa"));
}

#[test]
fn rewrite_remote_outgoing_paths_swallows_at_before_space_containing_raw_path() {
    let replacements = vec![(
        PathBuf::from("/workspace/My Notes.txt"),
        "[Attached file: My Notes.txt]".to_string(),
    )];

    let rewritten = rewrite_remote_outgoing_paths(
        "Please read @/workspace/My Notes.txt and @/workspace/Other File.txt",
        &replacements,
    );
    assert_eq!(
        rewritten,
        "Please read [Attached file: My Notes.txt] and @/workspace/Other File.txt"
    );
}

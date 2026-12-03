use super::*;

#[test]
fn parse_path_text_accepts_absolute_lines() {
    let parsed = parse_path_text("/tmp/a b.png\n/tmp/中文 目录").expect("paths");
    assert_eq!(
        parsed,
        vec![
            std::path::PathBuf::from("/tmp/a b.png"),
            std::path::PathBuf::from("/tmp/中文 目录")
        ]
    );
}

#[test]
fn parse_path_text_rejects_empty_lines_and_relative() {
    assert_eq!(parse_path_text("/tmp/a\n\n/tmp/b"), None);
    assert_eq!(parse_path_text("relative/path"), None);
    assert_eq!(parse_path_text(""), None);
    assert_eq!(parse_path_text("/tmp/a\nrelative"), None);
}

#[test]
fn parse_path_text_keeps_inner_and_edge_spaces() {
    let parsed = parse_path_text("/tmp/a  b\n").expect("path");
    assert_eq!(parsed, vec![std::path::PathBuf::from("/tmp/a  b")]);
}

#[cfg(not(windows))]
#[test]
fn parse_file_uri_decodes_percent_and_localhost() {
    let parsed = parse_path_text("file:///tmp/a%20b.png").expect("uri");
    assert_eq!(parsed, vec![std::path::PathBuf::from("/tmp/a b.png")]);
    let parsed = parse_path_text("file://localhost/tmp/中文").expect("uri");
    assert_eq!(parsed, vec![std::path::PathBuf::from("/tmp/中文")]);
}

#[test]
fn parse_file_uri_rejects_remote_host_and_bad_escapes() {
    assert_eq!(parse_path_text("file://example.com/tmp/a"), None);
    assert_eq!(parse_path_text("file:///tmp/%2"), None);
    assert_eq!(parse_path_text("file:///tmp/%zz"), None);
    assert_eq!(parse_path_text("/tmp/a\0b"), None);
}

#[test]
fn is_image_matches_known_signatures() {
    assert!(is_image(&[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00
    ]));
    assert!(is_image(&[0xFF, 0xD8, 0xFF, 0xE0]));
    assert!(is_image(b"GIF89a...."));
    assert!(is_image(b"RIFF\x00\x00\x00\x00WEBPVP8 "));
    assert!(is_image(b"BM....."));
    assert!(is_image(b"II\x2a\x00"));
    assert!(is_image(b"MM\x00\x2a"));
    assert!(!is_image(b"plain text"));
    assert!(!is_image(b"RIFF....."));
}

#[test]
fn sniff_image_file_reads_header_and_ignores_missing() {
    let dir = std::env::temp_dir().join("lx-tui-sniff-test");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let png = dir.join("a.png");
    std::fs::write(&png, [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]).expect("write png");
    let text = dir.join("a.txt");
    std::fs::write(&text, b"hello").expect("write txt");
    assert!(sniff_image_file(&png));
    assert!(!sniff_image_file(&text));
    assert!(!sniff_image_file(&dir.join("missing.png")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resolve_pasted_path_prefers_literal_then_unescapes_shell_escapes() {
    let dir = std::env::temp_dir().join("lx-tui-resolve-pasted");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let plain = dir.join("plain.md");
    std::fs::write(&plain, b"x").expect("plain file");
    let real = dir.join("ai_agent_api(1).md");
    std::fs::write(&real, b"x").expect("paren file");
    let escaped = std::path::PathBuf::from(format!("{}/ai_agent_api\\(1\\).md", dir.display()));

    assert_eq!(
        crate::platform::resolve_pasted_path(&plain),
        Some(plain.clone()),
        "原文存在时原样返回"
    );
    assert!(!escaped.exists(), "转义形式本身不是文件");
    assert_eq!(
        crate::platform::resolve_pasted_path(&escaped),
        Some(real.clone()),
        "shell 转义路径回落为真实路径"
    );

    let backslash = dir.join("literal\\(1).md");
    std::fs::write(&backslash, b"x").expect("backslash file");
    assert_eq!(
        crate::platform::resolve_pasted_path(&backslash),
        Some(backslash.clone()),
        "文件名真含反斜杠时优先原文"
    );
    assert_eq!(
        crate::platform::resolve_pasted_path(std::path::Path::new("/nope/\\a.md")),
        None
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn normalize_strips_shell_escapes_and_drag_trailing_space() {
    assert_eq!(
        normalize_pasted_path_input("/Users/yonah/Desktop/test\\ one"),
        "/Users/yonah/Desktop/test one"
    );
    assert_eq!(
        normalize_pasted_path_input("/Users/yonah/Desktop/test\\ one "),
        "/Users/yonah/Desktop/test one",
        "终端拖拽附带的尾随空格必须丢弃"
    );
    assert_eq!(
        normalize_pasted_path_input("~/Desktop/test\\ one"),
        "~/Desktop/test one"
    );
    assert_eq!(
        normalize_pasted_path_input("/Users/yonah/Desktop/ai\\(1\\).md"),
        "/Users/yonah/Desktop/ai(1).md"
    );
    assert_eq!(
        normalize_pasted_path_input("/Users/yonah/Desktop/test\\ "),
        "/Users/yonah/Desktop/test ",
        "被转义的尾随空格属于路径本身，必须保留"
    );
    assert_eq!(normalize_pasted_path_input(" \t\r\n"), "");
    assert_eq!(normalize_pasted_path_input(""), "");
}

#[test]
fn normalize_strips_posix_single_quotes() {
    assert_eq!(
        normalize_pasted_path_input("'/Users/yonah/Desktop/test one'"),
        "/Users/yonah/Desktop/test one"
    );
    assert_eq!(
        normalize_pasted_path_input("'/Users/yonah/Desktop/test one' "),
        "/Users/yonah/Desktop/test one"
    );
    assert_eq!(
        normalize_pasted_path_input("'/Users/yonah/Desktop/it'\\''s one'"),
        "/Users/yonah/Desktop/it's one",
        "POSIX 单引号内的转义序列必须还原"
    );
}

#[test]
fn normalize_strips_double_quotes_and_keeps_windows_separators() {
    assert_eq!(
        normalize_pasted_path_input("\"/Users/yonah/Desktop/test one\""),
        "/Users/yonah/Desktop/test one"
    );
    assert_eq!(
        normalize_pasted_path_input("\"C:\\Users\\yonah\\Desktop\\test one\""),
        "C:\\Users\\yonah\\Desktop\\test one",
        "Windows 原生反斜杠路径保留分隔符"
    );
    assert_eq!(
        normalize_pasted_path_input("\"/tmp/a\\\\b\""),
        "/tmp/a\\b",
        "非 Windows 路径的双引号转义还原为单个反斜杠"
    );
    assert_eq!(
        normalize_pasted_path_input("\"\\\\server\\share\""),
        "\\\\server\\share",
        "UNC 路径保持反斜杠分隔符"
    );
}

#[cfg(not(windows))]
#[test]
fn normalize_decodes_file_uris() {
    assert_eq!(
        normalize_pasted_path_input("file:///Users/yonah/Desktop/test%20one"),
        "/Users/yonah/Desktop/test one"
    );
    assert_eq!(
        normalize_pasted_path_input("file://localhost/Users/yonah/Desktop/test%20one"),
        "/Users/yonah/Desktop/test one"
    );
    assert_eq!(
        normalize_pasted_path_input("'file:///Users/yonah/Desktop/test%20one'"),
        "/Users/yonah/Desktop/test one"
    );
}

#[cfg(not(windows))]
#[test]
fn normalize_keeps_existing_literal_backslash_name() {
    let dir = std::env::temp_dir().join("lx-tui-normalize-literal");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let literal = dir.join("test\\one");
    std::fs::write(&literal, b"x").expect("literal backslash file");
    let text = literal.display().to_string();
    assert_eq!(
        normalize_pasted_path_input(&text),
        text,
        "文件名真含反斜杠时优先原文"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(windows))]
#[test]
fn parse_path_text_accepts_quoted_escaped_and_file_uri_paths() {
    let dir = std::env::temp_dir().join("lx-tui-paste-forms");
    let target = dir.join("test one");
    std::fs::create_dir_all(&target).expect("temp dir");
    let display = target.display().to_string();
    let escaped = format!("{} ", display.replace(' ', "\\ "));
    let single = format!("'{display}'");
    let double = format!("\"{display}\"");
    let uri = format!("file://{}", display.replace(' ', "%20"));

    for input in [&escaped, &single, &double, &uri] {
        let parsed = parse_path_text(input).unwrap_or_else(|| panic!("解析失败: {input}"));
        assert_eq!(parsed.len(), 1, "input={input}");
        assert_eq!(
            crate::platform::resolve_pasted_path(&parsed[0]),
            Some(target.clone()),
            "input={input}"
        );
    }
    // 引号与 URI 形式解析后直接落到真实路径；转义形式由解析后的路径再归一化。
    for input in [&single, &double, &uri] {
        assert_eq!(
            parse_path_text(input),
            Some(vec![target.clone()]),
            "input={input}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn home_dir_from_vars_prefers_home_then_userprofile_then_drive() {
    let os = |value: &str| Some(std::ffi::OsString::from(value));

    assert_eq!(
        home_dir_from_vars(
            os("/home/u"),
            os("C:\\Users\\u"),
            os("C:"),
            os("\\Users\\u")
        ),
        Some(std::path::PathBuf::from("/home/u")),
        "HOME 优先"
    );
    assert_eq!(
        home_dir_from_vars(
            Some(std::ffi::OsString::new()),
            os("C:\\Users\\u"),
            os("C:"),
            os("\\Users\\u")
        ),
        Some(std::path::PathBuf::from("C:\\Users\\u")),
        "空 HOME 视为缺失，回退 USERPROFILE"
    );
    assert_eq!(
        home_dir_from_vars(None, None, os("C:"), os("\\Users\\u")),
        Some(std::path::PathBuf::from("C:\\Users\\u")),
        "最终回退 HOMEDRIVE + HOMEPATH"
    );
    assert_eq!(
        home_dir_from_vars(None, None, None, os("\\Users\\u")),
        None,
        "缺少 HOMEDRIVE 时不拼接"
    );
    assert_eq!(home_dir_from_vars(None, None, None, None), None);
}

#[cfg(not(windows))]
#[test]
fn normalize_is_idempotent_for_existing_directory_with_trailing_space() {
    let dir = std::env::temp_dir().join(format!("lx-tui-normalize-space-{}", std::process::id()));
    let target = dir.join("test one ");
    std::fs::create_dir_all(&target).expect("create trailing-space dir");
    let display = target.display().to_string();
    let escaped = display.replace(' ', "\\ ");

    let once = normalize_pasted_path_input(&escaped);
    assert_eq!(once, display, "转义形式必须还原为含尾随空格的真实目录");
    assert_eq!(
        normalize_pasted_path_input(&once),
        display,
        "已存在的原样路径再次归一化必须保持不变"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(windows))]
#[test]
fn parse_file_uri_accepts_case_insensitive_localhost_and_rejects_nul() {
    let parsed = parse_path_text("file://LOCALHOST/tmp/a%20b.png").expect("uri");
    assert_eq!(parsed, vec![std::path::PathBuf::from("/tmp/a b.png")]);
    assert_eq!(
        parse_path_text("file:///tmp/a%00b.png"),
        None,
        "解码出 NUL 的 URI 必须拒绝"
    );
}

#[test]
fn parse_path_like_accepts_windows_drive_and_unc_paths() {
    assert_eq!(
        crate::platform::parse_path_like_text(r#""C:\Users\Lenovo\Desktop\eol config""#),
        Some(vec![r"C:\Users\Lenovo\Desktop\eol config".to_string()])
    );
    assert_eq!(
        parse_path_like_text(r"C:\Users\Lenovo\Desktop\eol config "),
        Some(vec![r"C:\Users\Lenovo\Desktop\eol config".to_string()])
    );
    assert_eq!(
        parse_path_like_text(r"'C:\Users\Lenovo\Desktop\eol config'"),
        Some(vec![r"C:\Users\Lenovo\Desktop\eol config".to_string()])
    );
    assert_eq!(
        parse_path_like_text("D:/proj/a.rs"),
        Some(vec!["D:/proj/a.rs".to_string()])
    );
    assert_eq!(
        parse_path_like_text(r"\\server\share\dir name"),
        Some(vec![r"\\server\share\dir name".to_string()])
    );
    assert_eq!(
        parse_path_like_text(r#""\\server\share\dir name""#),
        Some(vec![r"\\server\share\dir name".to_string()])
    );
    // 残缺 UNC 形态必须拒绝
    assert_eq!(parse_path_like_text(r"\\server"), None);
    assert_eq!(parse_path_like_text(r"\\server\"), None);
    assert_eq!(parse_path_like_text(r"\\\share"), None);
}

#[test]
fn parse_path_like_accepts_home_and_unix_multi_segment_paths() {
    assert_eq!(
        parse_path_like_text("~/Documents/my file.md"),
        Some(vec!["~/Documents/my file.md".to_string()])
    );
    assert_eq!(
        parse_path_like_text("~/Documents/my\\ file.md"),
        Some(vec!["~/Documents/my file.md".to_string()])
    );
    assert_eq!(
        parse_path_like_text("/opt/my app/a.conf"),
        Some(vec!["/opt/my app/a.conf".to_string()])
    );
    assert_eq!(
        parse_path_like_text("'/Users/a/eol config'"),
        Some(vec!["/Users/a/eol config".to_string()])
    );
    assert_eq!(
        parse_path_like_text(r"/Users/a/eol\ config"),
        Some(vec!["/Users/a/eol config".to_string()])
    );
    assert_eq!(
        parse_path_like_text(r"/Users/a/eol\ config "),
        Some(vec!["/Users/a/eol config".to_string()])
    );
    assert_eq!(parse_path_like_text("~"), None);
    assert_eq!(parse_path_like_text("~/"), None);
}

#[test]
fn parse_path_like_accepts_cross_platform_file_uris() {
    assert_eq!(
        parse_path_like_text("file:///C:/Users/Lenovo/Desktop/eol%20config"),
        Some(vec!["C:/Users/Lenovo/Desktop/eol config".to_string()])
    );
    assert_eq!(
        parse_path_like_text("'file:///C:/Users/Lenovo/Desktop/eol%20config'"),
        Some(vec!["C:/Users/Lenovo/Desktop/eol config".to_string()])
    );
    assert_eq!(
        parse_path_like_text("file://localhost/D:/proj/a.rs"),
        Some(vec!["D:/proj/a.rs".to_string()])
    );
    assert_eq!(
        parse_path_like_text("file:///opt/my%20app/a.conf"),
        Some(vec!["/opt/my app/a.conf".to_string()])
    );
    assert_eq!(parse_path_like_text("file://example.com/opt/a.conf"), None);
    assert_eq!(parse_path_like_text("file:///model"), None);
    assert_eq!(parse_path_like_text("file:///tmp/%zz"), None);
    assert_eq!(parse_path_like_text("file:///tmp/a%00b"), None);
    assert_eq!(parse_path_like_text("file:///tmp/a%0Ab"), None);
}

#[test]
fn parse_path_like_handles_multiline_and_crlf() {
    assert_eq!(
        parse_path_like_text(
            "\"C:\\Users\\Lenovo\\Desktop\\eol config\"\r\n/opt/my app/a.conf\r\n"
        ),
        Some(vec![
            r"C:\Users\Lenovo\Desktop\eol config".to_string(),
            "/opt/my app/a.conf".to_string(),
        ])
    );
    assert_eq!(
        parse_path_like_text("~/a.md\nD:/proj/a.rs\n"),
        Some(vec!["~/a.md".to_string(), "D:/proj/a.rs".to_string()])
    );
}

#[test]
fn parse_path_like_rejects_slash_commands_plain_text_and_invalid_lines() {
    for rejected in [
        "",
        "\n",
        "\r\n",
        "   ",
        "/model",
        "/cd",
        "/resume",
        "/help",
        "/",
        "//comment",
        "//",
        "/* TODO: fix */",
        "hello world",
        "src/main.rs",
        "/etc/hosts\nhello world",
        "/etc/hosts\n\n/opt/a.conf",
        "/etc/hosts\r\n\r\n/opt/a.conf",
        "/etc/hosts\n\n",
        "/etc/a\0b",
        "/etc/a\x1bb",
        "/etc/a\tb",
        "/etc/a\rb",
    ] {
        assert_eq!(parse_path_like_text(rejected), None, "input={rejected:?}");
    }
}

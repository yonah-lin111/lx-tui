use super::*;

use std::time::{SystemTime, UNIX_EPOCH};

/// 隔离临时目录：按测试名、进程号与时间戳唯一。
fn temp_dir(name: &str) -> PathBuf {
    let unique = format!(
        "lx-tui-config-tests-{}-{}-{}",
        name,
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    );
    let path = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&path).expect("temp dir");
    path
}

#[test]
fn default_round_trips_through_json() {
    let config = Config::default();
    let text = config.to_json();
    let parsed = Config::from_json(&text).expect("default json parses");
    assert_eq!(parsed, config);
}

#[test]
fn missing_keys_fall_back_to_defaults() {
    let parsed = Config::from_json(r#"{"sidebar_width": 30}"#).expect("partial json parses");
    assert_eq!(parsed.sidebar_width, 30);
    assert_eq!(parsed.sidebar_min_width, 18);
    assert_eq!(parsed.min_height, 10);
}

#[test]
fn legacy_narrow_width_in_json_is_ignored_and_stays_160() {
    let parsed = Config::from_json(r#"{"narrow_width": 80}"#).expect("legacy key ignored");
    assert_eq!(parsed.narrow_width, 160);
    assert!(!parsed.to_json().contains("narrow_width"));
}

#[test]
fn unknown_keys_are_ignored() {
    let parsed = Config::from_json(r#"{"future_option": true, "min_width": 50}"#)
        .expect("unknown key ignored");
    assert_eq!(parsed.min_width, 50);
}

#[test]
fn invalid_values_are_rejected() {
    // 非数字、越界、负值都可能出自手写文件。
    assert!(Config::from_json(r#"{"sidebar_width": "wide"}"#).is_err());
    assert!(Config::from_json(r#"{"sidebar_width": -1}"#).is_err());
    assert!(Config::from_json(r#"{"sidebar_width": 70000}"#).is_err());
    assert!(Config::from_json(r#"{"min_width": 1.5}"#).is_err());
    assert!(Config::from_json(r#"{"sidebar_width": 4}"#).is_err());
    assert!(Config::from_json("{").is_err());
    assert!(Config::from_json("[]").is_err());
}

#[test]
fn null_image_download_dir_is_treated_as_empty() {
    let parsed = Config::from_json(r#"{"image_download_dir": null}"#).expect("null value accepted");
    assert_eq!(parsed.image_download_dir, "");
    // 其他非字符串类型仍按非法拒绝。
    assert!(Config::from_json(r#"{"image_download_dir": true}"#).is_err());
}

#[test]
fn logging_defaults_are_info_and_off() {
    let config = Config::default();
    assert_eq!(config.log_level, "info");
    assert!(!config.log_payload);
}

#[test]
fn logging_fields_round_trip_and_accept_legacy_bool_forms() {
    let config = Config {
        log_level: "debug".into(),
        log_payload: true,
        ..Config::default()
    };
    let loaded = Config::from_json(&config.to_json()).expect("round trip");
    assert_eq!(loaded.log_level, "debug");
    assert!(loaded.log_payload);

    let numeric = Config::from_json(r#"{"log_payload": 1}"#).expect("numeric bool");
    assert!(numeric.log_payload);
    let null_fields =
        Config::from_json(r#"{"log_level": null, "log_payload": null}"#).expect("nulls accepted");
    assert_eq!(null_fields.log_level, "info");
    assert!(!null_fields.log_payload);
    let text = Config::from_json(r#"{"log_level":" WARN "}"#).expect("trim level");
    assert_eq!(text.log_level, "warn");
    assert!(Config::from_json(r#"{"log_level":"verbose"}"#).is_err());
    assert!(Config::from_json(r#"{"log_payload":"yes"}"#).is_err());
}

#[test]
fn web_theme_round_trips_and_rejects_unknown_values() {
    let config = Config {
        web_theme: "glass".into(),
        ..Config::default()
    };
    let loaded = Config::from_json(&config.to_json()).expect("round trip");
    assert_eq!(loaded.web_theme, "glass");

    let trimmed = Config::from_json(r#"{"web_theme":" GLASS "}"#).expect("trim theme");
    assert_eq!(trimmed.web_theme, "glass");
    let null_theme = Config::from_json(r#"{"web_theme":null}"#).expect("null theme");
    assert_eq!(null_theme.web_theme, "default");
    assert!(Config::from_json(r#"{"web_theme":"neon"}"#).is_err());
    assert!(Config::from_json(r#"{"web_theme":true}"#).is_err());
}

#[test]
fn web_language_round_trips_and_rejects_unknown_values() {
    assert_eq!(Config::default().web_language, "en");

    let config = Config {
        web_language: "zh".into(),
        ..Config::default()
    };
    let loaded = Config::from_json(&config.to_json()).expect("round trip");
    assert_eq!(loaded.web_language, "zh");

    let trimmed = Config::from_json(r#"{"web_language":" ZH "}"#).expect("trim language");
    assert_eq!(trimmed.web_language, "zh");
    let null_lang = Config::from_json(r#"{"web_language":null}"#).expect("null language");
    assert_eq!(null_lang.web_language, "en");
    assert!(Config::from_json(r#"{"web_language":"fr"}"#).is_err());
    assert!(Config::from_json(r#"{"web_language":""}"#).is_err());
    assert!(Config::from_json(r#"{"web_language":true}"#).is_err());
}

#[test]
fn validate_enforces_width_relationships() {
    assert!(
        Config {
            sidebar_width: 99,
            ..Config::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        Config {
            sidebar_min_width: 41,
            ..Config::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        Config {
            sidebar_min_width: 0,
            ..Config::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        Config {
            min_pane_width: 0,
            ..Config::default()
        }
        .validate()
        .is_err()
    );
}

#[test]
fn load_missing_file_returns_default() {
    let dir = temp_dir("load-missing");
    let path = dir.join("settings.json");
    let config = load_or_default(&path).expect("missing file is not an error");
    assert_eq!(config, Config::default());
}

#[test]
fn load_malformed_file_reports_error() {
    let dir = temp_dir("load-malformed");
    let path = dir.join("settings.json");
    std::fs::write(&path, "{ not json").expect("write");
    assert!(load_or_default(&path).is_err());
}

#[test]
fn save_then_load_round_trip_and_no_temp_left() {
    let dir = temp_dir("save-round-trip");
    let path = dir.join("settings.json");
    let config = Config {
        sidebar_width: 32,
        image_download_dir: "~/Pictures/lx".into(),
        ..Config::default()
    };
    save(&path, &config).expect("save ok");
    let loaded = load_or_default(&path).expect("load ok");
    assert_eq!(loaded, config);
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .expect("read dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp."))
        .collect();
    assert!(leftovers.is_empty(), "temp files cleaned: {leftovers:?}");
}

#[test]
fn save_rejects_invalid_config_before_writing() {
    let dir = temp_dir("save-invalid");
    let path = dir.join("settings.json");
    let config = Config {
        sidebar_min_width: 99,
        ..Config::default()
    };
    assert!(save(&path, &config).is_err());
    assert!(!path.exists(), "invalid config must not be written");
}

#[test]
fn settings_path_shares_user_data_root() {
    // HOME 存在时路径以 `.lx-t` 结尾；不依赖具体 home 值。
    let Ok(path) = settings_path() else {
        return;
    };
    assert!(path.ends_with("settings.json"));
    let root = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str());
    assert!(root == Some(".lx-t") || root == Some(".lx-t-dev"));
}

#[test]
fn paste_config_roundtrip_and_legacy_json_fallback() {
    // 1. 旧版 JSON 缺少 paste 字段时回退默认值（阈值 5，空自定义列表）。
    let legacy = Config::from_json(r#"{"sidebar_width": 26}"#).expect("legacy json");
    assert_eq!(legacy.paste_line_threshold, 5);
    assert!(legacy.paste_custom_items.is_empty());

    // 2. 自定义阈值与菜单项往返序列化一致。
    let config = Config {
        paste_line_threshold: 6,
        paste_custom_items: vec![
            paste::CustomPasteItem {
                name: "sql".into(),
                color: paste::PasteItemColor::Purple,
            },
            paste::CustomPasteItem {
                name: "diff".into(),
                color: paste::PasteItemColor::Orange,
            },
        ],
        ..Config::default()
    };
    let parsed = Config::from_json(&config.to_json()).expect("roundtrip");
    assert_eq!(parsed, config);
    assert_eq!(parsed.paste_config().line_threshold, 6);
    assert_eq!(parsed.paste_config().custom_names(), vec!["sql", "diff"]);

    // 3. 非法阈值与重名被拒绝。
    assert!(Config::from_json(r#"{"paste_line_threshold": 0}"#).is_err());
    assert!(Config::from_json(r#"{"paste_line_threshold": 100}"#).is_err());
    assert!(
        Config::from_json(r#"{"paste_custom_items": [{"name": "code", "color": "cyan"}]}"#)
            .is_err()
    );
    // 4. 跨 worktree 兼容：CustomPasteItem 含未知字段时忽略而非整份配置解析失败。
    let forward_compat = Config::from_json(
        r#"{"paste_custom_items": [{"name": "sql", "color": "purple", "future_flag": true}]}"#,
    )
    .expect("unknown fields on CustomPasteItem must be ignored");
    assert_eq!(forward_compat.paste_custom_items.len(), 1);
    assert_eq!(forward_compat.paste_custom_items[0].name, "sql");
}

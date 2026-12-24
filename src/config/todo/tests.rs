//! Todo 类型配置回归：内置唯一性、加载/保存、校验与前缀匹配。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{
    BUILTIN_TODO_TYPES, CustomTodoType, MAX_CUSTOM_TODO_TYPES, TodoTypeColor, TodoTypesConfig,
    load_todo_config, load_todo_config_or_default, normalize_type_name, parse_todo_config,
    save_todo_config,
};
use crate::config::ConfigError;

/// 隔离临时目录；Drop 时清理。
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lx-todo-config-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("mkdir tempdir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn sample(names: &[(&str, TodoTypeColor)]) -> TodoTypesConfig {
    TodoTypesConfig {
        custom_types: names
            .iter()
            .map(|(name, color)| CustomTodoType {
                name: (*name).to_string(),
                color: *color,
            })
            .collect(),
    }
}

#[test]
fn builtins_are_unique_in_name_and_color() {
    assert_eq!(BUILTIN_TODO_TYPES.len(), 6);
    let names: HashSet<&str> = BUILTIN_TODO_TYPES.iter().map(|entry| entry.name).collect();
    assert_eq!(names.len(), 6, "built-in names must not repeat");
    let colors: HashSet<TodoTypeColor> =
        BUILTIN_TODO_TYPES.iter().map(|entry| entry.color).collect();
    assert_eq!(colors.len(), 6, "built-in colors must not repeat");
    assert_eq!(
        BUILTIN_TODO_TYPES
            .iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>(),
        ["add", "bug", "fix", "refactor", "docs", "chore"]
    );
}

#[test]
fn palette_has_ten_stable_entries() {
    assert_eq!(TodoTypeColor::ALL.len(), 10);
    let mut keys = HashSet::new();
    let mut hexes = HashSet::new();
    let mut ansi = HashSet::new();
    for color in TodoTypeColor::ALL {
        assert!(keys.insert(color.as_str()), "duplicate key");
        assert!(hexes.insert(color.hex()), "duplicate hex");
        assert!(ansi.insert(color.ansi_256()), "duplicate ansi index");
        assert!(color.hex().starts_with('#'));
        assert!(!color.label().is_empty());
        let parsed: TodoTypeColor = color.as_str().parse().expect("stable key roundtrip");
        assert_eq!(parsed, *color);
    }
    assert_eq!(TodoTypeColor::Emerald.ansi_256(), 78);
    assert_eq!(TodoTypeColor::Emerald.hex(), "#4ade80");
}

#[test]
fn unknown_color_is_rejected() {
    let error = parse_todo_config(r#"{"customTypes":[{"name":"perf","color":"neon"}]}"#)
        .expect_err("unknown color");
    assert!(matches!(error, ConfigError::Invalid(_)));
    assert!(error.to_string().contains("neon"));
}

#[test]
fn missing_file_loads_empty_custom_types() {
    let dir = TempDir::new("missing");
    let path = dir.path().join("config").join("todo.json");
    let config = load_todo_config(&path).expect("missing file is default");
    assert!(config.custom_types.is_empty());
    assert_eq!(config.all_types().len(), BUILTIN_TODO_TYPES.len());
    let tolerant = load_todo_config_or_default(&path).expect("tolerant loader");
    assert!(tolerant.custom_types.is_empty());
}

#[test]
fn save_and_reload_preserve_names_and_colors() {
    let dir = TempDir::new("roundtrip");
    let path = dir.path().join("config").join("todo.json");
    let config = sample(&[
        ("perf", TodoTypeColor::Yellow),
        ("release", TodoTypeColor::Lime),
    ]);
    save_todo_config(&path, &config).expect("save");

    let text = std::fs::read_to_string(&path).expect("read saved config");
    assert!(text.contains("\"customTypes\""), "camelCase schema: {text}");
    assert!(text.contains("\"color\": \"yellow\""), "{text}");

    let loaded = load_todo_config(&path).expect("reload");
    assert_eq!(loaded, config);
}

#[test]
fn parse_normalizes_trimmed_lowercase_names() {
    let config = parse_todo_config(r#"{"customTypes":[{"name":"  PERF_2 ","color":"lime"}]}"#)
        .expect("normalized");
    assert_eq!(config.custom_types[0].name, "perf_2");
    assert_eq!(config.custom_types[0].color, TodoTypeColor::Lime);
    assert_eq!(normalize_type_name("  Bug-Fix_1  ").unwrap(), "bug-fix_1");
}

#[test]
fn validation_rejects_empty_and_malformed_names() {
    for name in [
        "",
        "   ",
        "-perf",
        "_perf",
        "1perf",
        "perf type",
        "perf!",
        "perf.add",
        "perf:add",
        "性能",
        "perf/type",
    ] {
        let config = sample(&[(name, TodoTypeColor::Red)]);
        assert!(config.validate().is_err(), "name {name:?} must be rejected");
    }
    let long = "a".repeat(25);
    assert!(
        sample(&[(long.as_str(), TodoTypeColor::Red)])
            .validate()
            .is_err()
    );
    let max = "a".repeat(24);
    assert!(
        sample(&[(max.as_str(), TodoTypeColor::Red)])
            .validate()
            .is_ok()
    );
}

#[test]
fn validation_rejects_builtin_collisions_and_duplicates() {
    for name in ["add", "BUG", "Fix", " refactor "] {
        let config = sample(&[(name, TodoTypeColor::Pink)]);
        let error = config.validate().expect_err("builtin collision");
        assert!(error.to_string().contains("reserved"), "{error}");
    }
    let duplicate = sample(&[("perf", TodoTypeColor::Blue), ("PERF", TodoTypeColor::Lime)]);
    let error = duplicate.validate().expect_err("duplicate");
    assert!(error.to_string().contains("duplicate"), "{error}");
}

#[test]
fn validation_rejects_excessive_custom_types() {
    let names = (0..=MAX_CUSTOM_TODO_TYPES)
        .map(|index| format!("type{index}"))
        .collect::<Vec<_>>();
    let entries = names
        .iter()
        .map(|name| (name.as_str(), TodoTypeColor::Teal))
        .collect::<Vec<_>>();
    assert!(sample(&entries).validate().is_err());
    assert!(sample(&entries[..MAX_CUSTOM_TODO_TYPES]).validate().is_ok());
}

#[test]
fn unknown_fields_and_missing_custom_types_are_ignored() {
    let config = parse_todo_config(
        r#"{"customTypes":[{"name":"perf","color":"yellow","note":"ignored"}],"extra":1}"#,
    )
    .expect("unknown fields ignored");
    assert_eq!(config.custom_types.len(), 1);
    let empty = parse_todo_config("{}").expect("missing customTypes defaults empty");
    assert!(empty.custom_types.is_empty());
}

#[test]
fn match_prefix_accepts_builtin_and_custom_at_line_start() {
    let config = sample(&[("perf", TodoTypeColor::Yellow)]);

    let (entry, len) = config.match_prefix("add: task").expect("builtin prefix");
    assert_eq!((entry.name.as_str(), entry.builtin, len), ("add", true, 4));

    let (entry, len) = config
        .match_prefix("BUG: crash")
        .expect("case-insensitive prefix");
    assert_eq!((entry.name.as_str(), len), ("bug", 4));

    let (entry, len) = config.match_prefix("perf: speed").expect("custom prefix");
    assert_eq!(
        (entry.name.as_str(), entry.color, entry.builtin, len),
        ("perf", TodoTypeColor::Yellow, false, 5)
    );

    let (_, len) = config.match_prefix("refactor: split").expect("long prefix");
    assert_eq!(len, "refactor:".len());
}

#[test]
fn match_prefix_rejects_mid_string_unknown_and_missing_colon() {
    let config = sample(&[("perf", TodoTypeColor::Yellow)]);
    for text in ["not add: x", "foo: bar", "add task", "add", "", "xadd: y"] {
        assert!(
            config.match_prefix(text).is_none(),
            "{text:?} must not match"
        );
    }
}

#[test]
fn filter_types_ranks_prefix_matches_before_substrings() {
    let config = sample(&[
        ("perf", TodoTypeColor::Yellow),
        ("super", TodoTypeColor::Pink),
    ]);
    let names = config
        .filter_types("pe")
        .into_iter()
        .map(|entry| entry.name)
        .collect::<Vec<_>>();
    assert_eq!(names, ["perf", "super"]);

    let names = config
        .filter_types("AD")
        .into_iter()
        .map(|entry| entry.name)
        .collect::<Vec<_>>();
    assert_eq!(names, ["add"]);

    assert_eq!(
        config.filter_types("   ").len(),
        BUILTIN_TODO_TYPES.len() + 2
    );
    assert!(config.filter_types("zzz").is_empty());
}

#[test]
fn filter_types_supports_fuzzy_subsequence_and_layered_ranking() {
    let config = sample(&[
        ("analyze", TodoTypeColor::Blue),
        ("any", TodoTypeColor::Lime),
        ("anything", TodoTypeColor::Teal),
        ("company", TodoTypeColor::Pink),
    ]);
    let names = config
        .filter_types("any")
        .into_iter()
        .map(|entry| entry.name)
        .collect::<Vec<_>>();
    assert_eq!(names, ["any", "anything", "company", "analyze"]);

    let only_analyze = sample(&[("analyze", TodoTypeColor::Blue)]);
    let names = only_analyze
        .filter_types("ANY")
        .into_iter()
        .map(|entry| entry.name)
        .collect::<Vec<_>>();
    assert_eq!(names, ["analyze"]);

    let names = only_analyze
        .filter_types("rfc")
        .into_iter()
        .map(|entry| entry.name)
        .collect::<Vec<_>>();
    assert_eq!(names, ["refactor"]);
}

#[test]
fn all_types_orders_builtins_before_custom() {
    let config = sample(&[
        ("perf", TodoTypeColor::Yellow),
        ("release", TodoTypeColor::Lime),
    ]);
    let entries = config.all_types();
    let names = entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "add", "bug", "fix", "refactor", "docs", "chore", "perf", "release"
        ]
    );
    assert!(entries[..6].iter().all(|entry| entry.builtin));
    assert!(entries[6..].iter().all(|entry| !entry.builtin));
}

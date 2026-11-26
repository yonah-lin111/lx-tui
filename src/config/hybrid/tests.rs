use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    dir: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "lx-hybrid-cfg-{}-{label}-{seq}",
            std::process::id()
        ));
        Self { dir }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("hybrid.json")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn missing_file_returns_empty_defaults() {
    let temp = TempDir::new("missing");
    let loaded = load_hybrid_from(&temp.file()).expect("missing file defaults");
    assert!(loaded.default_models.is_empty());
    assert_eq!(loaded.default_model("opencode"), None);
}

#[test]
fn set_default_model_persists_normalizes_and_overwrites() {
    let temp = TempDir::new("roundtrip");
    let path = temp.file();
    let saved =
        set_default_model_in(&path, "OpenCode", "  provider/gpt-5  ").expect("save first model");
    assert_eq!(saved.default_model("opencode"), Some("provider/gpt-5"));

    let reloaded = load_hybrid_from(&path).expect("reload");
    assert_eq!(reloaded.default_model("OPENCODE"), Some("provider/gpt-5"));

    let updated =
        set_default_model_in(&path, "opencode", "google/gemini-4").expect("overwrite model");
    assert_eq!(updated.default_model("opencode"), Some("google/gemini-4"));

    let reloaded2 = load_hybrid_from(&path).expect("reload2");
    assert_eq!(reloaded2.default_model("opencode"), Some("google/gemini-4"));
}

#[test]
fn blank_or_control_model_is_rejected() {
    let temp = TempDir::new("invalid");
    let path = temp.file();
    assert!(set_default_model_in(&path, "opencode", "   ").is_err());
    assert!(set_default_model_in(&path, "   ", "provider/model").is_err());
    assert!(set_default_model_in(&path, "opencode", "bad\nmodel").is_err());
}

#[test]
fn corrupted_json_is_not_overwritten_on_set_default_model() {
    let temp = TempDir::new("corrupt");
    std::fs::create_dir_all(&temp.dir).expect("create dir");
    let path = temp.file();
    let corrupted = "{ invalid json, \"defaultModels\": ";
    std::fs::write(&path, corrupted).expect("write corrupt");

    let err = set_default_model_in(&path, "opencode", "openai/gpt-5")
        .expect_err("corrupted hybrid.json must fail without overwriting");
    assert!(matches!(err, ConfigError::Invalid(_)));

    let after = std::fs::read_to_string(&path).expect("read back");
    assert_eq!(after, corrupted);
}

#[test]
fn load_rejects_control_characters_in_provider_or_model() {
    let temp = TempDir::new("load-control");
    std::fs::create_dir_all(&temp.dir).expect("create dir");
    let path = temp.file();

    std::fs::write(&path, r#"{"defaultModels":{"opencode":"bad\nmodel"}}"#)
        .expect("write control model");
    assert!(matches!(
        load_hybrid_from(&path),
        Err(ConfigError::Invalid(_))
    ));

    std::fs::write(&path, r#"{"defaultModels":{"bad\u0007id":"ok/model"}}"#)
        .expect("write control provider");
    assert!(matches!(
        load_hybrid_from(&path),
        Err(ConfigError::Invalid(_))
    ));
}

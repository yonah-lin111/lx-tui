//! 外部 ACP Agent 模型列表与默认模型的只读探测（无需启动 ACP 会话）。
//!
//! - 对 `opencode`：读取项目级与用户级 `opencode.json` / `opencode.jsonc` 中的顶层 `"model"`，
//!   并在后台执行 `<binary> models` 获取可用模型列表；绝不修改任何外部配置文件。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

use super::AcpModelOption;

/// 外部 CLI 模型探测子进程超时（毫秒）。
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// 单个外部 provider 的探测结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalProviderProbe {
    pub provider: String,
    pub detected_default_model: Option<String>,
    pub available_models: Vec<AcpModelOption>,
    pub model_variants: BTreeMap<String, Vec<String>>,
}

/// 同步只读探测指定 provider 的自身配置/状态默认模型（不启动子进程）。
pub fn detect_provider_default_model(provider: &str, cwd: Option<&Path>) -> Option<String> {
    if provider.eq_ignore_ascii_case("opencode") {
        detect_opencode_default_model(cwd)
    } else {
        None
    }
}

/// 同步只读探测指定 provider 各模型配置的思考等级列表（不启动子进程）。
pub fn detect_provider_model_variants(
    provider: &str,
    cwd: Option<&Path>,
) -> BTreeMap<String, Vec<String>> {
    if provider.eq_ignore_ascii_case("opencode") {
        detect_opencode_model_variants(cwd)
    } else {
        BTreeMap::new()
    }
}

/// 只读探测 OpenCode 默认模型：
/// 1. 项目级与用户级 `opencode.json[c]` 的顶层 `model` 或 `agents[default_agent].model`；
/// 2. OpenCode 状态文件 `$XDG_STATE_HOME/opencode/model.json` / `~/.local/state/opencode/model.json` 的 `recent[0]`（含非 `default` 的 `variant`）。
pub fn detect_opencode_default_model(cwd: Option<&Path>) -> Option<String> {
    for path in opencode_config_candidates(cwd) {
        if let Some(model) = read_opencode_model_from_file(&path) {
            return Some(model);
        }
    }
    for path in opencode_state_model_candidates() {
        if let Some(model) = read_opencode_recent_model_from_file(&path) {
            return Some(model);
        }
    }
    None
}

/// 只读解析 `opencode.json[c]` 中所有 `provider.<p>.models.<m>.variants`（项目级覆盖用户级）。
pub fn detect_opencode_model_variants(cwd: Option<&Path>) -> BTreeMap<String, Vec<String>> {
    let mut merged = BTreeMap::new();
    // 逆序遍历：先加载低优先级（用户级），再由高优先级（项目级）覆盖同名模型。
    for path in opencode_config_candidates(cwd).into_iter().rev() {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (model_id, variants) in parse_opencode_model_variants_jsonc(&raw) {
            merged.insert(model_id, variants);
        }
    }
    merged
}

fn opencode_config_candidates(cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = cwd {
        candidates.push(dir.join("opencode.jsonc"));
        candidates.push(dir.join("opencode.json"));
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        let base = PathBuf::from(xdg).join("opencode");
        candidates.push(base.join("opencode.jsonc"));
        candidates.push(base.join("opencode.json"));
    }
    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        let base = PathBuf::from(home).join(".config").join("opencode");
        candidates.push(base.join("opencode.jsonc"));
        candidates.push(base.join("opencode.json"));
    }
    candidates
}

fn opencode_state_model_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
        candidates.push(PathBuf::from(xdg).join("opencode").join("model.json"));
    }
    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        candidates.push(
            PathBuf::from(home)
                .join(".local")
                .join("state")
                .join("opencode")
                .join("model.json"),
        );
    }
    candidates
}

/// 从单个 OpenCode JSON/JSONC 配置文件读取默认模型。
pub fn read_opencode_model_from_file(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    parse_opencode_default_model_jsonc(&raw)
}

/// 从 OpenCode 状态文件 `model.json` 读取 `recent[0]` 作为默认模型（附带非 `default` 的思考等级）。
pub fn read_opencode_recent_model_from_file(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    parse_opencode_state_model_json(&raw)
}

/// 解析 `~/.local/state/opencode/model.json` 中的 `recent[0]` 与对应 `variant`。
pub fn parse_opencode_state_model_json(raw: &str) -> Option<String> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let first = value.get("recent")?.as_array()?.first()?;
    let provider_id = first
        .get("providerID")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let model_id = first
        .get("modelID")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let base = format!("{provider_id}/{model_id}");
    let variant = value
        .get("variant")
        .and_then(Value::as_object)
        .and_then(|map| map.get(&base))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default"));
    Some(match variant {
        Some(v) => format!("{base}#{v}"),
        None => base,
    })
}

/// 从 JSON/JSONC 文本中解析顶层 `"model"` 或 `agents[default_agent].model`。
pub fn parse_opencode_default_model_jsonc(raw: &str) -> Option<String> {
    let cleaned = strip_jsonc(raw);
    let value: Value = serde_json::from_str(&cleaned).ok()?;
    if let Some(model) = value
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        return Some(model.to_string());
    }
    let default_agent = value
        .get("default_agent")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("build");
    value
        .get("agents")
        .and_then(Value::as_object)
        .and_then(|agents| agents.get(default_agent))
        .and_then(|agent| agent.get("model"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// 从 `opencode.json[c]` 解析 `provider.<p>.models.<m>.variants` 映射表。
pub fn parse_opencode_model_variants_jsonc(raw: &str) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    let cleaned = strip_jsonc(raw);
    let Ok(value) = serde_json::from_str::<Value>(&cleaned) else {
        return out;
    };
    let Some(providers) = value.get("provider").and_then(Value::as_object) else {
        return out;
    };
    for (provider_id, provider_val) in providers {
        let Some(models) = provider_val.get("models").and_then(Value::as_object) else {
            continue;
        };
        for (model_id, model_val) in models {
            let Some(variants_obj) = model_val.get("variants").and_then(Value::as_object) else {
                continue;
            };
            let mut variants: Vec<String> = variants_obj
                .keys()
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
                .collect();
            if variants.is_empty() {
                continue;
            }
            sort_reasoning_variants(&mut variants);
            out.insert(format!("{provider_id}/{model_id}"), variants);
        }
    }
    out
}

/// 按常规思考等级由低到高排序（`minimal` < `low` < `medium` < `high` < `xhigh` < `max`，其余按字典序）。
fn sort_reasoning_variants(variants: &mut [String]) {
    fn rank(name: &str) -> (u8, String) {
        let lower = name.to_ascii_lowercase();
        let order = match lower.as_str() {
            "none" | "off" => 0,
            "minimal" => 1,
            "low" => 2,
            "medium" => 3,
            "high" => 4,
            "xhigh" => 5,
            "max" => 6,
            _ => 7,
        };
        (order, lower)
    }
    variants.sort_by_key(|v| rank(v));
}

/// 剥离 JSONC 的 `//` 行注释、`/* */` 块注释与对象/数组尾随逗号（安全保留字符串字面量内容）。
pub fn strip_jsonc(input: &str) -> String {
    let no_comments = strip_jsonc_comments(input);
    strip_trailing_commas(&no_comments)
}

fn strip_jsonc_comments(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < len {
        let b = bytes[i];
        if in_string {
            if let Some(ch) = input[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
            } else {
                break;
            }
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            if i + 1 < len {
                i += 2;
            } else {
                i = len;
            }
            continue;
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn strip_trailing_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < len {
        let b = bytes[i];
        if in_string {
            if let Some(ch) = input[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
            } else {
                break;
            }
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b == b',' {
            let mut lookahead = i + 1;
            while lookahead < len && bytes[lookahead].is_ascii_whitespace() {
                lookahead += 1;
            }
            if lookahead < len && matches!(bytes[lookahead], b'}' | b']') {
                i += 1;
                continue;
            }
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// 解析 `opencode models` 标准输出为去重后的模型选项列表。
pub fn parse_opencode_models_output(stdout: &str) -> Vec<AcpModelOption> {
    let mut out = Vec::new();
    for raw_line in stdout.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.contains(char::is_whitespace)
            || !trimmed.contains('/')
        {
            continue;
        }
        if out
            .iter()
            .any(|existing: &AcpModelOption| existing.value == trimmed)
        {
            continue;
        }
        out.push(AcpModelOption {
            value: trimmed.to_string(),
            name: trimmed.to_string(),
            description: None,
        });
    }
    out
}

/// 解析 `opencode api GET /api/model` 的 JSON 输出，同时提取可用模型列表与各模型的思考等级列表。
pub fn parse_opencode_api_models_json(
    stdout: &str,
) -> (Vec<AcpModelOption>, BTreeMap<String, Vec<String>>) {
    let mut models = Vec::new();
    let mut variants_map = BTreeMap::new();
    let Ok(root) = serde_json::from_str::<Value>(stdout) else {
        return (models, variants_map);
    };
    let Some(items) = root
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| root.as_array())
    else {
        return (models, variants_map);
    };
    for item in items {
        let Some(provider_id) = item
            .get("providerID")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(model_id) = item
            .get("id")
            .or_else(|| item.get("modelID"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let full_id = format!("{provider_id}/{model_id}");
        if !models
            .iter()
            .any(|existing: &AcpModelOption| existing.value == full_id)
        {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| full_id.clone(), str::to_string);
            models.push(AcpModelOption {
                value: full_id.clone(),
                name,
                description: None,
            });
        }
        let mut variants = Vec::new();
        if let Some(arr) = item.get("variants").and_then(Value::as_array) {
            for entry in arr {
                if let Some(id) = entry
                    .get("id")
                    .and_then(Value::as_str)
                    .or_else(|| entry.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && !variants.iter().any(|v: &String| v.eq_ignore_ascii_case(id))
                {
                    variants.push(id.to_string());
                }
            }
        } else if let Some(obj) = item.get("variants").and_then(Value::as_object) {
            for key in obj.keys() {
                let id = key.trim();
                if !id.is_empty() && !variants.iter().any(|v: &String| v.eq_ignore_ascii_case(id)) {
                    variants.push(id.to_string());
                }
            }
        }
        if !variants.is_empty() {
            sort_reasoning_variants(&mut variants);
            variants_map.insert(full_id, variants);
        }
    }
    models.sort_by(|a, b| a.value.cmp(&b.value));
    (models, variants_map)
}

/// 异步探测外部 provider 的模型列表、默认模型与思考等级配置（带超时，绝不阻塞事件循环）。
pub async fn probe_provider_models_async(
    provider: String,
    binary_path: PathBuf,
    cwd: Option<PathBuf>,
) -> ExternalProviderProbe {
    let detected_default_model = detect_provider_default_model(&provider, cwd.as_deref());
    let mut model_variants = detect_provider_model_variants(&provider, cwd.as_deref());
    let mut available_models = if provider.eq_ignore_ascii_case("opencode") {
        let (api_models, api_variants) =
            run_opencode_api_models(&binary_path, cwd.as_deref()).await;
        for (model_id, variants) in api_variants {
            model_variants.entry(model_id).or_insert(variants);
        }
        if !api_models.is_empty() {
            api_models
        } else {
            run_opencode_models_cli(&binary_path, cwd.as_deref()).await
        }
    } else {
        Vec::new()
    };
    if let Some(default_model) = detected_default_model.as_deref() {
        let base_model = default_model
            .split_once('#')
            .map_or(default_model, |(base, _)| base);
        if !available_models
            .iter()
            .any(|option| option.value == base_model || option.value == default_model)
        {
            available_models.insert(
                0,
                AcpModelOption {
                    value: base_model.to_string(),
                    name: base_model.to_string(),
                    description: Some("default".to_string()),
                },
            );
        }
    }
    ExternalProviderProbe {
        provider,
        detected_default_model,
        available_models,
        model_variants,
    }
}

async fn run_opencode_api_models(
    binary_path: &Path,
    cwd: Option<&Path>,
) -> (Vec<AcpModelOption>, BTreeMap<String, Vec<String>>) {
    let mut command = tokio::process::Command::new(binary_path);
    command
        .args(["api", "GET", "/api/model"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let Ok(output) = tokio::time::timeout(PROBE_TIMEOUT, command.output()).await else {
        tracing::warn!(target: "lx::hybrid", "opencode api GET /api/model probe timed out");
        return (Vec::new(), BTreeMap::new());
    };
    let Ok(output) = output else {
        return (Vec::new(), BTreeMap::new());
    };
    if !output.status.success() {
        return (Vec::new(), BTreeMap::new());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_opencode_api_models_json(&stdout)
}

async fn run_opencode_models_cli(binary_path: &Path, cwd: Option<&Path>) -> Vec<AcpModelOption> {
    let mut command = tokio::process::Command::new(binary_path);
    command
        .arg("models")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let Ok(output) = tokio::time::timeout(PROBE_TIMEOUT, command.output()).await else {
        tracing::warn!(target: "lx::hybrid", "opencode models probe timed out");
        return Vec::new();
    };
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_opencode_models_output(&stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_jsonc_handles_comments_urls_and_trailing_commas() {
        let raw = r#"{
            // "model": "commented/model",
            "baseUrl": "https://api.example.com/v1", /* inline block */
            "model": "opencode-go/deepseek-v4.1-flash#medium",
            "nested": [
                "a",
                "b",
            ],
        }"#;
        let model = parse_opencode_default_model_jsonc(raw);
        assert_eq!(
            model.as_deref(),
            Some("opencode-go/deepseek-v4.1-flash#medium")
        );
    }

    #[test]
    fn parse_opencode_models_output_dedupes_and_filters_noise() {
        let stdout = "\n# header\nopenai/gpt-5\nanthropic/claude-sonnet-4\nopenai/gpt-5\nnot a model line\n9router/gemini/gemini-4-argon\n";
        let options = parse_opencode_models_output(stdout);
        let values: Vec<&str> = options.iter().map(|opt| opt.value.as_str()).collect();
        assert_eq!(
            values,
            vec![
                "openai/gpt-5",
                "anthropic/claude-sonnet-4",
                "9router/gemini/gemini-4-argon",
            ]
        );
    }

    #[test]
    fn parse_opencode_state_model_json_reads_recent_and_non_default_variant() {
        let raw = r#"{
            "recent": [
                {"providerID": "google", "modelID": "gemini-4-neon"},
                {"providerID": "openai", "modelID": "gpt-5"}
            ],
            "variant": {
                "google/gemini-4-neon": "medium"
            }
        }"#;
        assert_eq!(
            parse_opencode_state_model_json(raw).as_deref(),
            Some("google/gemini-4-neon#medium")
        );

        let default_variant = r#"{
            "recent": [{"providerID": "openai", "modelID": "gpt-5"}],
            "variant": {"openai/gpt-5": "default"}
        }"#;
        assert_eq!(
            parse_opencode_state_model_json(default_variant).as_deref(),
            Some("openai/gpt-5")
        );
    }

    #[test]
    fn parse_opencode_model_variants_jsonc_extracts_and_sorts_reasoning_levels() {
        let raw = r#"{
            // provider config
            "provider": {
                "9router": {
                    "models": {
                        "beyondpower/ds": {
                            "variants": {
                                "max": {"reasoningEffort": "max"},
                                "low": {"reasoningEffort": "low"},
                                "high": {"reasoningEffort": "high"},
                                "medium": {"reasoningEffort": "medium"},
                            }
                        }
                    }
                }
            }
        }"#;
        let map = parse_opencode_model_variants_jsonc(raw);
        assert_eq!(
            map.get("9router/beyondpower/ds"),
            Some(&vec![
                "low".to_string(),
                "medium".to_string(),
                "high".to_string(),
                "max".to_string(),
            ])
        );
    }

    #[test]
    fn parse_opencode_api_models_json_extracts_builtin_models_and_variants() {
        let raw = r#"{
            "data": [
                {
                    "providerID": "google",
                    "id": "gemini-4-neon",
                    "name": "Gemini 4 Neon",
                    "variants": [
                        {"id": "xhigh", "settings": {}},
                        {"id": "low", "settings": {}},
                        {"id": "high", "settings": {}},
                        {"id": "medium", "settings": {}}
                    ]
                },
                {
                    "providerID": "opencode-go",
                    "id": "hungerg-free",
                    "name": "HungerG Free",
                    "variants": []
                }
            ]
        }"#;
        let (models, variants) = parse_opencode_api_models_json(raw);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].value, "google/gemini-4-neon");
        assert_eq!(models[0].name, "Gemini 4 Neon");
        assert_eq!(
            variants.get("google/gemini-4-neon"),
            Some(&vec![
                "low".to_string(),
                "medium".to_string(),
                "high".to_string(),
                "xhigh".to_string(),
            ])
        );
        assert!(!variants.contains_key("opencode-go/hungerg-free"));
    }
}

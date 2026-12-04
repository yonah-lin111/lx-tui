//! Claude Code / Codex 的本地配置模型解析与轻量 ACP 会话模型探测。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc;

use super::super::{AcpClient, AcpModelOption, find_spec};
use super::{
    detect_codex_default_model, parse_toml_string_literal, strip_toml_comment_outside_quotes,
};

/// 后台 ACP `session/new` 模型探测超时（`claude-agent-acp` 冷启动约需 7–8s）。
const ACP_PROBE_TIMEOUT: Duration = Duration::from_secs(18);

const CLAUDE_EFFORT_VARIANTS: &[&str] = &["default", "low", "medium", "high", "xhigh", "max"];

/// Claude Code 配置文件路径（`$CLAUDE_CONFIG_DIR/settings.json` 或 `~/.claude/settings.json`）。
pub(super) fn claude_settings_path() -> Option<PathBuf> {
    let base = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::app::state::home_dir().map(|home| home.join(".claude")))?;
    Some(base.join("settings.json"))
}

/// 同步探测 Claude Code 的默认模型、可用模型列表与思考等级（零子进程）。
pub(super) fn detect_claude_models_sync() -> (
    Option<String>,
    Vec<AcpModelOption>,
    BTreeMap<String, Vec<String>>,
) {
    if let Some(path) = claude_settings_path()
        && let Ok(raw) = std::fs::read_to_string(path)
    {
        return parse_claude_settings_models(&raw);
    }
    default_claude_models(None, BTreeMap::new())
}

/// 解析 Claude `settings.json` 中的模型覆盖、`env` 别名映射与 `modelSettings`。
pub(crate) fn parse_claude_settings_models(
    raw: &str,
) -> (
    Option<String>,
    Vec<AcpModelOption>,
    BTreeMap<String, Vec<String>>,
) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return default_claude_models(None, BTreeMap::new());
    };
    let top_model = val
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let env = val.get("env").and_then(Value::as_object);
    let env_str = |key: &str| -> Option<String> {
        env.and_then(|map| map.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let explicit_env_model = env_str("ANTHROPIC_MODEL");
    let opus_desc = env_str("ANTHROPIC_DEFAULT_OPUS_MODEL");
    let sonnet_desc = env_str("ANTHROPIC_DEFAULT_SONNET_MODEL");
    let haiku_desc = env_str("ANTHROPIC_DEFAULT_HAIKU_MODEL");
    let fable_desc = env_str("ANTHROPIC_DEFAULT_FABLE_MODEL");
    let subagent_model = env_str("CLAUDE_CODE_SUBAGENT_MODEL");

    let mut extra: Vec<AcpModelOption> = Vec::new();
    let mut push_extra = |id: String, desc: Option<String>| {
        if !extra.iter().any(|m| m.value == id) {
            extra.push(AcpModelOption {
                value: id.clone(),
                name: id,
                description: desc,
            });
        }
    };
    if let Some(m) = explicit_env_model.clone() {
        push_extra(m, Some("ANTHROPIC_MODEL".to_string()));
    }
    if let Some(m) = top_model.clone() {
        push_extra(m, Some("configured model".to_string()));
    }
    if let Some(m) = subagent_model {
        push_extra(m, Some("subagent default".to_string()));
    }
    if let Some(ms) = val.get("modelSettings").and_then(Value::as_object) {
        for key in ms.keys() {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                push_extra(trimmed.to_string(), None);
            }
        }
    }

    let mut aliases = BTreeMap::new();
    if let Some(d) = opus_desc {
        aliases.insert("opus".to_string(), d);
    }
    if let Some(d) = fable_desc {
        aliases.insert("fable".to_string(), d);
    }
    if let Some(d) = sonnet_desc {
        aliases.insert("sonnet".to_string(), d);
    }
    if let Some(d) = haiku_desc {
        aliases.insert("haiku".to_string(), d);
    }

    let (default_opt, mut options, variants) =
        default_claude_models(top_model.or(explicit_env_model), aliases);
    for item in extra {
        if !options.iter().any(|existing| existing.value == item.value) {
            options.push(item);
        }
    }
    (default_opt, options, variants)
}

fn default_claude_models(
    default_model: Option<String>,
    aliases: BTreeMap<String, String>,
) -> (
    Option<String>,
    Vec<AcpModelOption>,
    BTreeMap<String, Vec<String>>,
) {
    let mut options = vec![
        AcpModelOption {
            value: "default".to_string(),
            name: "Default (recommended)".to_string(),
            description: aliases
                .get("opus")
                .cloned()
                .or_else(|| Some("Claude Code default".to_string())),
        },
        AcpModelOption {
            value: "opus".to_string(),
            name: "Opus".to_string(),
            description: aliases.get("opus").cloned(),
        },
    ];
    if let Some(fable) = aliases.get("fable") {
        options.push(AcpModelOption {
            value: "fable".to_string(),
            name: "Fable".to_string(),
            description: Some(fable.clone()),
        });
    }
    options.push(AcpModelOption {
        value: "sonnet".to_string(),
        name: "Sonnet".to_string(),
        description: aliases.get("sonnet").cloned(),
    });
    options.push(AcpModelOption {
        value: "haiku".to_string(),
        name: "Haiku".to_string(),
        description: aliases.get("haiku").cloned(),
    });

    let variants = claude_variants_for(&options);
    (default_model, options, variants)
}

pub(super) fn claude_variants_for(options: &[AcpModelOption]) -> BTreeMap<String, Vec<String>> {
    let effort_list: Vec<String> = CLAUDE_EFFORT_VARIANTS
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let mut map = BTreeMap::new();
    for opt in options {
        map.insert(opt.value.clone(), effort_list.clone());
    }
    map
}

/// 同步探测 Codex 本地可用模型（从 `config.toml` 的 `model` 与可选 `model_catalog_json` 读取）。
pub(super) fn detect_codex_models_sync() -> Vec<AcpModelOption> {
    let mut out = Vec::new();
    if let Some(default_model) = detect_codex_default_model() {
        let base = default_model
            .split_once('#')
            .map_or(default_model.as_str(), |(b, _)| b);
        out.push(AcpModelOption {
            value: base.to_string(),
            name: base.to_string(),
            description: Some("default".to_string()),
        });
    }
    let Some(base_dir) = std::env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::app::state::home_dir().map(|home| home.join(".codex")))
    else {
        return out;
    };
    let Ok(raw_cfg) = std::fs::read_to_string(base_dir.join("config.toml")) else {
        return out;
    };
    let Some(catalog_rel) = parse_codex_catalog_path(&raw_cfg) else {
        return out;
    };
    let catalog_path = if let Some(stripped) = catalog_rel.strip_prefix("~/") {
        crate::app::state::home_dir()
            .map(|h| h.join(stripped))
            .unwrap_or_else(|| PathBuf::from(&catalog_rel))
    } else {
        PathBuf::from(&catalog_rel)
    };
    let Ok(raw_cat) = std::fs::read_to_string(catalog_path) else {
        return out;
    };
    for opt in parse_codex_catalog_json(&raw_cat) {
        if !out.iter().any(|existing| existing.value == opt.value) {
            out.push(opt);
        }
    }
    out
}

fn parse_codex_catalog_path(raw: &str) -> Option<String> {
    for line in raw.lines() {
        let stripped = strip_toml_comment_outside_quotes(line).trim();
        if stripped.is_empty() {
            continue;
        }
        if stripped.starts_with('[') {
            break;
        }
        let Some((key, val)) = stripped.split_once('=') else {
            continue;
        };
        if key.trim() == "model_catalog_json" {
            return parse_toml_string_literal(val.trim()).filter(|s| !s.is_empty());
        }
    }
    None
}

pub(crate) fn parse_codex_catalog_json(raw: &str) -> Vec<AcpModelOption> {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(models) = val.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in models {
        let Some(id) = item
            .get("slug")
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let name = item
            .get("display_name")
            .or_else(|| item.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        let desc = item
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if !out
            .iter()
            .any(|existing: &AcpModelOption| existing.value == id)
        {
            out.push(AcpModelOption {
                value: id.to_string(),
                name: name.to_string(),
                description: desc,
            });
        }
    }
    out
}

/// 后台启动短生命周期 ACP 会话获取 `session/new` 返回的真实可用模型列表，随后异步干净关闭。
pub(super) async fn probe_acp_session_models(
    provider: &str,
    binary_path: &Path,
    cwd: Option<&Path>,
) -> Option<(Option<String>, Vec<AcpModelOption>)> {
    let spec = find_spec(provider)?;
    let probe_cwd = cwd
        .filter(|p| p.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);

    let probe_fut = async {
        let (tx, _rx) = mpsc::unbounded_channel();
        let client = AcpClient::spawn(binary_path, spec.acp_args, &probe_cwd, tx)
            .await
            .ok()?;
        let res = client.session_new_with_config(&probe_cwd).await;
        Some((client, res))
    };

    let (client, res) = tokio::time::timeout(ACP_PROBE_TIMEOUT, probe_fut)
        .await
        .ok()
        .flatten()?;

    match res {
        Ok((sid, config)) => {
            let parsed = config.map(|c| (c.current, c.options));
            tokio::spawn(async move {
                client.shutdown(Some(&sid)).await;
            });
            parsed
        }
        Err(_) => {
            tokio::spawn(async move {
                client.shutdown(None).await;
            });
            None
        }
    }
}

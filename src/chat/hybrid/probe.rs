//! 外部 ACP Agent 模型列表与默认模型的只读探测（无需启动 ACP 会话）。
//!
//! - 对 `opencode`：读取项目级与用户级 `opencode.json` / `opencode.jsonc` 中的顶层 `"model"`，
//!   并在后台执行 `<binary> models` 获取可用模型列表；绝不修改任何外部配置文件。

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
}

/// 同步只读探测指定 provider 的自身配置文件默认模型（不启动子进程）。
pub fn detect_provider_default_model(provider: &str, cwd: Option<&Path>) -> Option<String> {
    if provider.eq_ignore_ascii_case("opencode") {
        detect_opencode_default_model(cwd)
    } else {
        None
    }
}

/// 只读探测 OpenCode 配置文件中的默认模型（项目级优先，其次用户级 `~/.config/opencode/`）。
pub fn detect_opencode_default_model(cwd: Option<&Path>) -> Option<String> {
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
    for path in candidates {
        if let Some(model) = read_opencode_model_from_file(&path) {
            return Some(model);
        }
    }
    None
}

/// 从单个 OpenCode JSON/JSONC 配置文件读取顶层 `"model"` 字段。
pub fn read_opencode_model_from_file(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    parse_opencode_default_model_jsonc(&raw)
}

/// 从 JSON/JSONC 文本中解析顶层 `"model"` 字符串。
pub fn parse_opencode_default_model_jsonc(raw: &str) -> Option<String> {
    let cleaned = strip_jsonc(raw);
    let value: Value = serde_json::from_str(&cleaned).ok()?;
    value
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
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

/// 异步探测外部 provider 的模型列表与默认模型（带超时，绝不阻塞事件循环）。
pub async fn probe_provider_models_async(
    provider: String,
    binary_path: PathBuf,
    cwd: Option<PathBuf>,
) -> ExternalProviderProbe {
    let detected_default_model = detect_provider_default_model(&provider, cwd.as_deref());
    let mut available_models = if provider.eq_ignore_ascii_case("opencode") {
        run_opencode_models_cli(&binary_path, cwd.as_deref()).await
    } else {
        Vec::new()
    };
    if let Some(default_model) = detected_default_model.as_deref()
        && !available_models
            .iter()
            .any(|option| option.value == default_model)
    {
        available_models.insert(
            0,
            AcpModelOption {
                value: default_model.to_string(),
                name: default_model.to_string(),
                description: Some("default".to_string()),
            },
        );
    }
    ExternalProviderProbe {
        provider,
        detected_default_model,
        available_models,
    }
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
}

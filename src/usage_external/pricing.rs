//! 外部 Agent 模型规范化、别名回退与成本计算（严格对齐 `cc-switch` 计费规则）。
//!
//! 所有单价单位均为 **USD / 1M tokens**：`(input, output, cache_read, cache_write)`。
//! - Claude Code：fresh input 口径，支持 `ephemeral_1h_input_tokens` 的 1.6x 缓存写入倍率；
//! - Codex：cache-inclusive 口径，支持 `> 272_000` 长上下文倍率（2x 输入/缓存，1.5x 输出）与 `service_tier`（`fast`/`priority` 2x，`ultrafast` 3x/6x）；
//! - OpenCode：优先采纳实报 `cost > 0`，否则按目录单价计算（fresh input 口径）；
//! - Antigravity：剥离 effort 后缀 + 别名回退，未知模型归为 `"unknown"` 并计 `$0`。

use crate::db::UsageRates;

const ONE_MILLION: f64 = 1_000_000.0;
/// Codex 长上下文阈值（含缓存的总输入 Token 数）。
pub(crate) const CODEX_LONG_CONTEXT_THRESHOLD: i64 = 272_000;
/// `gpt-6.2-astra` / `gpt-6.2-sol` 从 3x 切换至 6x 的时间戳（秒）。
const ULTRAFAST_X6_CUTOFF_SECS: i64 = 1_803_888_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ModelRatesPerMillion {
    pub(crate) input: f64,
    pub(crate) output: f64,
    pub(crate) cache_read: f64,
    pub(crate) cache_write: f64,
}

impl ModelRatesPerMillion {
    const fn new(input: f64, output: f64, cache_read: f64, cache_write: f64) -> Self {
        Self {
            input,
            output,
            cache_read,
            cache_write,
        }
    }
}

/// 剥离 `provider/` 前缀、`-YYYY-MM-DD` / `-YYYYMMDD` 日期后缀与常见 reasoning effort 后缀并转小写。
pub(crate) fn normalize_model_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return "unknown".to_string();
    }
    let after_slash = trimmed
        .rsplit_once('/')
        .map_or(trimmed.as_str(), |(_, right)| right);
    let no_effort = strip_effort_suffix(after_slash);
    let no_date = strip_date_suffix(no_effort);
    if no_date.is_empty() {
        "unknown".to_string()
    } else {
        no_date.to_string()
    }
}

/// Antigravity 模型名规范化与别名回退（对齐 `cc-switch`）。
pub(crate) fn resolve_antigravity_model(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unknown") {
        return "unknown".to_string();
    }
    let normalized = normalize_model_id(trimmed);
    match normalized.as_str() {
        "gemini-4-hydrogen-orchestrator"
        | "gemini-flash-worker-agy"
        | "gemini-4-hydrogen-tiered-high" => "gemini-4-hydrogen".to_string(),
        other => {
            if let Some(base) = other.strip_suffix("-tiered")
                && base.starts_with("gemini-")
                && base.contains("flash")
            {
                return base.to_string();
            }
            other.to_string()
        }
    }
}

fn strip_effort_suffix(s: &str) -> &str {
    for suffix in [
        "-xhigh", "-high", "-medium", "-low", "-minimal", "-max", "-none", "-off",
    ] {
        if let Some(prefix) = s.strip_suffix(suffix)
            && !prefix.is_empty()
        {
            return prefix;
        }
    }
    s
}

fn strip_date_suffix(s: &str) -> &str {
    // `-YYYY-MM-DD` (11 字节)
    if s.len() > 11 {
        let split = s.len() - 11;
        let tail = &s[split..];
        let b = tail.as_bytes();
        if b[0] == b'-'
            && b[5] == b'-'
            && b[8] == b'-'
            && b[1..5].iter().all(u8::is_ascii_digit)
            && b[6..8].iter().all(u8::is_ascii_digit)
            && b[9..11].iter().all(u8::is_ascii_digit)
        {
            return &s[..split];
        }
    }
    // `-YYYYMMDD` (9 字节)
    if s.len() > 9 {
        let split = s.len() - 9;
        let tail = &s[split..];
        let b = tail.as_bytes();
        if b[0] == b'-' && b[1..9].iter().all(u8::is_ascii_digit) {
            return &s[..split];
        }
    }
    s
}

/// 查找内置模型单价（对齐 `cc-switch` `database/schema.rs` 定价表）。
pub(crate) fn lookup_rates(raw_model: &str) -> Option<ModelRatesPerMillion> {
    let m = normalize_model_id(raw_model);
    let exact = match m.as_str() {
        // ---- Claude ----
        "claude-mythos-5" => Some(ModelRatesPerMillion::new(10.0, 50.0, 1.0, 12.5)),
        "claude-opus-5-6" | "claude-opus-5-5" => {
            Some(ModelRatesPerMillion::new(4.0, 20.0, 0.20, 5.0))
        }
        "claude-opus-5" | "claude-opus-4-8" | "claude-opus-4-7" | "claude-opus-4-6"
        | "claude-opus-4-5" => Some(ModelRatesPerMillion::new(5.0, 25.0, 0.50, 6.25)),
        "claude-sonnet-5-6" | "claude-sonnet-5-5" => {
            Some(ModelRatesPerMillion::new(2.0, 10.0, 0.10, 2.50))
        }
        "claude-sonnet-5" => Some(ModelRatesPerMillion::new(2.0, 10.0, 0.20, 2.50)),
        "claude-haiku-5-5" => Some(ModelRatesPerMillion::new(0.10, 0.50, 0.01, 0.125)),
        "claude-sonnet-4-6"
        | "claude-sonnet-4-5"
        | "claude-sonnet-4"
        | "claude-3-5-sonnet"
        | "claude-3-7-sonnet" => Some(ModelRatesPerMillion::new(3.0, 15.0, 0.30, 3.75)),
        "claude-haiku-4-5" => Some(ModelRatesPerMillion::new(1.0, 5.0, 0.10, 1.25)),
        "claude-opus-4" | "claude-opus-4-1" => {
            Some(ModelRatesPerMillion::new(15.0, 75.0, 1.50, 18.75))
        }
        "claude-3-5-haiku" => Some(ModelRatesPerMillion::new(0.80, 4.0, 0.08, 1.0)),

        // ---- OpenAI / Codex ----
        "gpt-6-astra" => Some(ModelRatesPerMillion::new(10.0, 50.0, 1.0, 12.5)),
        "gpt-6.3-astra" | "gpt-6.2-astra" => Some(ModelRatesPerMillion::new(8.0, 40.0, 0.40, 10.0)),
        "gpt-6.2-sol" | "gpt-6.1-sol" => Some(ModelRatesPerMillion::new(2.0, 10.0, 0.10, 2.50)),
        "gpt-6.1-terra" => Some(ModelRatesPerMillion::new(1.0, 5.0, 0.05, 1.25)),
        "gpt-6-sol" => Some(ModelRatesPerMillion::new(2.0, 10.0, 0.20, 2.50)),
        "gpt-6-luna" => Some(ModelRatesPerMillion::new(0.10, 0.50, 0.01, 0.125)),
        "gpt-5.6" | "gpt-5.6-sol" => Some(ModelRatesPerMillion::new(5.0, 30.0, 0.50, 6.25)),
        "gpt-5.6-terra" => Some(ModelRatesPerMillion::new(2.0, 12.0, 0.20, 2.50)),
        "gpt-5.6-luna" => Some(ModelRatesPerMillion::new(0.20, 1.20, 0.02, 0.25)),
        "gpt-5.6-cyber" => Some(ModelRatesPerMillion::new(12.50, 75.0, 1.25, 15.625)),
        "gpt-5.5" => Some(ModelRatesPerMillion::new(5.0, 30.0, 0.50, 0.0)),
        "gpt-5.5-pro" | "gpt-5.4-pro" => Some(ModelRatesPerMillion::new(30.0, 180.0, 0.0, 0.0)),
        "gpt-5.4" => Some(ModelRatesPerMillion::new(2.50, 15.0, 0.25, 0.0)),
        "gpt-5.4-mini" => Some(ModelRatesPerMillion::new(0.75, 4.50, 0.075, 0.0)),
        "gpt-5.4-nano" => Some(ModelRatesPerMillion::new(0.20, 1.25, 0.02, 0.0)),
        "gpt-5.3-codex" | "gpt-5.3-codex-spark" | "gpt-5.2" | "gpt-5.2-codex" => {
            Some(ModelRatesPerMillion::new(1.75, 14.0, 0.175, 0.0))
        }
        "gpt-5.2-pro" => Some(ModelRatesPerMillion::new(21.0, 168.0, 0.0, 0.0)),
        "gpt-5.1"
        | "gpt-5.1-codex"
        | "gpt-5.1-codex-max"
        | "gpt-5.1-codex-mini"
        | "gpt-5"
        | "gpt-5-codex" => Some(ModelRatesPerMillion::new(1.25, 10.0, 0.125, 0.0)),
        "gpt-5-mini" => Some(ModelRatesPerMillion::new(0.25, 2.0, 0.025, 0.0)),
        "gpt-5-nano" => Some(ModelRatesPerMillion::new(0.05, 0.40, 0.005, 0.0)),
        "codex-mini" | "codex-mini-latest" => {
            Some(ModelRatesPerMillion::new(0.75, 3.0, 0.025, 0.0))
        }
        "o3" => Some(ModelRatesPerMillion::new(2.0, 8.0, 0.50, 0.0)),
        "o3-pro" => Some(ModelRatesPerMillion::new(20.0, 80.0, 0.0, 0.0)),
        "o3-mini" => Some(ModelRatesPerMillion::new(1.10, 4.40, 0.55, 0.0)),
        "o4-mini" => Some(ModelRatesPerMillion::new(1.10, 4.40, 0.275, 0.0)),
        "o1" => Some(ModelRatesPerMillion::new(15.0, 60.0, 7.50, 0.0)),
        "o1-mini" => Some(ModelRatesPerMillion::new(0.55, 2.20, 0.55, 0.0)),
        "gpt-4.1" => Some(ModelRatesPerMillion::new(2.0, 8.0, 0.50, 0.0)),
        "gpt-4.1-mini" => Some(ModelRatesPerMillion::new(0.40, 1.60, 0.10, 0.0)),
        "gpt-4.1-nano" => Some(ModelRatesPerMillion::new(0.10, 0.40, 0.025, 0.0)),
        "gpt-4o" => Some(ModelRatesPerMillion::new(2.50, 10.0, 1.25, 0.0)),
        "gpt-4o-mini" => Some(ModelRatesPerMillion::new(0.15, 0.60, 0.075, 0.0)),

        // ---- Gemini / Antigravity ----
        "gemini-4-argon" | "gemini-4-carbon" => {
            Some(ModelRatesPerMillion::new(4.0, 20.0, 0.20, 0.0))
        }
        "gemini-4-neon" => Some(ModelRatesPerMillion::new(3.0, 15.0, 0.15, 0.0)),
        "gemini-4-hydrogen" | "gemini-helium" | "gemini-4-helium" => {
            Some(ModelRatesPerMillion::new(1.50, 7.50, 0.075, 0.0))
        }
        "gemini-3.8-flash" | "gemini-3.7-flash" | "gemini-3.6-flash" | "gemini-2.5-pro" => {
            Some(ModelRatesPerMillion::new(0.75, 3.75, 0.075, 0.0))
        }
        "gemini-3.5-flash" => Some(ModelRatesPerMillion::new(1.50, 9.0, 0.15, 0.0)),
        "gemini-3.5-flash-lite" => Some(ModelRatesPerMillion::new(0.30, 2.50, 0.03, 0.0)),
        "gemini-3.1-pro-preview" | "gemini-3-pro-preview" | "gemini-3.1-pro" | "gemini-3-pro" => {
            Some(ModelRatesPerMillion::new(2.0, 12.0, 0.20, 0.0))
        }
        "gemini-3.1-flash-lite-preview" | "gemini-3.1-flash-lite" => {
            Some(ModelRatesPerMillion::new(0.25, 1.50, 0.025, 0.0))
        }
        "gemini-3-flash-preview" | "gemini-3-flash" => {
            Some(ModelRatesPerMillion::new(0.50, 3.0, 0.05, 0.0))
        }
        "gemini-2.5-flash" => Some(ModelRatesPerMillion::new(0.30, 2.50, 0.03, 0.0)),
        "gemini-2.5-flash-lite" => Some(ModelRatesPerMillion::new(0.10, 0.40, 0.01, 0.0)),
        "gemini-2.0-flash" => Some(ModelRatesPerMillion::new(0.10, 0.40, 0.025, 0.0)),
        _ => None,
    };
    if exact.is_some() {
        return exact;
    }
    // 前缀回退（处理带点号或自定义后缀的家族变体）。
    if m.starts_with("claude-sonnet-4") {
        return Some(ModelRatesPerMillion::new(3.0, 15.0, 0.30, 3.75));
    }
    if m.starts_with("claude-opus-4-5")
        || m.starts_with("claude-opus-4-6")
        || m.starts_with("claude-opus-4-7")
        || m.starts_with("claude-opus-4-8")
    {
        return Some(ModelRatesPerMillion::new(5.0, 25.0, 0.50, 6.25));
    }
    if m.starts_with("claude-haiku-4-5") {
        return Some(ModelRatesPerMillion::new(1.0, 5.0, 0.10, 1.25));
    }
    if m.starts_with("gpt-5.3-codex") || m.starts_with("gpt-5.2-codex") {
        return Some(ModelRatesPerMillion::new(1.75, 14.0, 0.175, 0.0));
    }
    if m.starts_with("gpt-5.1-codex") || m.starts_with("gpt-5-codex") {
        return Some(ModelRatesPerMillion::new(1.25, 10.0, 0.125, 0.0));
    }
    None
}

/// Claude Code 计费（fresh input + `ephemeral_1h_input_tokens` 1.6x 缓存写入倍率）。
pub(crate) fn calculate_claude_cost(
    model: &str,
    fresh_input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    cache_write_1h: i64,
) -> UsageRates {
    let Some(r) = lookup_rates(model) else {
        return UsageRates::default();
    };
    let c1h = cache_write_1h.max(0).min(cache_write.max(0));
    let c5m = cache_write.max(0).saturating_sub(c1h);
    let in_cost = fresh_input.max(0) as f64 * r.input / ONE_MILLION;
    let out_cost = output.max(0) as f64 * r.output / ONE_MILLION;
    let cr_cost = cache_read.max(0) as f64 * r.cache_read / ONE_MILLION;
    let cw_cost = (c5m as f64 + c1h as f64 * 1.6) * r.cache_write / ONE_MILLION;
    UsageRates {
        input_cost_usd: Some(in_cost),
        output_cost_usd: Some(out_cost),
        cache_read_cost_usd: Some(cr_cost),
        cache_write_cost_usd: Some(cw_cost),
        total_cost_usd: Some(in_cost + out_cost + cr_cost + cw_cost),
    }
}

fn codex_supports_tiers(normalized_model: &str) -> bool {
    matches!(
        normalized_model,
        "gpt-6.3-astra"
            | "gpt-6.2-astra"
            | "gpt-6.2-sol"
            | "gpt-6.1-sol"
            | "gpt-6.1-terra"
            | "gpt-6-astra"
            | "gpt-6-sol"
            | "gpt-6-luna"
    )
}

fn codex_speed_multiplier(
    normalized_model: &str,
    service_tier: Option<&str>,
    created_at_secs: i64,
) -> f64 {
    match service_tier.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("priority" | "fast") => 2.0,
        Some("ultrafast") => {
            if matches!(normalized_model, "gpt-6.2-astra" | "gpt-6.2-sol")
                && created_at_secs > 0
                && created_at_secs < ULTRAFAST_X6_CUTOFF_SECS
            {
                3.0
            } else {
                6.0
            }
        }
        _ => 1.0,
    }
}

/// Codex 计费（cache-inclusive 输入、`> 272_000` 长上下文倍率与 `service_tier` 速度倍率）。
pub(crate) fn calculate_codex_cost(
    model: &str,
    total_input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    service_tier: Option<&str>,
    created_at_secs: i64,
) -> UsageRates {
    let normalized = normalize_model_id(model);
    let Some(r) = lookup_rates(&normalized) else {
        return UsageRates::default();
    };
    let clamped_cr = cache_read.max(0).min(total_input.max(0));
    let clamped_cw = cache_write
        .max(0)
        .min(total_input.max(0).saturating_sub(clamped_cr));
    let billable_in = total_input
        .max(0)
        .saturating_sub(clamped_cr)
        .saturating_sub(clamped_cw);

    let long_ctx =
        total_input > CODEX_LONG_CONTEXT_THRESHOLD && codex_supports_tiers(&normalized);
    let in_mult = if long_ctx { 2.0 } else { 1.0 };
    let out_mult = if long_ctx { 1.5 } else { 1.0 };
    let speed_mult = if codex_supports_tiers(&normalized) {
        codex_speed_multiplier(&normalized, service_tier, created_at_secs)
    } else {
        1.0
    };

    let in_cost = billable_in as f64 * r.input * in_mult * speed_mult / ONE_MILLION;
    let out_cost = output.max(0) as f64 * r.output * out_mult * speed_mult / ONE_MILLION;
    let cr_cost = clamped_cr as f64 * r.cache_read * in_mult * speed_mult / ONE_MILLION;
    let cw_cost = clamped_cw as f64 * r.cache_write * in_mult * speed_mult / ONE_MILLION;
    UsageRates {
        input_cost_usd: Some(in_cost),
        output_cost_usd: Some(out_cost),
        cache_read_cost_usd: Some(cr_cost),
        cache_write_cost_usd: Some(cw_cost),
        total_cost_usd: Some(in_cost + out_cost + cr_cost + cw_cost),
    }
}

/// 标准 fresh-input 目录计费（供 OpenCode 无实报费用回退与 Antigravity 使用）。
pub(crate) fn calculate_fresh_cost(
    model: &str,
    fresh_input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    unknown_as_zero: bool,
) -> UsageRates {
    let Some(r) = lookup_rates(model) else {
        return if unknown_as_zero {
            UsageRates {
                input_cost_usd: Some(0.0),
                output_cost_usd: Some(0.0),
                cache_read_cost_usd: Some(0.0),
                cache_write_cost_usd: Some(0.0),
                total_cost_usd: Some(0.0),
            }
        } else {
            UsageRates::default()
        };
    };
    let in_cost = fresh_input.max(0) as f64 * r.input / ONE_MILLION;
    let out_cost = output.max(0) as f64 * r.output / ONE_MILLION;
    let cr_cost = cache_read.max(0) as f64 * r.cache_read / ONE_MILLION;
    let cw_cost = cache_write.max(0) as f64 * r.cache_write / ONE_MILLION;
    UsageRates {
        input_cost_usd: Some(in_cost),
        output_cost_usd: Some(out_cost),
        cache_read_cost_usd: Some(cr_cost),
        cache_write_cost_usd: Some(cw_cost),
        total_cost_usd: Some(in_cost + out_cost + cr_cost + cw_cost),
    }
}

//! 每轮 `<turn_context>` 增量构造与历史基线解析。
//!
//! 环境快照（`<environment_context>`）与本地运行摘要（`<runtime_context>`）只在
//! 发生真实变化时注入当轮用户消息前的 `<turn_context>`，并落库以便续轮按同一字节
//! 回放，同时避免重复倾倒不变块破坏历史前缀缓存。

/// 从按时间升序的保留历史 `turn_context` 序列中提取最新已知基线 `(env, runtime)`。
///
/// 若某轮只记录了 `<runtime_context>` 增量，会保留更早轮次已知的 `<environment_context>`；
/// 若某轮出现 `<runtime_context>none</runtime_context>`，说明先前运行时状态已清空，
/// 对应基线重置为 `None`。
pub fn latest_turn_context_baseline<'a>(
    contexts: impl IntoIterator<Item = &'a str>,
) -> (Option<String>, Option<String>) {
    let mut env: Option<String> = None;
    let mut runtime: Option<String> = None;
    for raw in contexts {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(block) = extract_tag_block(trimmed, "environment_context") {
            env = Some(block);
        }
        if let Some(block) = extract_tag_block(trimmed, "runtime_context") {
            if is_none_runtime_block(&block) {
                runtime = None;
            } else {
                runtime = Some(block);
            }
        }
    }
    (env, runtime)
}

/// 估算本轮 `<turn_context>` 在预算阶段的保守预留 token。
pub fn estimate_turn_context_reserve(
    environment: Option<&str>,
    runtime_summary: Option<&str>,
) -> u64 {
    let env_tokens = environment
        .filter(|text| !text.trim().is_empty())
        .map_or(0, |text| super::estimate_tokens(text) as u64);
    let runtime_tokens = runtime_summary
        .filter(|text| !text.trim().is_empty())
        .map_or(0, |text| super::estimate_tokens(text) as u64);
    if env_tokens > 0 || runtime_tokens > 0 {
        env_tokens.saturating_add(runtime_tokens).saturating_add(16)
    } else {
        0
    }
}

/// 对比前后基线并构造本轮应注入的 `<turn_context>`；两边均未变化时返回 `None`。
///
/// 当 `previous_runtime` 非空而 `current_runtime` 为空时，发出
/// `<runtime_context>none</runtime_context>` 告知模型此前计划/进程已清空，
/// 并使后续轮次基线回到 `None`。
pub fn build_turn_context_delta(
    previous_env: Option<&str>,
    current_env: Option<&str>,
    previous_runtime: Option<&str>,
    current_runtime: Option<&str>,
) -> Option<String> {
    let prev_env = normalize_env(previous_env);
    let curr_env = normalize_env(current_env);
    let prev_rt = normalize_runtime(previous_runtime);
    let curr_rt = normalize_runtime(current_runtime);

    let mut blocks: Vec<String> = Vec::new();
    if let Some(env) = curr_env
        && prev_env.as_deref() != Some(env.as_str())
    {
        blocks.push(env);
    }
    match (prev_rt.as_deref(), curr_rt) {
        (Some(prev), Some(curr)) if prev != curr => blocks.push(curr),
        (None, Some(curr)) => blocks.push(curr),
        (Some(_), None) => blocks.push("<runtime_context>none</runtime_context>".to_string()),
        _ => {}
    }
    if blocks.is_empty() {
        return None;
    }
    Some(format!(
        "<turn_context>\n{}\n</turn_context>",
        blocks.join("\n")
    ))
}

fn normalize_env(raw: Option<&str>) -> Option<String> {
    let trimmed = raw.map(str::trim).filter(|text| !text.is_empty())?;
    Some(extract_tag_block(trimmed, "environment_context").unwrap_or_else(|| trimmed.to_string()))
}

fn normalize_runtime(raw: Option<&str>) -> Option<String> {
    let trimmed = raw.map(str::trim).filter(|text| !text.is_empty())?;
    if is_none_runtime_block(trimmed) {
        return None;
    }
    if let Some(block) = extract_tag_block(trimmed, "runtime_context") {
        if is_none_runtime_block(&block) {
            return None;
        }
        return Some(block);
    }
    Some(format!("<runtime_context>\n{trimmed}\n</runtime_context>"))
}

fn is_none_runtime_block(block: &str) -> bool {
    let trimmed = block.trim();
    if trimmed == "<runtime_context>none</runtime_context>" {
        return true;
    }
    trimmed
        .strip_prefix("<runtime_context>")
        .and_then(|rest| rest.strip_suffix("</runtime_context>"))
        .is_some_and(|inner| inner.trim() == "none")
}

fn extract_tag_block(text: &str, tag: &str) -> Option<String> {
    let prefix = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut search_from = 0usize;
    while let Some(rel) = text[search_from..].find(&prefix) {
        let start = search_from + rel;
        let after = start + prefix.len();
        let next_char = text[after..].chars().next();
        if !matches!(next_char, Some(' ' | '\t' | '\n' | '\r' | '>' | '/')) {
            search_from = after;
            continue;
        }
        if let Some(rel_close) = text[after..].find(&close) {
            let end = after + rel_close + close.len();
            return Some(text[start..end].to_string());
        }
        if let Some(rel_gt) = text[after..].find('>') {
            let gt = after + rel_gt;
            if text[after..gt].trim_end().ends_with('/') {
                return Some(text[start..=gt].to_string());
            }
        }
        // 旧记录若缺少闭合标签，按原文截取到结尾。
        return Some(text[start..].trim().to_string());
    }
    None
}

#[cfg(test)]
mod tests;

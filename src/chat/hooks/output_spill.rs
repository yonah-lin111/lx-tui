//! Hook 超长输出落盘与 head/tail 截断预览。

use std::path::PathBuf;

use crate::chat::context::estimate_tokens;
use crate::config::hooks::DEFAULT_ADDITIONAL_CONTEXT_LIMIT;

const HOOK_OUTPUTS_DIR: &str = "lx-hook-outputs";

/// 会话级 Hook 超长输出落盘器。
#[derive(Debug, Clone)]
pub struct HookOutputSpiller {
    output_dir: PathBuf,
}

impl HookOutputSpiller {
    /// 构建指定会话的落盘器（目录：`<temp_dir>/lx-hook-outputs/<session_id>`）。
    pub fn new(session_id: impl Into<String>) -> Self {
        Self::in_base_dir(std::env::temp_dir(), session_id)
    }

    /// 测试或自定义根目录入口。
    pub fn in_base_dir(base_dir: PathBuf, session_id: impl Into<String>) -> Self {
        let session = sanitize_segment(&session_id.into());
        Self {
            output_dir: base_dir.join(HOOK_OUTPUTS_DIR).join(session),
        }
    }

    /// 按默认上限（2500 tokens）检查并落盘。
    pub async fn maybe_spill_default(&self, text: String) -> String {
        self.maybe_spill_with_limit(text, Some(DEFAULT_ADDITIONAL_CONTEXT_LIMIT))
            .await
    }

    /// 按给定 token 上限检查；`None` 或 `Some(0)` 表示关闭落盘直接返回原文。
    pub async fn maybe_spill_with_limit(&self, text: String, limit: Option<usize>) -> String {
        let Some(token_limit) = limit.filter(|val| *val > 0) else {
            return text;
        };
        if estimate_tokens(&text) <= token_limit {
            return text;
        }

        let file_id = crate::logging::new_request_id();
        let path = self.output_dir.join(format!("{file_id}.txt"));
        if let Some(parent) = path.parent()
            && let Err(error) = tokio::fs::create_dir_all(parent).await
        {
            tracing::warn!(
                target: "lx::hooks",
                path = %parent.display(),
                %error,
                "failed to create hook output spill directory"
            );
            return head_tail_truncate(&text, token_limit);
        }

        if let Err(error) = tokio::fs::write(&path, text.as_bytes()).await {
            tracing::warn!(
                target: "lx::hooks",
                path = %path.display(),
                %error,
                "failed to write hook output spill file"
            );
            return head_tail_truncate(&text, token_limit);
        }

        let footer = format!("\n\nFull hook output saved to: {}", path.display());
        let preview_budget = token_limit.saturating_sub(estimate_tokens(&footer)).max(32);
        format!("{}{footer}", head_tail_truncate(&text, preview_budget))
    }
}

/// 按 token 预算保留首尾各半内容，中间插入省略提示（严格对齐 UTF-8 字符边界）。
pub fn head_tail_truncate(text: &str, token_limit: usize) -> String {
    if token_limit == 0 {
        return String::new();
    }
    if estimate_tokens(text) <= token_limit {
        return text.to_string();
    }
    let char_budget = token_limit.saturating_mul(4);
    let total_chars = text.chars().count();
    if total_chars <= char_budget {
        return text.to_string();
    }
    let marker = format!(
        "\n... [{} chars truncated] ...\n",
        total_chars.saturating_sub(char_budget)
    );
    let marker_chars = marker.chars().count();
    let keep_chars = char_budget.saturating_sub(marker_chars);
    if keep_chars < 16 {
        return text.chars().take(char_budget.max(1)).collect();
    }
    let head_len = keep_chars / 2;
    let tail_len = keep_chars - head_len;
    let head: String = text.chars().take(head_len).collect();
    let tail: String = text
        .chars()
        .skip(total_chars.saturating_sub(tail_len))
        .collect();
    format!("{head}{marker}{tail}")
}

fn sanitize_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "session".to_string()
    } else {
        cleaned
    }
}

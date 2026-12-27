//! 模型流式请求用量采集器：从 SSE 增量流提取单步 Token、解析单价并落库 `usage_log`。
//!
//! 挂载在唯一网络出口 `chat::client::run_stream_with_log` 末尾，覆盖：
//! - 主对话轮次（`chat` / `exec`）
//! - 子代理轮次（`subagent`）
//! - 上下文压缩（手动 `/compact`、CLI `session compact` 与子代理自动压缩 `maybe_auto_compact`）
//! - 会话标题生成（`title`）
//! - 轮次摘要生成（`recap`）
//!
//! 生产路径通过后台线程写库，任何配置或 SQLite 异常仅记录 `tracing::warn!`，绝不阻断主流。

use crate::chat::client::StreamLog;
use crate::chat::events::{ChatDelta, ChatRequest, RequestPurpose, StopReason};
use crate::config::ai::ModelPricing;
use crate::db::chat::Usage;
use crate::db::usage::{UsageLogInsert, UsagePurpose, UsageRates, UsageStatus, UsageTokens};

#[cfg(test)]
std::thread_local! {
    static TEST_DB_PATH: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// 测试辅助：在当前线程作用域内将 `record_stream_finish` 的落库目标重定向到指定 SQLite 文件。
#[cfg(test)]
pub fn with_test_db_path<F, R>(path: impl Into<std::path::PathBuf>, f: F) -> R
where
    F: FnOnce() -> R,
{
    struct Guard(Option<std::path::PathBuf>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let previous = self.0.take();
            TEST_DB_PATH.with(|slot| *slot.borrow_mut() = previous);
        }
    }
    let previous = TEST_DB_PATH.with(|slot| slot.borrow_mut().replace(path.into()));
    let _guard = Guard(previous);
    f()
}

/// 从单次流式响应的增量序列合并提取 Token 用量（与 `agent_loop::step_usage` 同口径）。
///
/// 同一次 HTTP 响应可能先报 input、再报 output（如 Anthropic / Google）；
/// 后到达的非 `None` 字段覆盖先前值，未出现的字段保持 `None`。
pub fn extract_step_usage(deltas: &[ChatDelta]) -> Usage {
    let mut step = Usage::default();
    for delta in deltas {
        let ChatDelta::Usage(part) = delta else {
            continue;
        };
        if part.input.is_some() {
            step.input = part.input;
        }
        if part.output.is_some() {
            step.output = part.output;
        }
        if part.cache_read.is_some() {
            step.cache_read = part.cache_read;
        }
        if part.cache_write.is_some() {
            step.cache_write = part.cache_write;
        }
        if part.reasoning.is_some() {
            step.reasoning = part.reasoning;
        }
        if part.reported_cost_nano_usd.is_some() {
            step.reported_cost_nano_usd = part.reported_cost_nano_usd;
        }
    }
    step
}

/// 根据网络流上下文 [`StreamLog`] 与请求快照 [`ChatRequest`] 推导统计用途分类。
///
/// 判定优先级：
/// 1. `log.kind == "title"` 或 `"title_block"` → `Title`
///    （`build_title_request` 会复用 `RequestPurpose::CompactSummary` 以禁用工具，故必须优先按 `log.kind` 判定）；
/// 2. `log.kind == "recap"` → `Recap`
///    （`build_recap_request` 同样复用 `RequestPurpose::CompactSummary`）；
/// 3. `log.kind == "compact"` 或 `RequestPurpose::CompactSummary` → `Compaction`
///    （确保子代理自动压缩在 `log.kind == "subagent"` 下仍归类为压缩而非普通子代理对话）；
/// 4. `log.kind == "subagent"` 或 `RequestPurpose::Subagent(_)` → `Subagent`；
/// 5. 其余（`chat` / `exec` 等）→ `Chat`。
pub fn resolve_purpose(log: &StreamLog, request: &ChatRequest) -> UsagePurpose {
    if log.kind == "title" || log.kind == "title_block" {
        UsagePurpose::Title
    } else if log.kind == "recap" {
        UsagePurpose::Recap
    } else if log.kind == "compact"
        || log.kind == "report"
        || matches!(
            request.purpose,
            RequestPurpose::CompactSummary | RequestPurpose::Report
        )
    {
        UsagePurpose::Compaction
    } else if log.kind == "subagent"
        || matches!(
            request.purpose,
            RequestPurpose::Subagent(_) | RequestPurpose::SubagentFinalSummary
        )
    {
        UsagePurpose::Subagent
    } else {
        UsagePurpose::Chat
    }
}

/// 将流式结束原因 [`StopReason`] 映射为统计终态与可选错误码。
pub fn resolve_status(stop: &StopReason) -> (UsageStatus, Option<String>) {
    match stop {
        StopReason::Complete => (UsageStatus::Success, None),
        StopReason::Cancelled => (UsageStatus::Aborted, None),
        StopReason::Failed { code } => (UsageStatus::Error, Some(code.clone())),
    }
}

/// 判断请求是否指向 OpenCode Go 订阅端点（内置 `opencode-go` 或 `opencode.ai/zen/go` 路径）。
pub(crate) fn is_opencode_go_target(provider_id: &str, base_url: Option<&str>) -> bool {
    if provider_id.trim().eq_ignore_ascii_case("opencode-go") {
        return true;
    }
    let Some(raw) = base_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    let host_ok = url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("opencode.ai")
            || host.to_ascii_lowercase().ends_with(".opencode.ai")
    });
    host_ok && url.path().to_ascii_lowercase().contains("/zen/go")
}

/// 判断 `opencode-go` 对该模型是否具备**精确**正数单价（显式 provider 配置或 `opencode-go` 自身目录），
/// 避免将未收录的免费新模型因跨供应商兜底而误计为付费。
pub(crate) fn has_exact_opencode_go_positive_pricing(
    settings: Option<&crate::config::ai::AiSettings>,
    provider_id: &str,
    model_id: &str,
) -> bool {
    let model_id = model_id.trim();
    if model_id.is_empty() {
        return false;
    }
    if let Some(provider) = settings.and_then(|s| {
        s.providers.get(provider_id.trim()).or_else(|| {
            s.providers
                .values()
                .find(|p| p.id.eq_ignore_ascii_case(provider_id.trim()))
        })
    }) && let Some(explicit) = provider
        .models
        .get(model_id)
        .and_then(crate::config::ai::ModelConfig::parsed_pricing)
        .or_else(|| {
            provider
                .models
                .values()
                .find(|m| m.id == model_id)
                .and_then(crate::config::ai::ModelConfig::parsed_pricing)
        })
    {
        return explicit.has_positive();
    }
    crate::config::ai::presets::catalog_model_pricing_exact("opencode-go", model_id)
        .is_some_and(|p| p.has_positive())
}

/// 构造待写入 `usage_log` 的单条记录载荷（纯函数，不触碰磁盘或数据库）。
pub fn build_usage_log_insert(
    log: &StreamLog,
    request: &ChatRequest,
    deltas: &[ChatDelta],
    stop: &StopReason,
    duration_ms: i64,
    pricing: Option<ModelPricing>,
) -> UsageLogInsert {
    let allow_go_zero_fallback = is_opencode_go_target(&request.model.provider, None)
        && pricing.as_ref().is_some_and(ModelPricing::has_positive);
    build_usage_log_insert_inner(
        log,
        request,
        deltas,
        stop,
        duration_ms,
        pricing,
        allow_go_zero_fallback,
    )
}

pub(crate) fn build_usage_log_insert_inner(
    log: &StreamLog,
    request: &ChatRequest,
    deltas: &[ChatDelta],
    stop: &StopReason,
    duration_ms: i64,
    pricing: Option<ModelPricing>,
    allow_opencode_go_zero_fallback: bool,
) -> UsageLogInsert {
    let usage = extract_step_usage(deltas);
    let tokens = UsageTokens {
        input: usage.input.unwrap_or(0).max(0),
        output: usage.output.unwrap_or(0).max(0),
        cache_read: usage.cache_read.unwrap_or(0).max(0),
        cache_write: usage.cache_write.unwrap_or(0).max(0),
    };
    // OpenCode Go 订阅端点在未附带 `opencode.allowance` 时可能只报 `cost: 0`（表示订阅包月免额外扣款）；
    // 仅当存在 opencode-go 自身精确正数单价时才回退估算，避免跨供应商兜底把免费新模型误计为付费。
    let effective_reported = if allow_opencode_go_zero_fallback
        && usage.reported_cost_nano_usd == Some(0)
        && pricing.as_ref().is_some_and(ModelPricing::has_positive)
    {
        None
    } else {
        usage.reported_cost_nano_usd
    };
    let rates = UsageRates::compute_with_reported(
        tokens.input,
        tokens.output,
        tokens.cache_read,
        tokens.cache_write,
        pricing.as_ref(),
        effective_reported,
    );
    let (status, error_message) = resolve_status(stop);
    let session_id = log
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let provider = {
        let trimmed = request.model.provider.trim();
        if trimmed.is_empty() {
            "unknown".to_string()
        } else {
            trimmed.to_string()
        }
    };
    let model = {
        let trimmed = request.model.model.trim();
        if trimmed.is_empty() {
            "unknown".to_string()
        } else {
            trimmed.to_string()
        }
    };

    UsageLogInsert {
        external_id: crate::db::new_external_id("ulog"),
        session_id,
        workspace_id: None,
        purpose: resolve_purpose(log, request),
        provider,
        model,
        tokens,
        rates,
        duration_ms: Some(duration_ms.max(0)),
        status,
        error_message,
        created_at_ms: crate::db::now_ms(),
    }
}

/// 直接向指定 [`crate::db::Database`] 句柄写入单次流式请求的统计记录。
pub fn record_stream_to_db(
    db: &crate::db::Database,
    log: &StreamLog,
    request: &ChatRequest,
    deltas: &[ChatDelta],
    stop: &StopReason,
    duration_ms: i64,
    pricing: Option<ModelPricing>,
) -> crate::db::Result<()> {
    let entry = build_usage_log_insert(log, request, deltas, stop, duration_ms, pricing);
    db.record_usage_log(&entry)
}

/// 从运行时配置（`ai.json` + `connect.json`）与内置目录解析供应商可读名称、模型单价与是否允许 OpenCode Go 零价目录回退。
#[cfg(not(test))]
fn resolve_runtime_provider_and_pricing(
    request: &ChatRequest,
    base_url: Option<&str>,
) -> (String, Option<ModelPricing>, bool) {
    let provider_id = request.model.provider.as_str();
    let model_id = request.model.model.as_str();
    let runtime_settings = crate::config::ai::ai_config_path().ok().and_then(|path| {
        crate::config::ai::connect::load_runtime_ai(&path)
            .ok()
            .flatten()
    });
    let provider_name = runtime_settings
        .as_ref()
        .map(|settings| settings.resolve_provider_name(provider_id))
        .unwrap_or_else(|| {
            let trimmed = provider_id.trim();
            if trimmed.is_empty() {
                "unknown".to_string()
            } else {
                trimmed.to_string()
            }
        });
    let pricing = runtime_settings
        .as_ref()
        .and_then(|settings| {
            settings.resolve_billing_pricing(provider_id, model_id, base_url, false)
        })
        .or_else(|| {
            crate::config::ai::pricing::resolve_billing_pricing_from_catalog(
                provider_id,
                model_id,
                base_url,
                false,
            )
        });
    let allow_go_zero_fallback = is_opencode_go_target(provider_id, base_url)
        && has_exact_opencode_go_positive_pricing(runtime_settings.as_ref(), provider_id, model_id);
    (provider_name, pricing, allow_go_zero_fallback)
}

/// 在 `run_stream_with_log` 结束时采集并持久化单次模型请求统计，返回同步计算出的本次美元费用（若已计费）。
///
/// - `log.kind == "unknown"` 的无上下文流（如单元测试直接调用的 `run_stream`）默认跳过；
/// - 测试编译（`#[cfg(test)]`）下仅当显式设置了 `with_test_db_path` 或 `LX_TUI_DB_PATH` 时落库，
///   严禁污染开发者的 `~/.lx-t-dev/db/lx.db`；
/// - 生产编译（`#[cfg(not(test))]`）下在后台线程写入默认数据库，失败只记 `tracing::warn!`。
pub fn record_stream_finish(
    log: &StreamLog,
    request: &ChatRequest,
    base_url: Option<&str>,
    deltas: &[ChatDelta],
    stop: &StopReason,
    duration_ms: i64,
) -> Option<f64> {
    #[cfg(test)]
    {
        let explicit_test_db = TEST_DB_PATH.with(|slot| slot.borrow().clone());
        if log.kind == "unknown" && explicit_test_db.is_none() {
            return None;
        }
        let target_path = explicit_test_db.or_else(|| {
            std::env::var_os("LX_TUI_DB_PATH")
                .filter(|path| !path.is_empty())
                .map(std::path::PathBuf::from)
        });
        let pricing = crate::config::ai::pricing::resolve_billing_pricing_from_catalog(
            &request.model.provider,
            &request.model.model,
            base_url,
            false,
        );
        let allow_go_zero_fallback = is_opencode_go_target(&request.model.provider, base_url)
            && has_exact_opencode_go_positive_pricing(
                None,
                &request.model.provider,
                &request.model.model,
            );
        let entry = build_usage_log_insert_inner(
            log,
            request,
            deltas,
            stop,
            duration_ms,
            pricing,
            allow_go_zero_fallback,
        );
        let total_cost = entry.rates.total_cost_usd;
        if let Some(db_path) = target_path {
            match crate::db::Database::open(&db_path).and_then(|db| db.record_usage_log(&entry)) {
                Ok(()) => {
                    if let (Some(notifier), Some(sid)) =
                        (log.on_usage_committed.as_ref(), entry.session_id.as_deref())
                    {
                        notifier.notify(sid);
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        target: "lx::usage",
                        %error,
                        "failed to record usage log in test database"
                    );
                }
            }
        }
        total_cost
    }

    #[cfg(not(test))]
    {
        if log.kind == "unknown" {
            return None;
        }
        let (provider_name, pricing, allow_go_zero_fallback) =
            resolve_runtime_provider_and_pricing(request, base_url);
        let mut entry = build_usage_log_insert_inner(
            log,
            request,
            deltas,
            stop,
            duration_ms,
            pricing,
            allow_go_zero_fallback,
        );
        entry.provider = provider_name;
        let total_cost = entry.rates.total_cost_usd;
        let notifier = log.on_usage_committed.clone();
        std::thread::spawn(move || {
            let linked_worktree = crate::db::is_dev_environment()
                .then(|| crate::git::dev_database_worktree(std::path::Path::new(".")))
                .flatten();
            match crate::db::Database::open_default(linked_worktree.as_deref())
                .and_then(|db| db.record_usage_log(&entry))
            {
                Ok(()) => {
                    if let (Some(notifier), Some(sid)) =
                        (notifier.as_ref(), entry.session_id.as_deref())
                    {
                        notifier.notify(sid);
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        target: "lx::usage",
                        %error,
                        "failed to record usage log"
                    );
                }
            }
        });
        total_cost
    }
}

#[cfg(test)]
mod tests;

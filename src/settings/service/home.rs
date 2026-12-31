//! Web 控制台首页聚合 API（`GET /api/home`）。
//!
//! 单次请求汇总 52 周使用热力图、today/7d/30d 用量与待办摘要、焦点清单、以及
//! Settings 脱敏环境概览。所有板块独立容错，严禁输出任何 API Key、Bearer Token 或密码。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::config::ai::connect::{
    ConnectSettings, load_connect, merge_runtime_ai_settings, resolve_preset_connection_source,
};
use crate::config::ai::presets::all_presets;
use crate::config::ai::{AiSettings, load_ai};
use crate::config::sandbox::SandboxSettings;
use crate::config::subagents::{BaseRole, SubagentsSection};
use crate::db::todo::{TodoFilter, TodoItemRow, shift_date, today_date};
use crate::db::{Database, UsageGranularity, UsageModelStats, UsageQuery, UsageSummary};

use super::ServiceState;
use super::handlers::{Request, Response};
use super::mcp::McpOverview;

const HEATMAP_DAYS: i32 = 365;
const HOME_TODO_ITEM_LIMIT: usize = 6;
const HOME_TOP_MODEL_LIMIT: usize = 5;
const ONE_DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HomeRange {
    Today,
    Days7,
    Days30,
}

impl HomeRange {
    /// 解析首页统一时间范围：优先读取 `range`，兼容旧参数 `usageRange`（各自 trim 去空后再回退），缺省为 `today`。
    fn parse(range: Option<&str>, legacy_usage_range: Option<&str>) -> Result<Self, String> {
        fn normalize(raw: Option<&str>) -> Option<&str> {
            raw.map(str::trim).filter(|value| !value.is_empty())
        }
        let raw = normalize(range).or_else(|| normalize(legacy_usage_range));
        match raw {
            None | Some("today") => Ok(Self::Today),
            Some("7d") => Ok(Self::Days7),
            Some("30d") => Ok(Self::Days30),
            Some(_) => Err("invalid query parameter 'range'".to_string()),
        }
    }

    fn days(self) -> i32 {
        match self {
            Self::Today => 1,
            Self::Days7 => 7,
            Self::Days30 => 30,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeOverviewResponse {
    date: String,
    range: &'static str,
    usage_range: &'static str,
    syncing: bool,
    heatmap: HomeHeatmapSection,
    usage: HomeUsageSection,
    todo: HomeTodoSection,
    settings: HomeSettingsSection,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeHeatmapDay {
    date: String,
    request_count: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    total_tokens: i64,
    total_cost_usd: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeHeatmapSection {
    start_date: String,
    end_date: String,
    active_days: usize,
    current_streak: usize,
    longest_streak: usize,
    total_tokens: i64,
    total_requests: i64,
    total_cost_usd: Option<f64>,
    days: Vec<HomeHeatmapDay>,
    error: Option<String>,
}

impl HomeHeatmapSection {
    fn failed(today: &str, message: String) -> Self {
        Self {
            start_date: shift_date(today, -(HEATMAP_DAYS - 1)),
            end_date: today.to_string(),
            active_days: 0,
            current_streak: 0,
            longest_streak: 0,
            total_tokens: 0,
            total_requests: 0,
            total_cost_usd: None,
            days: Vec::new(),
            error: Some(message),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeUsageSection {
    range: &'static str,
    days: i32,
    start_date: String,
    end_date: String,
    summary: UsageSummary,
    top_models: Vec<UsageModelStats>,
    error: Option<String>,
}

impl HomeUsageSection {
    fn failed(today: &str, range: HomeRange, message: String) -> Self {
        Self {
            range: range.as_str(),
            days: range.days(),
            start_date: shift_date(today, -(range.days() - 1)),
            end_date: today.to_string(),
            summary: UsageSummary::default(),
            top_models: Vec::new(),
            error: Some(message),
        }
    }
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeTodoSummary {
    today_open: usize,
    in_progress: usize,
    overdue: usize,
    total: usize,
    open: usize,
    done: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeTodoItem {
    id: String,
    date: String,
    text: String,
    status: &'static str,
    priority: &'static str,
    group_id: Option<String>,
    group_label: Option<String>,
    completed_date: Option<String>,
    position: i64,
}

impl From<&TodoItemRow> for HomeTodoItem {
    fn from(row: &TodoItemRow) -> Self {
        let record = &row.record;
        Self {
            id: record.id.clone(),
            date: record.entry_date.clone(),
            text: record.text.clone(),
            status: record.status.as_str(),
            priority: record.priority.as_str(),
            group_id: record.group_id.clone(),
            group_label: row.group_label.clone(),
            completed_date: record.completed_date.clone(),
            position: record.position,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeTodoSection {
    date: String,
    range: &'static str,
    range_days: i32,
    summary: HomeTodoSummary,
    items: Vec<HomeTodoItem>,
    error: Option<String>,
}

impl HomeTodoSection {
    fn failed(today: &str, range: HomeRange, message: String) -> Self {
        Self {
            date: today.to_string(),
            range: range.as_str(),
            range_days: range.days(),
            summary: HomeTodoSummary::default(),
            items: Vec::new(),
            error: Some(message),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeDefaultModel {
    provider: String,
    provider_name: String,
    model: String,
    variant: Option<String>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeProvidersSummary {
    total: usize,
    enabled: usize,
    connected_presets: usize,
    total_presets: usize,
    total_models: usize,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeSkillsSummary {
    total: usize,
    enabled: usize,
    errors: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeSubagentsSummary {
    max_concurrent: usize,
    max_depth: usize,
    delegation_mode: &'static str,
    builtin_count: usize,
    custom_role_count: usize,
    total_roles: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeSandboxSummary {
    mode: &'static str,
    network_access: bool,
    escalation: &'static str,
    rules_loaded: usize,
    rules_total: usize,
    rules_errors: usize,
    warning: Option<String>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeCommandsSummary {
    total: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeSettingsSection {
    default_model: Option<HomeDefaultModel>,
    providers: HomeProvidersSummary,
    mcp: McpOverview,
    skills: HomeSkillsSummary,
    subagents: HomeSubagentsSummary,
    sandbox: HomeSandboxSummary,
    commands: HomeCommandsSummary,
    errors: Vec<String>,
}

/// `/api/home` 只读路由入口。
pub(super) async fn route(request: &Request, state: Arc<ServiceState>) -> Response {
    if request.path != "/api/home" {
        return Response::error(404, "not found");
    }
    if request.method != "GET" {
        return Response::error(405, "method not allowed");
    }
    let range = match HomeRange::parse(
        request.query.get("range").map(String::as_str),
        request.query.get("usageRange").map(String::as_str),
    ) {
        Ok(range) => range,
        Err(message) => return Response::error(422, &message),
    };

    match tokio::task::spawn_blocking(move || build_home_response(&state, range)).await {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(target: "lx::settings", %error, "home overview task failed");
            Response::error(500, "home overview task failed")
        }
    }
}

fn build_home_response(state: &ServiceState, range: HomeRange) -> Response {
    let today = today_date();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);

    let mut settings_errors = Vec::new();
    let raw_ai = match load_ai(&super::ai_path(state)) {
        Ok(Some(settings)) => settings,
        Ok(None) => AiSettings::empty(),
        Err(error) => {
            settings_errors.push(format!("ai config: {error}"));
            AiSettings::empty()
        }
    };
    let connect = match load_connect(&super::connect_path(state)) {
        Ok(Some(settings)) => settings,
        Ok(None) => ConnectSettings::default(),
        Err(error) => {
            settings_errors.push(format!("connect config: {error}"));
            ConnectSettings::default()
        }
    };
    let runtime_ai = merge_runtime_ai_settings(&raw_ai, &connect);

    let (heatmap, usage, todo) = match Database::open(&state.db_path()) {
        Ok(db) => {
            let _ = db.sync_usage_provider_names(&runtime_ai.provider_name_map());
            let _ = db.backfill_usage_costs(&runtime_ai);
            // 非阻塞触发后台增量同步，首屏直接读 SQLite 立即返回。
            crate::usage_external::trigger_background_sync(state.db_path(), false);
            (
                build_heatmap(&db, &today, now_ms),
                build_usage(&db, &today, now_ms, range),
                build_todo(&db, &today, range),
            )
        }
        Err(error) => {
            tracing::warn!(target: "lx::settings", %error, "home overview database open failed");
            let message = format!("database unavailable ({})", error.code());
            (
                HomeHeatmapSection::failed(&today, message.clone()),
                HomeUsageSection::failed(&today, range, message.clone()),
                HomeTodoSection::failed(&today, range, message),
            )
        }
    };

    let settings = build_settings(state, &raw_ai, &connect, &runtime_ai, settings_errors);
    let payload = HomeOverviewResponse {
        date: today,
        range: range.as_str(),
        usage_range: range.as_str(),
        syncing: crate::usage_external::is_syncing(),
        heatmap,
        usage,
        todo,
        settings,
    };
    match serde_json::to_string(&payload) {
        Ok(body) => Response::json(200, body),
        Err(error) => Response::error(500, &format!("failed to serialize home payload: {error}")),
    }
}

fn build_heatmap(db: &Database, today: &str, now_ms: i64) -> HomeHeatmapSection {
    let start_date = shift_date(today, -(HEATMAP_DAYS - 1));
    // 查询起点放宽 1 天避免边界时区裁切，拿到按 localtime 分桶的结果后再按日期键精确裁剪。
    let start_ms = db
        .local_day_start_ms(&start_date)
        .ok()
        .flatten()
        .map(|ms| ms.saturating_sub(ONE_DAY_MS))
        .unwrap_or_else(|| now_ms.saturating_sub(i64::from(HEATMAP_DAYS + 1) * ONE_DAY_MS));
    let query = UsageQuery {
        start_time_ms: Some(start_ms),
        end_time_ms: Some(now_ms),
        ..UsageQuery::default()
    };
    let series = match db.usage_series(&query, UsageGranularity::Day) {
        Ok(series) => series,
        Err(error) => return HomeHeatmapSection::failed(today, error.to_string()),
    };

    let mut days = Vec::new();
    let mut total_tokens = 0i64;
    let mut total_requests = 0i64;
    let mut total_cost = 0.0f64;
    let mut has_cost = false;

    for point in series {
        if point.date.as_str() < start_date.as_str() || point.date.as_str() > today {
            continue;
        }
        let day_tokens = point.input_tokens.saturating_add(point.output_tokens);
        total_tokens = total_tokens.saturating_add(day_tokens);
        total_requests = total_requests.saturating_add(point.request_count);
        if let Some(cost) = point.total_cost_usd {
            total_cost += cost;
            has_cost = true;
        }
        days.push(HomeHeatmapDay {
            date: point.date,
            request_count: point.request_count,
            input_tokens: point.input_tokens,
            output_tokens: point.output_tokens,
            cache_read_tokens: point.cache_read_tokens,
            cache_write_tokens: point.cache_write_tokens,
            total_tokens: day_tokens,
            total_cost_usd: point.total_cost_usd,
        });
    }

    let active_dates: HashSet<&str> = days
        .iter()
        .filter(|day| day.request_count > 0 || day.total_tokens > 0)
        .map(|day| day.date.as_str())
        .collect();
    let active_days = active_dates.len();
    let (current_streak, longest_streak) = compute_streaks(&start_date, today, &active_dates);

    HomeHeatmapSection {
        start_date,
        end_date: today.to_string(),
        active_days,
        current_streak,
        longest_streak,
        total_tokens,
        total_requests,
        total_cost_usd: has_cost.then_some(total_cost),
        days,
        error: None,
    }
}

fn compute_streaks(start_date: &str, end_date: &str, active: &HashSet<&str>) -> (usize, usize) {
    let mut longest = 0usize;
    let mut run = 0usize;
    let mut day = start_date.to_string();
    // 最多遍历 4000 天作为安全边界，防止异常日期格式导致死循环。
    for _ in 0..4000 {
        if day.as_str() > end_date {
            break;
        }
        if active.contains(day.as_str()) {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
        let next = shift_date(&day, 1);
        if next == day {
            break;
        }
        day = next;
    }

    // 今天尚未产生调用时允许从昨天继续计算当前连续天数，避免清晨打开页面立即归零。
    let mut current = 0usize;
    let anchor = if active.contains(end_date) {
        Some(end_date.to_string())
    } else {
        let yesterday = shift_date(end_date, -1);
        active.contains(yesterday.as_str()).then_some(yesterday)
    };
    if let Some(mut cursor) = anchor {
        while cursor.as_str() >= start_date && active.contains(cursor.as_str()) {
            current += 1;
            let prev = shift_date(&cursor, -1);
            if prev == cursor {
                break;
            }
            cursor = prev;
        }
    }
    (current, longest)
}

fn build_usage(db: &Database, today: &str, now_ms: i64, range: HomeRange) -> HomeUsageSection {
    let days = range.days();
    let start_date = shift_date(today, -(days - 1));
    let start_ms = db
        .local_day_start_ms(&start_date)
        .ok()
        .flatten()
        .unwrap_or_else(|| now_ms.saturating_sub(i64::from(days - 1) * ONE_DAY_MS));
    let query = UsageQuery {
        start_time_ms: Some(start_ms),
        end_time_ms: Some(now_ms),
        ..UsageQuery::default()
    };

    let summary = match db.usage_summary(&query) {
        Ok(summary) => summary,
        Err(error) => return HomeUsageSection::failed(today, range, error.to_string()),
    };
    let mut top_models = match db.usage_model_stats(&query) {
        Ok(models) => models,
        Err(error) => return HomeUsageSection::failed(today, range, error.to_string()),
    };
    top_models.truncate(HOME_TOP_MODEL_LIMIT);

    HomeUsageSection {
        range: range.as_str(),
        days,
        start_date,
        end_date: today.to_string(),
        summary,
        top_models,
        error: None,
    }
}

fn build_todo(db: &Database, today: &str, range: HomeRange) -> HomeTodoSection {
    let days = range.days();
    let start_date = shift_date(today, -(days - 1));
    let home = match db.query_todo_home(today, HOME_TODO_ITEM_LIMIT) {
        Ok(home) => home,
        Err(error) => return HomeTodoSection::failed(today, range, error.to_string()),
    };
    let range_filter = TodoFilter {
        start_date: Some(start_date.clone()),
        end_date: Some(today.to_string()),
        ..TodoFilter::default()
    };
    let overview_summary = match db.query_todo_summary(&range_filter, today) {
        Ok(summary) => summary,
        Err(error) => return HomeTodoSection::failed(today, range, error.to_string()),
    };
    let items = match range {
        HomeRange::Today => home.items,
        HomeRange::Days7 | HomeRange::Days30 => {
            match db.query_todo_open_in_range(&start_date, today, HOME_TODO_ITEM_LIMIT) {
                Ok(rows) => rows,
                Err(error) => return HomeTodoSection::failed(today, range, error.to_string()),
            }
        }
    };

    let in_progress = match range {
        HomeRange::Today => home.in_progress,
        HomeRange::Days7 | HomeRange::Days30 => overview_summary.in_progress,
    };

    HomeTodoSection {
        date: today.to_string(),
        range: range.as_str(),
        range_days: days,
        summary: HomeTodoSummary {
            today_open: home.today_open,
            in_progress,
            overdue: home.overdue,
            total: overview_summary.total,
            open: overview_summary.open,
            done: overview_summary.done,
        },
        items: items.iter().map(HomeTodoItem::from).collect(),
        error: None,
    }
}

fn build_settings(
    state: &ServiceState,
    raw_ai: &AiSettings,
    connect: &ConnectSettings,
    runtime_ai: &AiSettings,
    mut errors: Vec<String>,
) -> HomeSettingsSection {
    let presets = all_presets();
    let connected_presets = presets
        .iter()
        .filter(|spec| {
            resolve_preset_connection_source(spec, connect.providers.get(spec.id)).is_some()
        })
        .count();

    let total_providers = runtime_ai.providers.len();
    let enabled_providers = runtime_ai
        .enabled_providers
        .iter()
        .map(String::as_str)
        .filter(|id| runtime_ai.providers.contains_key(*id))
        .collect::<HashSet<&str>>()
        .len();
    let total_models: usize = runtime_ai
        .providers
        .values()
        .map(|provider| provider.models.len())
        .sum();

    let default_model = runtime_ai
        .default_model
        .as_ref()
        .or(raw_ai.default_model.as_ref())
        .map(|selection| {
            let provider_name = runtime_ai
                .providers
                .get(&selection.provider)
                .map(|provider| provider.name.trim())
                .filter(|name| !name.is_empty())
                .unwrap_or(selection.provider.as_str())
                .to_string();
            HomeDefaultModel {
                provider: selection.provider.clone(),
                provider_name,
                model: selection.model.clone(),
                variant: selection.variant.clone(),
            }
        });

    let mcp = match super::mcp::overview(state) {
        Ok((overview, mcp_errors)) => {
            errors.extend(mcp_errors);
            overview
        }
        Err(error) => {
            errors.push(format!("mcp: {error}"));
            McpOverview::default()
        }
    };

    let skills = match super::skills::catalog_readonly(state) {
        Ok(snapshot) => {
            if let Some(config_error) = snapshot.config_error {
                errors.push(format!("skills config: {config_error}"));
            }
            let mut active_by_name: HashMap<&str, bool> = HashMap::new();
            for entry in &snapshot.entries {
                if entry.shadowed_by.is_some() {
                    continue;
                }
                active_by_name
                    .entry(entry.name.as_str())
                    .and_modify(|enabled| *enabled = *enabled || entry.enabled)
                    .or_insert(entry.enabled);
            }
            let total = active_by_name.len();
            let enabled = active_by_name.values().filter(|enabled| **enabled).count();
            HomeSkillsSummary {
                total,
                enabled,
                errors: snapshot.errors.len(),
            }
        }
        Err(error) => {
            errors.push(format!("skills: {error}"));
            HomeSkillsSummary::default()
        }
    };

    let subagents_section = match super::subagents::load_section(state) {
        Ok(section) => section,
        Err(error) => {
            errors.push(format!("subagents: {error}"));
            SubagentsSection::default()
        }
    };
    let builtin_count = BaseRole::ALL.len();
    let custom_role_count = subagents_section.roles.len();
    let subagents = HomeSubagentsSummary {
        max_concurrent: subagents_section.max_concurrent,
        max_depth: subagents_section.max_depth,
        delegation_mode: subagents_section.delegation_mode.as_str(),
        builtin_count,
        custom_role_count,
        total_roles: builtin_count + custom_role_count,
    };

    let sandbox = match super::sandbox::snapshot(state) {
        Ok(snapshot) => {
            if let Some(ref warning) = snapshot.warning {
                errors.push(format!("sandbox config: {warning}"));
            }
            HomeSandboxSummary {
                mode: snapshot.settings.mode.as_str(),
                network_access: snapshot.settings.network_access,
                escalation: snapshot.settings.escalation.as_str(),
                rules_loaded: snapshot.rules.loaded_files,
                rules_total: snapshot.rules.total_files,
                rules_errors: snapshot.rules.errors.len(),
                warning: snapshot.warning,
            }
        }
        Err(error) => {
            errors.push(format!("sandbox: {error}"));
            let default = SandboxSettings::default();
            HomeSandboxSummary {
                mode: default.mode.as_str(),
                network_access: default.network_access,
                escalation: default.escalation.as_str(),
                rules_loaded: 0,
                rules_total: 0,
                rules_errors: 0,
                warning: Some(error),
            }
        }
    };

    let commands = HomeCommandsSummary {
        total: state.commands().len(),
    };

    HomeSettingsSection {
        default_model,
        providers: HomeProvidersSummary {
            total: total_providers,
            enabled: enabled_providers,
            connected_presets,
            total_presets: presets.len(),
            total_models,
        },
        mcp,
        skills,
        subagents,
        sandbox,
        commands,
        errors,
    }
}

#[cfg(test)]
mod tests;

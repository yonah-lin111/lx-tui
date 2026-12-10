# OpenCode Go 会话请求头修复设计（Fix OpenCode Go Session Headers）

> 状态：已完成（已自审补测、通过自动化校验并合并至 `dev`；待用户手工 TUI 验收）
> 关联任务清单：`docs/feature/fix-opencode-go-session-headers/task.md`
> 参考实现：`/Users/yonah/projects/agent/opencode-v2`（`packages/core/src/session/model-request.ts`、`packages/core/src/session/affinity.ts`、`packages/core/src/generate.ts`、`services/site/src/docs/content/console/go.mdx`）

---

## 1. 背景与根因分析

### 1.1 复现现场

在 `lx-tui` 中选择内置 `opencode-go` 供应商模型发起对话时，服务端直接返回 HTTP 400 并中止当前轮次：

```text
◆ Failed
  └─ tool calls not supported by endpoint · http 400 · {"type":"error","error":{"type":"MissingSessionID","message":"Request is missing x-opencode-session and cannot be routed efficiently. Please see https://opencod…[truncated]
```

### 1.2 根因定位（基于 `lx-tui` 与 `opencode-v2` 源码核验）

1. **OpenCode Go 网关契约要求**（`opencode-v2/services/site/src/docs/content/console/go.mdx:76-82`）：
   - 客户端需设置自有 `User-Agent`（例如 `lx-tui/<version>`），而非通用 SDK/HTTP 库默认 UA；
   - 每次会话请求必须在 HTTP Header 中携带稳定的 `x-opencode-session` 以支持路由与 prompt caching；
   - 在 `opencode-v2/packages/core/src/session/model-request.ts:319-332` 中，所有会话请求（主对话、subagent、compaction、generate、title）均统一注入：
     - `x-opencode-session`：会话亲和 ID（`session.parentID ?? session.fork?.sessionID ?? session.id`，见 `affinity.ts:7-8`）
     - `x-opencode-session-id`：当前会话真实 ID（`session.id`）
     - `x-opencode-parent-session-id`：父会话 ID（仅子会话存在 `parentID` 时发送）
     - `x-opencode-client`：客户端标识
     - `User-Agent`：客户端 UA
   - 对于无持久会话的独立调用（`opencode-v2/packages/core/src/generate.ts:175-182`），亦会生成临时 ID 填充 `x-opencode-session`，避免网关拒绝。

2. **`lx-tui` 现状缺陷**：
   - **未发送 `x-opencode-*` 会话头**：`lx-tui` 所有 LLM 流式请求均收敛在 `src/chat/client/mod.rs::run_stream_with_log`（193 行）。该函数已持有 `log: &StreamLog`（包含 `session_id: Option<String>` 与 `parent_session: Option<String>`）、`request.model.provider`、`base_url` 以及当次生成的 `request_id`，但这些信息目前仅用于 `tracing` 日志、`PayloadCapture` 与 `usage_recorder`，从未注入 `TransportRequest.headers`。
   - **未设置 `User-Agent`**：`src/chat/client/mod.rs::build_http_client`（137-149 行）与 `src/config/ai/verify.rs::build_client`（139-146 行）均未调用 `.user_agent(...)`（而仓内 `oauth/mod.rs:415`、`web_search/client.rs:46`、`settings/agents/remote.rs:135` 均统一使用 `lx-tui/<version>`）。
   - **附带现象说明（不在本次改动范围内）**：报错前缀 `tool calls not supported by endpoint` 来自 `src/chat/client/mod.rs::http_error_code`（406-416 行）——只要 `tools_requested == true` 且状态码命中 `400 | 404 | 405 | 415 | 422 | 501` 就会统一附加该前缀。按边界确认，本次不改动 `http_error_code`。

---

## 2. Grill Me 边界确认记录

| 编号 | 决策主题 | 已确认结论 |
| --- | --- | --- |
| D1 | 请求头注入范围 | 仅对命中的 OpenCode 请求（`provider` 为 `opencode-go` / `opencode`，或 `base_url` 主机名为 `opencode.ai` / `*.opencode.ai`）注入 `x-opencode-*` 头；同时全局为 `chat/client` 的 `reqwest::Client` 设置 `User-Agent: lx-tui/<version>`。 |
| D2 | 注入头集合与回退规则 | 对齐 `opencode-v2` 会话亲和语义：注入 `x-opencode-session`（`parent_session -> session_id -> request_id`）、`x-opencode-session-id`（`session_id -> request_id`）、`x-opencode-parent-session-id`（仅 `parent_session` 非空时）、`x-opencode-client: lx-tui`。 |
| D3 | `http_error_code` 错误归类 | 保持现状不修改，避免扩大改动面与影响既有错误分类测试。 |
| D4 | 外围项（`verify.rs` 与目录） | 同步为 `src/config/ai/verify.rs::build_client` 补齐 `User-Agent: lx-tui/<version>`；不改动 `presets_catalog.json` 与模型级 `baseUrl` 结构。 |

---

## 3. 总体架构与核心数据流

所有 9 处 LLM 调用入口（主对话 `stream_start.rs`、子代理 `subagent/launch.rs`、标题 `title.rs`、压缩 `compact.rs` / `cli/session/ops.rs`、`/btw` `btw/run.rs`、Recap `recap.rs`、无头执行 `exec/runner.rs`、LLM Hooks `hooks/llm_runner.rs`）均统一经过 `chat::client::run_stream_with_log`：

```text
Caller (chat / subagent / title / compact / btw / recap / exec / hooks)
  │  passes: transport_kind, base_url, api_key, request (with model.provider), log (&StreamLog)
  ▼
src/chat/client/mod.rs :: run_stream_with_log()
  ├─ 1. request_id = logging::new_request_id()
  ├─ 2. mut built = transport::build_request(transport_kind, base_url, api_key, &request)?
  ├─ 3. headers::apply_provider_headers(&mut built, &request.model.provider, base_url, log, &request_id)
  │       ├─ is_opencode_target(provider, base_url)?
  │       │     ├─ false -> no-op (non-OpenCode providers unaffected)
  │       │     └─ true  -> upsert:
  │       │                  x-opencode-session           = parent_session | session_id | request_id
  │       │                  x-opencode-session-id        = session_id | request_id
  │       │                  x-opencode-parent-session-id = parent_session (only if non-empty)
  │       │                  x-opencode-client            = "lx-tui"
  │       └─ built.headers updated BEFORE retry loop & PayloadCapture::start
  ▼
stream_once() -> PayloadCapture::start(&built.headers) -> stream_once_inner()
  ├─ client = shared_http_client() / build_http_client(false)  [default User-Agent: lx-tui/<version>]
  ├─ POST built.url with Accept: text/event-stream, Content-Type: application/json, &built.headers
  └─ retries reuse the exact same `built` (same stable x-opencode-session across retries)
```

### 设计亮点与不变量

1. **单一收敛点，零调用方侵入**：在 `run_stream_with_log` 中紧随 `transport::build_request` 之后统一补头，覆盖全部 9 个调用路径以及全部 5 种传输协议（`openai` / `openai-compatible` / `openai-responses` / `anthropic` / `google`），不修改 `ChatRequest` / `StreamLog` / `transport::build_request` 对外签名。
2. **重试一致性**：`built` 在重试 `loop` 外部构造一次，因此在零输出重试期间（哪怕是无会话调用回退到 `request_id`），同一轮请求的多次重试携带完全一致的 `x-opencode-session`。
3. **可观测性闭环**：`apply_provider_headers` 在 `PayloadCapture::start` 之前执行，且在 `src/logging/redact.rs::HEADER_WHITELIST` 放行 4 个非敏感 `x-opencode-*` 头，确保开启 payload 日志时可直接核查实际发出的会话路由头，同时 `Authorization` / `x-api-key` 依然保持 `[redacted]`。
4. **严格域名判定防误匹配**：通过 `reqwest::Url::parse(base_url)` 解析 `host_str()` 并按小写精确匹配 `host == "opencode.ai" || host.ends_with(".opencode.ai")`，避免子串匹配误命中 `notopencode.ai` 或 `opencode.ai.evil.com`。

---

## 4. 分模块详细设计与关键代码

### 4.1 新增子模块：`src/chat/client/headers.rs`

`src/chat/client/mod.rs` 当前已 970 行，将 OpenCode 头判定与注入逻辑独立为 `src/chat/client/headers.rs`（约 80 行），保持职责单一且不膨胀 `mod.rs`。

```rust
//! 供应商级请求头与客户端标识（User-Agent、OpenCode 会话亲和头）。

use super::StreamLog;
use crate::chat::transport::TransportRequest;

/// 统一客户端 User-Agent（与 oauth / web_search / remote 客户端一致）。
pub(super) const CLIENT_USER_AGENT: &str = concat!("lx-tui/", env!("CARGO_PKG_VERSION"));

/// OpenCode 网关识别的客户端名称。
const OPENCODE_CLIENT_NAME: &str = "lx-tui";

/// 判断目标请求是否发往 OpenCode（内置 `opencode-go` / `opencode` 或 `opencode.ai` 域名）。
pub(super) fn is_opencode_target(provider: &str, base_url: &str) -> bool {
    let provider = provider.trim();
    if provider.eq_ignore_ascii_case("opencode-go") || provider.eq_ignore_ascii_case("opencode") {
        return true;
    }
    let Ok(url) = reqwest::Url::parse(base_url.trim()) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    host.eq_ignore_ascii_case("opencode.ai")
        || host
            .to_ascii_lowercase()
            .ends_with(".opencode.ai")
}

/// 为命中的 OpenCode 请求注入会话亲和与客户端头。
///
/// 对齐 `opencode-v2` 的 `SessionModelRequest.prepare` 语义：
/// - `x-opencode-session`：优先 `parent_session`（子代理复用父会话缓存与路由亲和），
///   其次 `session_id`，无会话调用回退为当次 `request_id`；
/// - `x-opencode-session-id`：当前会话 `session_id`，无会话调用回退为 `request_id`；
/// - `x-opencode-parent-session-id`：仅子代理（存在非空 `parent_session`）时发送；
/// - `x-opencode-client`：固定 `"lx-tui"`。
pub(super) fn apply_provider_headers(
    built: &mut TransportRequest,
    provider: &str,
    base_url: &str,
    log: &StreamLog,
    request_id: &str,
) {
    if !is_opencode_target(provider, base_url) {
        return;
    }
    let parent_session = log
        .parent_session
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let session_id = log
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let affinity = parent_session.or(session_id).unwrap_or(request_id);
    let effective_session_id = session_id.unwrap_or(request_id);

    upsert_header(&mut built.headers, "x-opencode-session", affinity);
    upsert_header(
        &mut built.headers,
        "x-opencode-session-id",
        effective_session_id,
    );
    if let Some(parent) = parent_session {
        upsert_header(&mut built.headers, "x-opencode-parent-session-id", parent);
    }
    upsert_header(&mut built.headers, "x-opencode-client", OPENCODE_CLIENT_NAME);
}

/// 按 ASCII 忽略大小写覆盖或追加请求头，避免重复键。
fn upsert_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    if let Some((_, existing)) = headers
        .iter_mut()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
    {
        *existing = value.to_string();
    } else {
        headers.push((name.to_string(), value.to_string()));
    }
}
```

### 4.2 修改 `src/chat/client/mod.rs`

1. 声明子模块 `mod headers;`（紧跟 `mod retry;`）。
2. 在 `build_http_client`（137-149 行）增加 `.user_agent(headers::CLIENT_USER_AGENT)`：

```rust
fn build_http_client(pooled: bool) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .tcp_keepalive(Some(TCP_KEEPALIVE))
        .pool_idle_timeout(Some(POOL_IDLE_TIMEOUT))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(headers::CLIENT_USER_AGENT);
    if !pooled {
        builder = builder.pool_max_idle_per_host(0);
    }
    builder
        .build()
        .map_err(|error| format!("client build failed: {error}"))
}
```

3. 在 `run_stream_with_log`（205 行附近）将 `built` 改为 `mut built` 并调用 `headers::apply_provider_headers`：

```rust
    let mut built = match transport::build_request(transport_kind, base_url, api_key, &request) {
        Ok(built) => built,
        Err(code) => {
            // ... 原有错误处理不变 ...
        }
    };
    headers::apply_provider_headers(
        &mut built,
        &request.model.provider,
        base_url,
        log,
        &request_id,
    );
```

### 4.3 修改 `src/config/ai/verify.rs`

在 `build_client`（139-146 行）补充 `User-Agent`：

```rust
fn build_client(timeout: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("lx-tui/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| format!("http client init failed: {error}"))
}
```

### 4.4 修改 `src/logging/redact.rs`

在 `HEADER_WHITELIST`（6-15 行）放行 4 个非敏感 OpenCode 路由头（按字母序排列）：

```rust
const HEADER_WHITELIST: [&str; 12] = [
    "accept",
    "anthropic-beta",
    "anthropic-version",
    "content-type",
    "openai-beta",
    "user-agent",
    "x-goog-api-client",
    "x-opencode-client",
    "x-opencode-parent-session-id",
    "x-opencode-session",
    "x-opencode-session-id",
    "x-stainless-lang",
];
```

---

## 5. 测试设计

### 5.1 单元测试与本地 Mock HTTP 测试（新增 `src/chat/client/tests/headers.rs` 并在 `src/chat/client/tests/mod.rs` 注册）

1. **目标匹配边界单测**：
   - `provider = "opencode-go"` / `"opencode"`（含大小写与空白）+ 任意本地 mock URL → 返回 `true`；
   - `provider = "custom"` + `base_url = "https://opencode.ai/inference/go/openai/v1"` / `"https://api.opencode.ai/v1"` → 返回 `true`；
   - `provider = "openai"` + `base_url = "https://api.openai.com/v1"` → 返回 `false`；
   - 域名防伪造：`https://evilopencode.ai/v1`、`https://opencode.ai.evil.com/v1`、非法 URL → 返回 `false`。
2. **会话亲和与回退单测**：
   - 主会话（`session_id = Some("ses_main")`, `parent_session = None`）：`x-opencode-session = ses_main`，`x-opencode-session-id = ses_main`，不发送 `x-opencode-parent-session-id`，`x-opencode-client = lx-tui`；
   - 子代理会话（`session_id = Some("ses_child")`, `parent_session = Some("ses_parent")`）：`x-opencode-session = ses_parent`，`x-opencode-session-id = ses_child`，`x-opencode-parent-session-id = ses_parent`，`x-opencode-client = lx-tui`；
   - 无会话调用（`session_id = None`, `parent_session = None` 或纯空白）：`x-opencode-session` 与 `x-opencode-session-id` 均回退为非空 `request_id`，不发送 `x-opencode-parent-session-id`。
3. **Mock HTTP 端到端断言（复用 `spawn_mock`）**：
   - `opencode-go`（`openai-compatible` 与 `openai-responses` 两种传输协议）发出真实 HTTP 请求时，mock server 捕获的 raw headers 包含正确的 `user-agent: lx-tui/<version>`、`x-opencode-session`、`x-opencode-session-id`、`x-opencode-client`（以及子代理场景的 `x-opencode-parent-session-id`）；
   - 非 OpenCode provider（如 `openai`）发出请求时，mock server 捕获到 `user-agent: lx-tui/<version>`，且**不包含**任何 `x-opencode-*` header。
4. **日志脱敏单测（`src/logging/redact.rs` 现有测试或子测试）**：
   - 断言 `redacted_headers` 保留 `x-opencode-session` / `x-opencode-session-id` / `x-opencode-parent-session-id` / `x-opencode-client` 明文值，同时 `authorization` 仍被脱敏为 `[redacted]`。

---

## 6. 风险与回滚

- **风险评估**：极低。
  - 非 OpenCode 供应商仅新增标准 `User-Agent: lx-tui/<version>`（与 `oauth` / `web_search` 一致），不附加任何 `x-opencode-*` 头；
  - 不涉及数据库 schema、持久化配置格式或 UI 状态变更；
  - 若未来 OpenCode Go 网关新增其他强制头（如 `x-opencode-project`），可在 `src/chat/client/headers.rs` 单点扩展。
- **回滚策略**：直接回退 `headers.rs` 与 3 处单行调用即可完全恢复。

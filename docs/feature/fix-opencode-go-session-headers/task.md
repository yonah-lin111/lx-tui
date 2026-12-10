# 实施任务清单（Task Breakdown）

> 状态：已完成（T1–T7 已实现、自审补测并合并至 `dev`；待 T8 手工 TUI 验收）
> 对应设计文档：`docs/feature/fix-opencode-go-session-headers/design.md`
> 执行原则：先审后写；生产代码禁止 `unwrap()` / `expect()`；先补复现/断言测试或与实现同步验证；改完执行定向与必要回归校验。

---

## Phase 1：OpenCode 请求头与客户端 User-Agent 实现

- [x] **T1. 新增 `src/chat/client/headers.rs`**
  - 定义 `CLIENT_USER_AGENT`（`concat!("lx-tui/", env!("CARGO_PKG_VERSION"))`）与 `OPENCODE_CLIENT_NAME`（`"lx-tui"`）。
  - 实现 `is_opencode_target(provider: &str, base_url: &str) -> bool`：
    - `provider` 忽略大小写与前后空白匹配 `"opencode-go"` / `"opencode"`；
    - 或通过 `reqwest::Url::parse` 解析 `base_url`，`host_str()` 忽略大小写匹配 `"opencode.ai"` 或 `".opencode.ai"` 后缀。
  - 实现 `apply_provider_headers(built: &mut TransportRequest, provider: &str, base_url: &str, log: &StreamLog, request_id: &str)` 与大小写不敏感的 `upsert_header`：
    - 仅在 `is_opencode_target` 为 `true` 时注入；
    - `x-opencode-session`：`parent_session -> session_id -> request_id`；
    - `x-opencode-session-id`：`session_id -> request_id`；
    - `x-opencode-parent-session-id`：仅当 `parent_session` 存在且非空时注入；
    - `x-opencode-client`：固定 `"lx-tui"`。

- [x] **T2. 接入 `src/chat/client/mod.rs`**
  - 引入 `mod headers;`。
  - 在 `build_http_client(pooled: bool)` 中设置 `.user_agent(headers::CLIENT_USER_AGENT)`。
  - 在 `run_stream_with_log` 中将 `built` 改为 `mut built`，紧随 `transport::build_request(...)` 之后（重试循环与 `PayloadCapture::start` 之前）调用 `headers::apply_provider_headers(&mut built, &request.model.provider, base_url, log, &request_id)`。

- [x] **T3. 同步 `src/config/ai/verify.rs` 的 `User-Agent`**
  - 在 `build_client(timeout: Duration)` 中增加 `.user_agent(concat!("lx-tui/", env!("CARGO_PKG_VERSION")))`。

- [x] **T4. 更新 `src/logging/redact.rs` 请求头白名单**
  - 在 `HEADER_WHITELIST` 中加入 `"x-opencode-client"`、`"x-opencode-parent-session-id"`、`"x-opencode-session"`、`"x-opencode-session-id"`，确保 payload 诊断日志保留路由头明文而不影响密钥脱敏。

---

## Phase 2：单元测试与 Mock HTTP 验证

- [x] **T5. 新增 `src/chat/client/tests/headers.rs` 并在 `src/chat/client/tests/mod.rs` 注册**
  - 覆盖 `is_opencode_target` 的正反例（`opencode-go`、`opencode`、`https://opencode.ai/...`、`https://api.opencode.ai/...`、普通第三方 provider、防域名伪造 `evilopencode.ai` / `opencode.ai.evil.com`、非法 URL）。
  - 覆盖 `apply_provider_headers` 的主会话、子代理（`parent_session` 亲和）、无会话回退（`request_id`）、空白字符串清洗、重复头去重覆盖。
  - 使用 `spawn_mock` 进行真实本地 HTTP 请求断言：
    - `opencode-go`（`openai-compatible` 与 `openai-responses`）携带 `user-agent: lx-tui/<version>` 及全部预期 `x-opencode-*` 头；
    - 子代理请求携带 `x-opencode-session: <parent>`、`x-opencode-session-id: <child>`、`x-opencode-parent-session-id: <parent>`；
    - 非 OpenCode 请求携带 `user-agent: lx-tui/<version>` 且不携带任何 `x-opencode-*` 头。

- [x] **T6. 补充 `src/logging/redact.rs` 白名单单测**
  - 验证 4 个 `x-opencode-*` 头在 `redacted_headers` 中保留原值，且 `authorization` 仍被替换为 `[redacted]`。

---

## Phase 3：自动化校验与手工验收

- [x] **T7. 自动化校验**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - 定向测试：`cargo test chat::client`、`cargo test logging::redact`、`cargo test config::ai::verify`

- [ ] **T8. 用户手工 TUI 验证（`cargo run`）**
  - 在 `lx` 面板选择内置 `opencode-go` 供应商模型（如 `kimi-k3.1-pro`、`gpt-6-luna`）发送对话，确认不再出现 `MissingSessionID` 400 错误并可正常流式返回（含工具调用与多轮续聊）。
  - 触发子代理或 `/compact` / 自动标题生成，确认辅助请求同样不再报错。

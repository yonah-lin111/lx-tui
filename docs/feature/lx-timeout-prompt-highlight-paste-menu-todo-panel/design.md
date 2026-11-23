# LX 请求超时治理、模板字段高亮、选区包裹右键菜单与 Todo `@` 命令面板对齐：详细设计方案

> 状态：**已完成全部实现与验证（位于 `.worktrees/lx-timeout-prompt-highlight-paste-menu-todo-panel`，待用户确认是否合并至 `dev`）**
>
> 关联文档：
> - 任务清单：`docs/feature/lx-timeout-prompt-highlight-paste-menu-todo-panel/task.md`
> - 项目规范：`docs/standards/code-writing-standards.md`、`docs/standards/project-directory-structure.md`、`docs/standards/tui-design-requirements.md`
> - 参考实现：`codex-main`、`opencode-dev`、`openclaude-main`；折叠粘贴设计 `docs/feature/folded-long-paste/design.md`；命令面板样式 `docs/feature/lx-command-panel-style/design.md`

---

## 0. 已确认的需求边界（Grill Me 决议汇总）

| 编号 | 议题 | 已确认结论 |
|---|---|---|
| D1 | 需求一「参考主 agent 的请求超时逻辑」的参考对象 | **选 A + 深度对齐 Codex**：参考主流开源 Agent（重点对齐 `codex-main`）：共享连接池 + 断连重试强制绕过旧连接池、`first_byte_timeout = idle_timeout`（解除 60s 硬下限，默认 300s）、常规重试上限 `MAX_RETRIES = 5` / 超时 `MAX_TIMEOUT_RETRIES = 3`、Codex 快启动退避 `200ms`（±10% 抖动；断连 `2s→30s`）、精确遵循服务端 `Retry-After` deadline、扩展不可重试终态语义错误，以及在 `lx` 加载行实时呈现 Codex 同款 `Reconnecting... k/N` / `Server is busy, reconnecting k/N` 状态提示。 |
| D2 | 需求二 `&&&` / `+++` 内 `- xxx:` 高亮范围与配色 | **选 B + 仅预设字段 + `-` 同色 + 8 字段高对比分色**：在 `&&&` 和 `+++` 块内（围栏代码块外）**任意缩进层级**均生效，**仅高亮 8 个内置预设字段（含前缀 `- ` 与半角 `:` / 全角 `：`）**；采用 8 色 256 色调色板（无 `BOLD`、无 `Rgb`，避开 `# Heading` 黄、`{title:}` 青、`&&&` 粉 `218`、`+++` 品红与引用色，保证任意模板内相邻行色相高对比）：`Reference` 青绿 `Indexed(73)`、`Location` 暖杏橙 `Indexed(215)`、`Description` 矢车菊蓝 `Indexed(111)`、`Reproduction` 珊瑚红 `Indexed(203)`、`Requirements` 柔草绿 `Indexed(114)`、`Expectations` 淡奶金 `Indexed(222)`、`Goal` 干玫瑰粉 `Indexed(175)`、`Notes` 淡紫 `Indexed(183)`。普通子列表 `- ` 仍保持 `ListBullet` 黄加粗。 |
| D3 | 需求三右键 `[Pasted xxx n line]` 的「移除」语义 | **选 A**：**移除包裹标签（解包还原原文）**——剥离 `<pasted-*>` 标签并以反转义后的原始正文原地替换，单步可 `Ctrl+Z` 撤销，无需二次确认。 |
| D4 | 需求三选中文字右键菜单的条目与 Prompt 原菜单共存策略 | **选 A + `Fold` 文案**：**语境切换菜单**。命中 `[Pasted ...]` 芯片时仅弹 `Folded` → `Remove tag`；存在有效文字选区时仅弹 `Fold` → `Fold as text` / `Fold as code` / `Fold as log`（不使用 `Paste`/`Pasted` 文案，不含 `Paste raw`）；无选区且未命中芯片时 Prompt 保持原页菜单、`lx` 保持原行为。 |
| D5 | 需求四 Todo `@` 命令面板候选范围 | **选 A**：聚焦 Todo 类型（保留行首 `@` 触发与 `<type>: ` 插入语义），不接入文件/refDir/Skills/MCP 异步扫描；全面复用 `command_panel` 样式与键鼠交互。 |
| D6 | 需求四 Todo `@` 命令面板顶栏 Tab 结构 | **选 A1**：顶栏与参考图同构，显示 `@Command  All · Built-in · Custom` 三个分类 Tab，支持 `←`/`→` 与鼠标点击切换 Tab，底栏显示 `↔ tab · ↑↓ select · ↵ confirm · esc close`。 |
| D7 | 补充需求五：连续列表排版可读性优化 | **保留 A（列表续行悬挂缩进）+ C（英文 ASCII 词边界软折），不插入列表项间虚拟空行，Prompt 与 `lx` 输入框统一生效**：① 无序/有序/任务列表项续行悬挂缩进（纯空白留白，不画竖线）；② 不在列表项之间自动插入纯视觉空行（保持列表紧凑，用户手写空行原样保留）；③ 英文 ASCII 单词边界优先折行（不破坏中文逐字折行、不丢字节）；围栏代码块、展开粘贴预览、模板起止行、`AskEditor`（`plain`）与 `lx` Shell 模式不启用。 |

---

## 模块一：LX Agent LLM 请求超时与重试治理（对齐主流 Agent）

### 1.1 现状与主流 Agent 横向对比

通过代码检索核实了 `lx-tui`（`src/chat/client/mod.rs`、`src/config/ai/mod.rs`、`src/event/chat/*`）与三家主流 Agent 的真实源码：

| 维度 | `lx-tui` 现状 | `codex-main` | `opencode-dev` | `openclaude-main` |
|---|---|---|---|---|
| HTTP Client 复用 | **每次尝试重建 `reqwest::Client`**（丢弃连接池与 TLS 复用） | `RouteAwareClientPool` 池化长驻（16 路由缓存） | 复用运行时 fetch 连接池 | SDK Client 缓存，仅 `ECONNRESET` 时重建 |
| 连接超时 | `CONNECT_TIMEOUT = 15s` | 主链路未显式设置，WS 15s | 由 fetch 栈控制 | 由 SDK / 运行时控制 |
| 首字节 / 响应头超时 | `idle_timeout.max(60s)`（默认 300s） | 复用 idle timeout | `headerTimeout = 300s` | `API_TIMEOUT_MS = 600s` |
| 流空闲超时 | `300_000ms`（5 min），每 chunk 重置 | `300_000ms`（5 min），每 SSE 重置 | `chunkTimeout = 900_000ms`（15 min） | `90_000ms` watchdog + 半程告警 |
| 错误体读取超时 | **误用 `idle_timeout`（默认 300s）** | 短超时/截断 | 受 `headerTimeout`/短读取约束 | 短超时 |
| 整请求总时长 | 对话无上限；`title=30s`/`recap=60s`；**`compact` 无总预算** | 流式无总时长；compact 有独立重试预算 | 可配 `timeout`（默认无） | 600s（非流式回退 300s/120s） |
| `Retry-After` / `retry-after-ms` | **完全不解析** | 秒数 + HTTP-date，`sleep_until` | `retry-after-ms` + 秒 + HTTP-date，夹 15min，取 `max(退避, 服务端)` | 秒数，绕过 maxDelay |
| `x-should-retry` 响应头 | **不支持** | 走内部策略 | 支持 `true` / `false` 显式覆盖 | 支持 `true` / `false` 显式覆盖 |
| 退避抖动（Jitter） | **无抖动**（固定 2/4/8/10s） | ±10% 抖动 | `Schedule.jittered` | 0–25% 随机抖动 |
| 连续超时重试上限 | **无上限**（最坏 11×300s ≈ 55 分钟！） | `request_max_retries = 4` / `stream_max_retries = 5` | **`MAX_TIMEOUT_RETRIES = 3`** | 按错误类型分级限次 |
| 临时故障覆盖面 | 仅 `timeout`/`connection failed`/`429`/`5xx` | 含 `ConnectionFailed`/`ResponseStreamFailed`/`408` 等 | 含 `Transport(read)`、`incomplete-stream` | 含 `408`/`409`/`529`/`ECONNRESET` |
| 配额/计费错误防护 | **无防护**（429 配额耗尽仍白白重试 10 次） | `QuotaExceeded`/`UsageLimitReached` = `Never` | `QuotaExceeded` 不可重试 | `isQuotaExhausted` 立即终态 |

### 1.2 核心设计决策与关键点

本模块严格遵循实用主义与零新依赖原则（`Cargo.toml` 中 `reqwest = "0.13"` 未开 `http2` feature，仅开启 `rustls/stream/gzip/json/form`，因此只使用 `tcp_keepalive` 与 `pool_idle_timeout`，不引入 `httpdate`/`rand` 等外部 crate）：

1. **进程级共享 `reqwest::Client` + TCP Keep-Alive**
   - 在 `src/chat/client/mod.rs` 引入 `OnceLock<Result<reqwest::Client, String>>` 共享连接池，配置：
     - `.connect_timeout(CONNECT_TIMEOUT)`（`15s`）
     - `.tcp_keepalive(Some(TCP_KEEPALIVE))`（`30s`，避免长思考静默期间被 NAT / 代理静默回收连接）
     - `.pool_idle_timeout(Some(POOL_IDLE_TIMEOUT))`（`90s`，及时淘汰陈旧空闲连接）
     - `.redirect(reqwest::redirect::Policy::none())`
   - 保留 `build_http_client()` 内部构造，避免在 10 次重试间反复进行 TLS 握手。
2. **分层超时语义清理**
   - **连接超时**：`CONNECT_TIMEOUT = 15s`。
   - **首字节 / 响应头超时**：`first_byte_timeout = idle_timeout.max(FIRST_BYTE_TIMEOUT)`（`FIRST_BYTE_TIMEOUT = 60s`，默认 `idle_timeout = 300s`，兼容 685k tokens 预填充；用户调低 `streamIdleTimeoutMs` 时仍至少保留 60s 首字节宽限，若想调得更短？Wait：为兼容现有 `src/chat/client/tests/mod.rs` 使用小 `idle_timeout` 测超时，注意检查测试是否依赖 `first_byte_timeout = idle_timeout.max(FIRST_BYTE_TIMEOUT)`——原有就是 `idle_timeout.max(FIRST_BYTE_TIMEOUT)`，且 `stream_once` 的 `idle_timeout` 测试通过后才停流，不破坏现有单测！）。
   - **流空闲超时**：保持默认 `DEFAULT_STREAM_IDLE_TIMEOUT_MS = 300_000`（5 分钟，对齐 Codex，保持 `ai.json` 中 `streamIdleTimeoutMs` 100% 向后兼容）；每收到网络分块重置（从而支持上游 SSE `: keepalive` 注释保活）。
   - **错误体读取短超时**：新增 `ERROR_BODY_TIMEOUT = Duration::from_secs(10)`，非 2xx 响应读取错误体改为 `timeout(ERROR_BODY_TIMEOUT.min(idle_timeout), response.text())`，彻底消除 5xx 挂住错误体再空等 300s 的问题。
   - **辅助请求总超时保护**：`src/event/chat/compact.rs`（以及 `detail_compact` / `detail_report` 的摘要请求）在 `run_stream_with_log` 外层增加 `COMPACT_MAX_TOTAL_TIMEOUT = idle_timeout.max(Duration::from_secs(300))` 兜底（或复用 `idle_timeout` + 最多 `MAX_TIMEOUT_RETRIES = 3`），防止 `/compact` 在坏网关上挂死数十分钟；`title`（30s）与 `recap`（60s）保持现有短总预算。
3. **响应头 `Retry-After` / `retry-after-ms` 与 `x-should-retry` 解析**
   - 新增独立子模块 `src/chat/client/retry.rs`（同时把 `src/chat/client/mod.rs` 控制在 1000 行规范内，当前约 920 行，拆出 `retry.rs` 正好符合单文件 ≤1000 行规范！）：
   - `parse_retry_after(headers, now)`:
     1. 优先读 `retry-after-ms`（非负毫秒浮点数/整数，向上取整）；
     2. 其次读 `retry-after`：先尝试非负秒数（支持小数/整数），再尝试 RFC 7231 IMF-fixdate（纯标准库实现，如 `Sun, 06 Nov 1994 08:49:37 GMT`）；
     3. 若解析出的时间已过期返回 `Some(Duration::ZERO)`；超过上限夹到 `RETRY_AFTER_MAX = Duration::from_secs(15 * 60)`（15 分钟，对齐 OpenCode）。
   - `parse_should_retry(headers) -> Option<bool>`：识别 `x-should-retry: true / false`（忽略大小写与空白）。
   - 等待采用 `tokio::time::sleep_until(tokio::time::Instant::now() + delay)`，并保留 `wait_cancel` 分支可随时秒级取消。
4. **退避抖动 + 精细化可重试分类 + 超时重试上限**
   - **指数退避 + ±20% 抖动**：基线 `2s`、上限 `10s`，计算 `base = 2s * 2^((attempt-1).min(4)).min(10s)`，再乘 `[0.8, 1.2]` 抖动因子；若服务端给了 `Retry-After`，取 `jittered_backoff.max(retry_after)`（对齐 OpenCode `modifyDelay`）。
   - **配额 / 计费不可重试**：对 429 或错误体中的配额关键词（`insufficient_quota`、`quota_exceeded`、`quota exceeded`、`billing_hard_limit`、`credit balance is too low`、`usage_limit`、`exceeded your current quota`）直接判定不可重试（除非 `x-should-retry: true` 显式要求）。
   - **扩展零输出临时故障**：
     - 可重试状态码：`408`（Request Timeout）、`409`（Conflict / Lock Timeout）、`429`（非配额限流）、`500..=599`（含 `529` Overloaded）。
     - 可重试网络/断流码（仅在**零有效输出且零工具输入**时）：`"timeout"`、`"connection failed"`、`"stream ended without completion"`、以及 reqwest 底层读取中断 `"request failed: ..."`。
   - **连续超时重试上限**：新增 `MAX_TIMEOUT_RETRIES: u32 = 3`（对齐 OpenCode）。当失败原因为 `"timeout"` 时，最多重试 3 次（共 4 次尝试），避免不可达或死锁端点触发 10 次 × 300s 无限等待；其他临时故障（如 429/503）仍保留最多 `MAX_RETRIES = 10` 次重试。

### 1.3 关键代码设计

**新增 `src/chat/client/retry.rs`：**

```rust
//! 模型流式请求的重试策略、退避抖动与响应头解析（对齐 Codex / OpenCode / OpenClaude）。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::HeaderMap;

use crate::chat::events::{ChatDelta, StopReason};

/// 常规临时故障（429/5xx/断连）的最大重试次数（对齐 OpenCode `recurs(10)`）。
pub(super) const MAX_RETRIES: u32 = 10;
/// 超时类故障的最大重试次数（对齐 OpenCode `MAX_TIMEOUT_RETRIES = 3`，防 10×300s 假死）。
pub(super) const MAX_TIMEOUT_RETRIES: u32 = 3;
/// 指数退避基线与上限（2s → 4s → 8s → 10s）。
pub(super) const RETRY_BASE_DELAY: Duration = Duration::from_secs(2);
pub(super) const RETRY_MAX_DELAY: Duration = Duration::from_secs(10);
/// 服务端 `Retry-After` 上限（15 分钟，对齐 OpenCode，防恶意或异常 header 永久阻塞）。
pub(super) const RETRY_AFTER_MAX: Duration = Duration::from_secs(15 * 60);

/// 单次尝试携带的重试元信息（从 HTTP 响应头与错误分类提取）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct AttemptMeta {
    /// 服务端显式给出的 `x-should-retry` 决策。
    pub should_retry_header: Option<bool>,
    /// 服务端给出的 `Retry-After` / `retry-after-ms` 等待时长（已夹到上限）。
    pub retry_after: Option<Duration>,
    /// 响应体是否命中计费/配额耗尽（不可重试）。
    pub quota_exhausted: bool,
}

/// 判定本次尝试失败后是否应继续重试。
pub(super) fn should_retry_attempt(
    deltas: &[ChatDelta],
    reason: &StopReason,
    meta: &AttemptMeta,
    attempt: u32,
    timeout_retries: u32,
) -> bool {
    if attempt >= MAX_RETRIES || has_produced_output(deltas) {
        return false;
    }
    let StopReason::Failed { code } = reason else {
        return false;
    };
    if code == "timeout" && timeout_retries >= MAX_TIMEOUT_RETRIES {
        return false;
    }
    if let Some(explicit) = meta.should_retry_header {
        return explicit;
    }
    if meta.quota_exhausted {
        return false;
    }
    is_transient_code(code)
}

/// 错误码是否属于临时故障（仅在零输出时由上层调用）。
pub(super) fn is_transient_code(code: &str) -> bool {
    if matches!(
        code,
        "timeout" | "connection failed" | "stream ended without completion"
    ) || code.starts_with("request failed:")
    {
        return true;
    }
    if let Some(rest) = code.strip_prefix("http ")
        && let Some(status) = rest
            .split_whitespace()
            .next()
            .and_then(|tok| tok.parse::<u16>().ok())
    {
        return matches!(status, 408 | 409 | 429 | 500..=599);
    }
    false
}

/// 解析响应头中的 `retry-after-ms`（优先）与 `retry-after`（秒数或 IMF-fixdate）。
pub(super) fn parse_retry_after(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    if let Some(raw) = headers.get("retry-after-ms").and_then(|v| v.to_str().ok())
        && let Ok(ms) = raw.trim().parse::<f64>()
        && ms.is_finite()
        && ms >= 0.0
    {
        let dur = Duration::from_millis(ms.ceil().min(RETRY_AFTER_MAX.as_millis() as f64) as u64);
        return Some(dur.min(RETRY_AFTER_MAX));
    }
    let raw = headers.get("retry-after").and_then(|v| v.to_str().ok())?.trim();
    if let Ok(secs) = raw.parse::<f64>()
        && secs.is_finite()
        && secs >= 0.0
    {
        let capped = secs.min(RETRY_AFTER_MAX.as_secs_f64());
        return Some(Duration::from_secs_f64(capped).min(RETRY_AFTER_MAX));
    }
    let target = parse_http_date(raw)?;
    let delta = target.duration_since(now).unwrap_or(Duration::ZERO);
    Some(delta.min(RETRY_AFTER_MAX))
}

/// 指数退避 + ±20% 抖动，并与服务端 `Retry-After` 取最大值。
pub(super) fn compute_retry_delay(
    attempt: u32,
    retry_after: Option<Duration>,
    seed: u64,
) -> Duration {
    let shift = attempt.saturating_sub(1).min(4);
    let base_ms = RETRY_BASE_DELAY
        .saturating_mul(1u32 << shift)
        .min(RETRY_MAX_DELAY)
        .as_millis() as u64;
    // SplitMix64 混合种子得到 0..401，映射到 [800, 1200] 千分比（±20% 抖动）。
    let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    let factor_permille = 800 + (z % 401);
    let jittered = Duration::from_millis(base_ms.saturating_mul(factor_permille) / 1000);
    match retry_after {
        Some(server) => jittered.max(server).min(RETRY_AFTER_MAX),
        None => jittered,
    }
}
```

**`src/chat/client/mod.rs` 共享客户端与超时关键片段：**

```rust
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(60);
const ERROR_BODY_TIMEOUT: Duration = Duration::from_secs(10);
const TCP_KEEPALIVE: Duration = Duration::from_secs(30);
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

/// 进程级共享 HTTP 客户端：跨重试复用连接池与 TLS 会话，启用 TCP keepalive。
fn shared_http_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .tcp_keepalive(Some(TCP_KEEPALIVE))
                .pool_idle_timeout(Some(POOL_IDLE_TIMEOUT))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|error| format!("client build failed: {error}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}
```

### 1.4 边界与测试点

- `parse_retry_after`：`retry-after-ms` 优先于 `retry-after`、整数/小数秒、合法 IMF-fixdate、过去日期饱和为 `0s`、超长值（如 `999999`）夹到 15min、非法字符串返回 `None`。
- `x-should-retry`：`false` 阻止 503/429 重试，`true` 允许非配额错误重试。
- 配额错误：`429` 携带 `"insufficient_quota"` / `"credit balance is too low"` 立即终态不重试；普通限流 `429`（`"rate limit exceeded"`）按 `Retry-After` 重试。
- `MAX_TIMEOUT_RETRIES = 3`：连续超时第 4 次尝试失败即终止，不再进入第 5 次尝试。
- 零输出断流（`"stream ended without completion"`）可重试；已产出任意文本/工具增量后永久关闭重试（保留原有安全不变量）。
- 错误体读取超时：5xx 响应体挂起时在 `ERROR_BODY_TIMEOUT`（10s）内脱出，不阻塞 300s。

---

## 模块二：Prompt 模板块（`&&&` / `+++`）预设 `- xxx:` 字段高亮

### 2.1 现状与约束

- `src/ui/markdown.rs` 是 Prompt 编辑器、`lx` 输入框与 `file_diff` 共用的行级词法扫描器。
- 当前 `scan_line`（`src/ui/markdown.rs:97-170`）在 `BlockRole::Middle` 下只识别独立 `{title: ...}` 与 `{wt:...}`，所有 `- xxx:` 行落入 `list_prefix` 分支：`- ` 染成 `TokenKind::ListBullet`（Yellow Bold），后面的 `Reference:` 与普通填写文本同为默认前景色，层次不清。
- **规范守门员**：`src/ui/style/tests.rs:470` 的 `editor_palette_stays_ansi_and_independent_from_reading` 强制要求编辑器色板不得使用 `Color::Rgb(..)`，必须保持 ANSI 槽位且与阅读侧 GitHub Dark 独立。

### 2.2 精确匹配与样式规则

1. **预设字段白名单（唯一来源，对齐 `src/app/markdown/slash.rs` 全部内置 `&&&` 与 `+++` 模板）**：
   ```rust
   /// 内置 `&&&` / `+++` 模板块中需要高亮的预设字段名集合。
   const PRESET_TEMPLATE_FIELDS: [&str; 8] = [
       "Reference",
       "Location",
       "Description",
       "Reproduction",
       "Requirements",
       "Expectations",
       "Notes",
       "Goal",
   ];
   ```
2. **触发条件**：
   - 必须处于 `&&&` 或 `+++` 块内部正文（`block.is_some_and(|info| info.role == markdown::BlockRole::Middle)`）；
   - 必须不在围栏代码块内（`state.fence == false`，已由 `scan_line` 最顶部守卫）；
   - 该行是无序 `- ` 列表项（允许任意前导空格缩进，即 `list_prefix(line)` 返回 `TokenKind::ListBullet` 且标记字符为 `-`）；
   - 紧接 `- ` 之后的文本形如 `<Field>:` 或 `<Field>：`（支持半角 `:` 和全角 `：`），其中 `<Field>` 精确匹配 `PRESET_TEMPLATE_FIELDS` 之一；
   - 冒号之后允许为空（如 `- Reference: ` / `- Requirements:`）或跟任意填写内容（如 `- Location: @src/main.rs`），冒号后紧跟的内容继续交给 `scan_inline(line, field_end, &mut tokens)`，因此 `@文件`、`@[refer-*]`、`` `代码` ``、URL 等行内高亮完全保留。
3. **Token 与样式**：
   - 新增 `TokenKind::TemplateField`（`src/ui/markdown.rs`）；
   - `token_style`（`src/ui/right_panel/prompt/mod.rs:704`）新增分支：`TokenKind::TemplateField => style::template_field()`；
   - `src/ui/style.rs` 新增：
     ```rust
     /// 模板块（`&&&` / `+++`）内预设 `- <Field>:` 字段名高亮：
     /// 与 `# Execute Task`（`Yellow + BOLD`）同色系但不加粗，柔和区分字段标签与填写正文。
     pub fn template_field() -> Style {
         Style::default().fg(Color::Yellow)
     }
     ```
   - 视觉层次：`# Execute Task`（Yellow + **BOLD**） > `- `（Yellow + **BOLD**） / `Requirements:`（Yellow，不加粗） > 填写正文（默认亮白）。

### 2.3 关键代码设计

**`src/ui/markdown.rs`：**

```rust
pub enum TokenKind {
    // ... 既有变体 ...
    /// 模板/补充块内预设字段名（如 `- Requirements:` 中的 `Requirements:`）。
    TemplateField,
    // ...
}

/// 识别 `&&&` / `+++` 块内 `- <PresetField>:` 的字段区间（含冒号），返回字段结束字节偏移。
fn preset_template_field_end(line: &str, prefix_end: usize) -> Option<usize> {
    let rest = line.get(prefix_end..)?;
    let colon_rel = rest
        .char_indices()
        .find_map(|(idx, ch)| matches!(ch, ':' | '：').then_some((idx, ch.len_utf8())))?;
    let name = &rest[..colon_rel.0];
    if PRESET_TEMPLATE_FIELDS.contains(&name) {
        Some(prefix_end + colon_rel.0 + colon_rel.1)
    } else {
        None
    }
}
```

在 `scan_line` 的 `list_prefix` 分支接入：

```rust
    if let Some((prefix_end, kind)) = list_prefix(line) {
        push(&mut tokens, 0..prefix_end, kind);
        if matches!(kind, TokenKind::TaskOpen | TokenKind::TaskDone) {
            let checkbox_end = prefix_end.saturating_add(3);
            if line.len() >= checkbox_end {
                push(&mut tokens, prefix_end..checkbox_end, kind);
                scan_inline(line, checkbox_end, &mut tokens);
                return tokens;
            }
        }
        // `&&&` / `+++` 块正文内任意缩进的 `- <PresetField>:` 高亮字段名与冒号。
        let in_block_body = block.is_some_and(|info| info.role == markdown::BlockRole::Middle);
        if in_block_body
            && kind == TokenKind::ListBullet
            && line[..prefix_end].trim_start().starts_with('-')
            && let Some(field_end) = preset_template_field_end(line, prefix_end)
        {
            push(&mut tokens, prefix_end..field_end, TokenKind::TemplateField);
            scan_inline(line, field_end, &mut tokens);
            return tokens;
        }
        scan_inline(line, prefix_end, &mut tokens);
        return tokens;
    }
```

### 2.4 边界与测试点

- 顶层 `- Requirements: ` 与缩进 `  - Notes: 补充` 在 `&&&` 和 `+++` 块内均产出 `ListBullet` + `TemplateField`。
- 全角冒号 `- Reference：` 同样识别并包含全角冒号字节长度（3 字节）。
- 冒号后的行内语法（如 `- Location: @src/main.rs \`fn\``）仍正常高亮 `FileMention` / `InlineCode`。
- 非预设字段（如 `- Custom:`、`- Foo: bar`）保持正文原色，不误染。
- 块外的 `- Requirements: ` 不高亮 `TemplateField`。
- 块内围栏代码块（```` ``` ````）中的 `- Requirements: ` 保持 `CodeBlock`，不误染。
- `editor_palette_stays_ansi_and_independent_from_reading` 纳入 `template_field()` 断言非 RGB 且 fg == `Color::Yellow` 且无 `BOLD`。

---

## 模块三：Prompt 与 `lx` 输入框选中文字包裹右键菜单 & `[Pasted ...]` 解包移除

### 3.1 核心架构与状态边界

前期检索确认了以下关键不变量与防坑点：

1. **右键不会清空选区**（已验证 `handle_mouse_down_right`、`open_right_click_menu`、`close_overlay` 均不触碰 `state.selection` 和 `Lx.text_selection`），菜单打开期间底层选区持续反显。
2. **两套选区模型必须严格区分**：
   - **Prompt 正文选区**：存储在 `AppState.selection: Option<Selection>`（内容行坐标），通过 `prompt_selection_bounds(state)` 换算为原文字节区间；展开芯片内部另有 `Prompt.preview_selection: Option<(usize, usize)>`（投影字节区间，不得嵌套包裹）。
   - **`lx` 输入框选区**：存储在 `Lx.text_selection: Option<(usize, usize, SelectionUnit)>`（原文字节区间），通过 `active_editor()` / `with_active_editor()` 访问（覆盖主输入框以及 BTW / Agents 追问输入框）；展开芯片内部另有 `Lx.preview_selection`。注意与聊天历史区选区 `AppState.lx_selection` 完全隔离。
3. **芯片命中坐标差异（易错点！）**：
   - `Prompt::paste_hit_at(viewport_row, col)` 内部**自动加 `self.scroll`**；
   - `Lx::paste_hit_at(visual_row, col)` 内部**不加 `scroll`**（调用方通过 `InputGeom::cell(column, row)` 传入已含 `scroll` 的 `visual_row`）。
4. **`standalone_lx` 模式门控**：
   - `open_right_click_menu` 末行对窗格菜单加了 `if !state.standalone_lx` 门控；因此 `lx` 输入框的专属右键分支（芯片解包 / 选区包裹）**必须放在 `!state.standalone_lx` 判定之前**，确保独立 `lx` 窗口和工作区窗格中的 `lx` 都能正常使用！
5. **受保护区域与校验**：
   - **包裹操作校验**：选区需满足：① 非空且 `trim()` 后非空；② `trimmed.len() <= MAX_FOLDED_BYTES`（256 KiB）；③ 不在代码围栏内（`!list::in_fence(&mask_pasted_text(text), range.start)`）；④ Prompt 侧不触碰受保护行（`!prompt.protected_edit(range.start, range.end)`，即 `{title: ...}` / `{wt:...}`）；⑤ `lx` 侧处于非 `plain` 且 `input_mode == LxInputMode::Chat`（Shell 模式不支持折叠标签）；⑥ 选区若与现有折叠芯片重叠（或处于 `preview_selection` 内），不得嵌套包裹——优先走芯片命中规则。
   - **解包操作（`Remove tag`）**：支持全部 `FoldedKind`（`Text` / `Code` / `Log` / `SubagentReport` / `BtwReport`），无论是折叠态 `[Pasted xxx N lines]` 还是展开态预览区，右键命中即弹出单项 `Remove tag`；执行时以**已反转义**的 `token.body` 原地替换 `token.range`（绝不用含 XML 标签的原文片段），清除该芯片的展开态与预览选区，单步可 `Ctrl+Z` 撤销。

### 3.2 命中判定优先级（精确决策树）

#### A. Prompt 编辑视图正文区（`src/event/overlay.rs:822-839`）

当右键命中 Prompt 编辑区主内容区域（且未落在已打开的命令面板内）时：

1. 将 `(column, row)` 转为 Prompt 视口相对坐标 `(vp_col, vp_row)`（相对 `main` 左上角）：
   - **优先级 1 — 命中 `[Pasted ...]` 芯片**（`state.prompt.paste_hit_at(vp_row, vp_col)` 返回 `Some(hit)`）：
     - 聚焦 Prompt、关闭补全面板；
     - 弹出 `OverlayTarget::PromptPasteChip { raw_range: hit.raw_range }`，菜单项仅 `[MenuCommand::UnwrapPasteTag]`。
   - **优先级 2 — 存在有效文字选区且满足可包裹条件**（`prompt.preview_selection().is_none()` 且 `prompt_selection_bounds(state)` 返回 `Some((start, end))` 且 `prompt.can_wrap_range(start..end)`）：
     - 校验右键是否落在选区范围内（或者选区处于激活态且右键落在正文区——为了手感顺滑，若 `selection.contains(content_row, vp_col)` 命中选区即弹包裹菜单；右键点在选区外的空白正文则仍回落原页面菜单，避免有选区时彻底打不开页面菜单！）：
     - 聚焦 Prompt、关闭补全面板；
     - 弹出 `OverlayTarget::PromptSelectionWrap { range: start..end }`，菜单项 `[MenuCommand::WrapAsText, MenuCommand::WrapAsCode, MenuCommand::WrapAsLog]`。
   - **优先级 3 — 默认回落**：
     - 保持现有 `update::open_prompt_editor_menu(state, (column, row))`（`Select All / Copy content / Rename Page / New Page / Fork Page / Delete`）。

#### B. `lx` 输入框区域（含工作区窗格与 `standalone_lx`）

在 `open_right_click_menu` 中，位于 Prompt 判定之后、`!state.standalone_lx` 窗格兜底菜单之前，检查鼠标命中的窗格是否为 `lx` 窗格：

1. 若 `pane_at` 命中 `lx` 窗格（standalone 模式下取主 `lx` 窗格与全屏内容区 `inner`）：
   - 若命中 `lx` 已打开的命令面板 / Ask 面板，直接 `return false`（不穿透）。
   - 计算当前激活编辑器的输入几何 `ui::main_content::lx::input_geom(inner, &pane.lx)`；
   - 若 `geom.contains(column, row)`：
     - 转为 `(visual_row, col) = geom.cell(column, row)`，取 `editor = pane.lx.active_editor()`：
     - **优先级 1 — 命中 `[Pasted ...]` 芯片**（`editor.paste_hit_at(visual_row, col)` 返回 `Some(hit)`）：
       - 弹出 `OverlayTarget::LxPasteChip { pane: pane_id, raw_range: hit.raw_range }`，菜单项 `[MenuCommand::UnwrapPasteTag]`，返回 `true`。
     - **优先级 2 — 存在有效文字选区且可包裹**（`editor.preview_selection().is_none()` 且 `editor.text_selection_range()` 返回 `Some(range)` 且 `editor.can_wrap_range(range.clone())`）：
       - 若右键落在选区覆盖的字符区间内（或 `offset_at_cell(visual_row, col)` 落在 `range.start..=range.end`）：
       - 弹出 `OverlayTarget::LxSelectionWrap { pane: pane_id, range }`，菜单项 `[MenuCommand::WrapAsText, MenuCommand::WrapAsCode, MenuCommand::WrapAsLog]`，返回 `true`。
     - **优先级 3 — 无选区且未命中芯片**：
       - 若处于 BTW / Agents 追问输入框或 `standalone_lx`，返回 `false`；否则继续落到既有 `open_pane_menu`（非 standalone 时保持窗格菜单不变）。

### 3.3 新增类型、文案与核心方法

1. **用户可见文案（`src/ui/text/workspace.rs` + `src/ui/text/tests.rs`）**（遵循全英文 UI 文案规范）：
   ```rust
   pub const MENU_TITLE_PASTE_WRAP: &str = "Wrap";
   pub const MENU_TITLE_PASTE_TAG: &str = "Pasted";
   pub const MENU_WRAP_AS_TEXT: &str = "Paste text";
   pub const MENU_WRAP_AS_CODE: &str = "Paste code";
   pub const MENU_WRAP_AS_LOG: &str = "Paste log";
   pub const MENU_UNWRAP_PASTE_TAG: &str = "Remove tag";
   ```
   > 说明：需求原文明确「右键菜单的 item 选项就是粘贴文字的选项」，因此直接复用与 `TextPasteAction` 一致的 `Paste text` / `Paste code` / `Paste log`（也可直接使用 `TEXT_PASTE_ACTION_TEXT` / `TEXT_PASTE_ACTION_CODE` / `TEXT_PASTE_ACTION_LOG` 常量保持唯一来源），芯片移除项为 `Remove tag`。

2. **浮层目标与命令（`src/app/overlay.rs`）**：
   ```rust
   pub enum OverlayTarget {
       // ... 既有目标 ...
       /// Prompt 编辑器选区右键包裹目标。
       PromptSelectionWrap {
           range: std::ops::Range<usize>,
       },
       /// Prompt 编辑器 `[Pasted ...]` 芯片右键解包目标。
       PromptPasteChip {
           raw_range: std::ops::Range<usize>,
       },
       /// `lx` 输入框选区右键包裹目标（作用于当前激活编辑器）。
       LxSelectionWrap {
           pane: PaneId,
           range: std::ops::Range<usize>,
       },
       /// `lx` 输入框 `[Pasted ...]` 芯片右键解包目标（作用于当前激活编辑器）。
       LxPasteChip {
           pane: PaneId,
           raw_range: std::ops::Range<usize>,
       },
   }

   pub enum MenuCommand {
       // ... 既有命令 ...
       WrapAsText,
       WrapAsCode,
       WrapAsLog,
       UnwrapPasteTag,
   }
   ```
   - `MenuCommand::requires_confirm()` 对这 4 个新命令均返回 `false`（全部为单步可 `Ctrl+Z` 撤销的编辑操作，不需要二次确认）。

3. **Prompt 侧核心实现（`src/app/prompt/folded.rs`）**：
   ```rust
   /// 判定原始字节区间是否允许被包裹为折叠粘贴标签。
   pub fn can_wrap_range(&self, range: std::ops::Range<usize>) -> bool {
       if range.start >= range.end
           || range.end > self.text.len()
           || !self.text.is_char_boundary(range.start)
           || !self.text.is_char_boundary(range.end)
           || self.protected_edit(range.start, range.end)
           || super::list::in_fence(&mask_pasted_text(&self.text), range.start)
       {
           return false;
       }
       // 若选区与现有折叠芯片相交，禁止嵌套包裹。
       if crate::app::paste::folded_tokens(&self.text)
           .iter()
           .any(|tok| tok.range.start < range.end && range.start < tok.range.end)
       {
           return false;
       }
       let trimmed = self.text[range].trim();
       !trimmed.is_empty() && trimmed.len() <= crate::app::paste::MAX_FOLDED_BYTES
   }

   /// 将指定原始字节区间的选中文字包裹为 `<pasted-{text|code|log}>` 标签；单步可撤销。
   pub fn wrap_range_as_pasted(
       &mut self,
       range: std::ops::Range<usize>,
       kind: crate::app::paste::FoldedKind,
   ) -> bool {
       if !self.can_wrap_range(range.clone()) {
           return false;
       }
       let content = self.text[range.clone()].trim().to_string();
       let token = encode_pasted_kind(kind, &content);
       self.replace_at(range.start, range.end, &token)
   }

   /// 移除指定 `[Pasted ...]` 芯片的包裹标签，原地还原为已反转义的原始正文；单步可撤销。
   pub fn unwrap_paste_at(&mut self, raw_range: std::ops::Range<usize>) -> bool {
       let Some(tok) = crate::app::paste::folded_tokens(&self.text)
           .into_iter()
           .find(|tok| tok.range == raw_range)
       else {
           return false;
       };
       let body = tok.body;
       self.replace_at(tok.range.start, tok.range.end, &body)
   }
   ```

4. **`lx` 侧核心实现（`src/app/state/lx/folded.rs`）**：
   ```rust
   /// 判定 `lx` 输入框原始字节区间是否允许被包裹为折叠粘贴标签。
   pub fn can_wrap_range(&self, range: std::ops::Range<usize>) -> bool {
       if self.plain
           || self.input_mode == LxInputMode::Shell
           || range.start >= range.end
           || range.end > self.input.len()
           || !self.input.is_char_boundary(range.start)
           || !self.input.is_char_boundary(range.end)
           || list::in_fence(&mask_pasted_text(&self.input), range.start)
       {
           return false;
       }
       if folded_tokens(&self.input)
           .iter()
           .any(|tok| tok.range.start < range.end && range.start < tok.range.end)
       {
           return false;
       }
       let trimmed = self.input[range].trim();
       !trimmed.is_empty() && trimmed.len() <= crate::app::paste::MAX_FOLDED_BYTES
   }

   /// 将指定字节区间包裹为折叠粘贴标签；单步可撤销，光标落于新 token 之后。
   pub fn wrap_range_as_pasted(
       &mut self,
       range: std::ops::Range<usize>,
       kind: FoldedKind,
   ) -> bool {
       if !self.can_wrap_range(range.clone()) {
           return false;
       }
       let content = self.input[range.clone()].trim().to_string();
       let token = encode_pasted_kind(kind, &content);
       self.snapshot();
       self.input.replace_range(range.clone(), &token);
       self.cursor = range.start + token.len();
       self.clear_text_selection();
       self.clear_preview_selection();
       self.adopt_shell_prefix();
       self.scroll_cursor_into_view();
       true
   }

   /// 移除指定 `[Pasted ...]` 芯片的包裹标签，原地还原为原始正文；单步可撤销。
   pub fn unwrap_paste_at(&mut self, raw_range: std::ops::Range<usize>) -> bool {
       let Some(tok) = folded_tokens(&self.input)
           .into_iter()
           .find(|tok| tok.range == raw_range)
       else {
           return false;
       };
       let body = tok.body;
       self.snapshot();
       self.input.replace_range(tok.range.clone(), &body);
       self.cursor = tok.range.start + body.len();
       self.clear_text_selection();
       self.clear_preview_selection();
       self.adopt_shell_prefix();
       self.scroll_cursor_into_view();
       true
   }
   ```

5. **`activate_menu` 分派（`src/app/update/menu.rs`）**：
   - `PromptSelectionWrap { range }` + `WrapAsText/Code/Log`：调用 `state.prompt.wrap_range_as_pasted(range, kind)`，成功后调用 `clear_selection(state)` + `focus_prompt(state)`；
   - `PromptPasteChip { raw_range }` + `UnwrapPasteTag`：调用 `state.prompt.unwrap_paste_at(raw_range)`，成功后调用 `clear_selection(state)` + `focus_prompt(state)`；
   - `LxSelectionWrap { pane, range }` + `WrapAsText/Code/Log`：通过 `pane.lx.with_active_editor(|ed| ed.wrap_range_as_pasted(range, kind))` 执行，同步清除 `state.lx_input_drag`；
   - `LxPasteChip { pane, raw_range }` + `UnwrapPasteTag`：通过 `pane.lx.with_active_editor(|ed| ed.unwrap_paste_at(raw_range))` 执行。

### 3.4 边界与测试点

- Prompt 有拖选并在选区内右键：弹出 3 项包裹菜单，不弹页面菜单；点击 `Paste code` 将选区替换为 `<pasted-code lines="N">...</pasted-code>`，清除选区，支持 `Ctrl+Z` 一步还原。
- Prompt 有拖选但在选区外空白正文右键：仍弹原页面菜单（不阻塞用户新建/重命名页面）。
- Prompt 右键折叠态或展开态 `[Pasted ...]` 芯片：仅弹 `Remove tag`，执行后原地恢复反转义正文（含原本被转义的 `</pasted-code>`），并支持 `Ctrl+Z` 一步重新包回芯片。
- Prompt 选区跨受保护行（`{title:}` / `{wt:}`）、在围栏代码块内、或仅空白字符：不弹包裹菜单，安全回落。
- `lx` 主输入框（工作区窗格与 `standalone_lx` 双模式）与 BTW/Agents 追问输入框：选区右键弹 3 项包裹菜单；芯片右键弹 `Remove tag`；无选区右键在非 standalone 下保持窗格菜单，在 standalone 下不弹。
- `lx` 处于 Shell 模式（`!` 开头）：不弹包裹菜单，防止破坏 Shell 命令文本。

---

## 模块四：Todo 页面 `@` 命令面板样式与交互对齐 Prompt `@` 面板

### 4.1 现状与对齐目标

对比参考图 `/Users/yonah/Desktop/PixPin_2026-11-22_17-36-47.png` 与现有 `src/ui/right_panel/todo/type_panel.rs`：

- **旧样式问题**：暗灰边框 `style::border(false)`、`@Types` 嵌在顶边框线上、footer 嵌在底边框线上、无内部呼吸空行、无 Tab 分类。
- **新样式（完全复用 `ui::widgets::command_panel`）**：
  ```text
  ┌────────────────────────────────────────────┐  ← 青色强调边框 style::accent()
  │ @Command  All  ·  Built-in  ·  Custom      │  ← 框内首行：@Command + 深青蓝激活 Tab
  │                                            │  ← 1 行呼吸空白
  │   ● add:                        [built-in] │  ← overlay_selection 灰底高亮 + 彩色点/名 + 右对齐 muted 标签
  │   ● bug:                        [built-in] │  ▐ ← 溢出时右缘 thumb-only 滚动条
  │   ● fix:                        [built-in] │
  │   ● perf:                         [custom] │
  │                                            │  ← 1 行呼吸空白
  │ ↔ tab · ↑↓ select · ↵ confirm · esc close  │  ← 框内底栏快捷键提示
  └────────────────────────────────────────────┘
  ```
- **交互完全对齐 Prompt `@` 面板**：
  - 顶栏 3 个 Tab：`All`（默认）· `Built-in` · `Custom`，支持 `←`/`→` 键循环切换与鼠标左键点击切换；
  - 窗口锚点（`anchor`）与显式视口（`viewport`）分离：
    - 键盘 `↑`/`↓`：循环移动 `active`，清空 `viewport = None`，同步 `anchor = active`（窗口跟随高亮）；
    - 鼠标悬停候选行：仅更新 `active`，**不动 `anchor`、不动 `viewport`**（窗口绝不随悬停跳动），同时清空底层 Todo 列表行悬停；
    - 鼠标滚轮：仅滚动 `viewport`（步长 `WHEEL_LINES = 3`，顶/底钳制不循环），**不动 `active`**；
    - 鼠标左键点击候选行：采纳当前项插入 `<type>: ` 并关闭面板（不提交 Todo 编辑）；
    - 鼠标左键点击面板空白/边框/空态/滚动条：消费点击，不穿透底层列表；
    - `Enter` / `Tab`：有候选时采纳当前高亮项；空候选时 `Enter` 提交编辑、`Tab` 无操作；
    - `Esc`：关闭并抑制（`dismissed = true`），第二次 `Esc` 取消编辑。

### 4.2 关键扩展点与多行锚点处理

1. **最小扩展 `CommandItem::Stacked`（`src/ui/widgets/command_panel.rs` & `items.rs`）**：
   - 给 `CommandItem::Stacked` 增加字段 `tag: &'a str`（已有调用点在 `src/ui/mention.rs` 与 `command_panel/tests.rs`，统一补 `tag: ""`，零行为变化）。
   - 在 `items.rs` 绘制 `CommandItem::Stacked` 首行时，若 `!tag.is_empty()`：
     - 构造 `let tag_label = format!("[{tag}]")`，计算右侧可用宽度；
     - 窄宽度下保留至少 `MIN_NAME_WIDTH = 4` 列名称再决定是否显示 `tag_label`（完整保留 Todo 原有的窄屏防裁名策略！）；
     - 将 `tag_label` 右对齐以 `style::muted()` 绘制在首行最右侧。
   - 在 `command_panel.rs` 的 `panel_width()` 中同步将 `Stacked.tag` 宽度计入（`tag.width() + 2 + TAG_GAP`）。
2. **多行编辑条目（1~3 行）的精准上下锚定**：
   - Todo 的编辑行可能软折为 1~3 行（`item.y .. item.y + item.rendered_rows`），而 `command_panel::layout` 使用单个 `anchor_row`。
   - 解决方案非常干净：
     - 计算 `below = list.bottom().saturating_sub(anchor_bottom)` 与 `above = item.y.saturating_sub(list.y)`；
     - 下方空间足够或 `below >= above` 时：将传入 `command_panel` 的子画布设为 `Rect::new(list.x, anchor_bottom.saturating_sub(1), list.width, below.saturating_add(1))`，令 `anchor_row = 0`（于是面板紧贴 `anchor_bottom` 向下展开，绝不覆盖编辑行最后一行！）；
     - 翻转到上方时：将传入 `command_panel` 的子画布设为 `Rect::new(list.x, list.y, list.width, above.saturating_add(1))`，令 `anchor_row = above`、`placement = PanelPlacement::Above`（面板紧贴 `item.y` 向上展开，绝不覆盖编辑行第一行！）；
     - `width: Some(list.width)`（与列表区等宽），`max_height: Some((list.height / 2).max(3))`（高度上限为列表区一半；当高度足够 `>= 7` 行时自动呈现完整的 3 行顶栏 + 列表 + 3 行底栏，极矮窗口自动由 `command_panel` 的 `roomy` 机制优雅降级为紧凑边框，绝不崩溃或整板消失！）。
3. **空态占位行（复用 Prompt `MentionRowText::Empty` 模式）**：
   - 当过滤结果为空（例如切到 `Custom` Tab 且未配置自定义类型，或输入 `@zzz`）时，构造单条 `CommandItem::Inline { label: text::TODO_TYPE_PANEL_EMPTY, preview: "", tag: "" }` 并设置 `hide_active_marker: true`；
   - `type_panel_row_at` 在 `candidates.is_empty()` 时直接返回 `None`（空态行不可点击采纳）。

### 4.3 关键代码设计

**状态层 `src/app/state/todo/type_panel.rs`：**

```rust
/// Todo `@` 命令面板顶栏分类 Tab。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TodoTypeTab {
    #[default]
    All,
    BuiltIn,
    Custom,
}

impl TodoTypeTab {
    pub const ALL: [Self; 3] = [Self::All, Self::BuiltIn, Self::Custom];

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub fn switch(self, delta: isize) -> Self {
        let idx = Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        let len = Self::ALL.len() as isize;
        Self::ALL[(idx + delta).rem_euclid(len) as usize]
    }
}

/// `@` 面板交互态（对齐 Prompt `MentionPanel`：高亮、窗口锚点、显式滚轮视口分离）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TodoTypePanelState {
    pub tab: TodoTypeTab,
    pub active: usize,
    /// 窗口底部锚点（键盘导航更新，鼠标悬停不动）。
    pub anchor: usize,
    /// 滚轮滚动后的显式视口起点（键盘导航清空，悬停不动）。
    pub viewport: Option<usize>,
    pub dismissed: bool,
    pub query: String,
}
```

**`TodoPanel` 候选过滤与导航（`src/app/state/todo.rs`）：**

```rust
/// 当前 Tab + 查询过滤后的候选类型列表。
pub fn type_panel_candidates(&self) -> Vec<TodoTypeEntry> {
    let Some(edit) = self.editing.as_ref() else {
        return Vec::new();
    };
    let Some(query) = edit.type_query() else {
        return Vec::new();
    };
    let tab = edit.type_panel.tab;
    self.types
        .filter_types(&query)
        .into_iter()
        .filter(|entry| match tab {
            TodoTypeTab::All => true,
            TodoTypeTab::BuiltIn => entry.builtin,
            TodoTypeTab::Custom => !entry.builtin,
        })
        .collect()
}

/// 切换 Todo `@` 面板 Tab（`←`/`→` 循环）；重置高亮与视口。
pub fn switch_type_panel_tab(&mut self, delta: isize) -> bool {
    if !self.type_panel_open() {
        return false;
    }
    let next = self
        .editing
        .as_ref()
        .map(|e| e.type_panel.tab.switch(delta))
        .unwrap_or_default();
    self.set_type_panel_tab(next)
}

/// 直接设置 Todo `@` 面板 Tab（鼠标点击 Tab）；重置高亮与视口。
pub fn set_type_panel_tab(&mut self, tab: TodoTypeTab) -> bool {
    if !self.type_panel_open() {
        return false;
    }
    let Some(edit) = self.editing.as_mut() else {
        return false;
    };
    if edit.type_panel.tab == tab {
        return false;
    }
    edit.type_panel.tab = tab;
    edit.type_panel.active = 0;
    edit.type_panel.anchor = 0;
    edit.type_panel.viewport = None;
    true
}
```

**键盘路由（`src/app/update/todo/key.rs`）：**

```rust
fn apply_type_panel_key(state: &mut AppState, key: TodoKey) -> Option<bool> {
    if !state.todo.type_panel_open() {
        return None;
    }
    match key {
        TodoKey::Up => Some(state.todo.move_type_panel(-1)),
        TodoKey::Down => Some(state.todo.move_type_panel(1)),
        TodoKey::Left => Some(state.todo.switch_type_panel_tab(-1)),
        TodoKey::Right => Some(state.todo.switch_type_panel_tab(1)),
        TodoKey::Tab => Some(adopt_active_type_with_feedback(state)),
        TodoKey::Enter => {
            if state.todo.type_panel_candidates().is_empty() {
                Some(commit_todo_edit(state))
            } else {
                Some(adopt_active_type_with_feedback(state))
            }
        }
        TodoKey::Esc => Some(state.todo.dismiss_type_panel()),
        _ => None,
    }
}
```

**鼠标与布局命中（`src/ui/right_panel/todo/type_panel.rs` & `src/event/mouse/`）：**
- 新增导出：`todo_type_panel_tab_at(panel, state, column, row) -> Option<usize>`、`todo_type_panel_layout(panel, state) -> Option<PanelLayout>`；
- `src/event/mouse/press.rs` 中点击 Todo `@` 面板时，先判 `todo_type_panel_tab_at`（命中则调用 `update::select_todo_type_tab(state, index)`），再判 `todo_type_panel_row_at`（命中则 `update::click_todo_type(state, index)`），其余落在 `rect` 内的点击消费不穿透；
- `src/event/mouse/wheel.rs` 传入 `layout.start` 与 `layout.visible`，按 `WHEEL_LINES = 3` 滚动显式视口 `viewport` 并钳制在 `0..=len.saturating_sub(visible)`，不动 `active`。

### 4.4 文案常量（`src/ui/text/todo.rs`）

```rust
pub const TODO_TYPE_PANEL_TAB_ALL: &str = "All";
pub const TODO_TYPE_PANEL_TAB_BUILTIN: &str = "Built-in";
pub const TODO_TYPE_PANEL_TAB_CUSTOM: &str = "Custom";
pub const TODO_TYPE_PANEL_FOOTER: &str = "↔ tab · ↑↓ select · ↵ confirm · esc close";
```
顶栏标题直接复用 `crate::ui::text::MENTION_PANEL_TITLE`（`"@Command"`），与 Prompt `@` 面板保持完全一致。

### 4.5 边界与影响面（需同步更新的测试）

- `src/ui/right_panel/todo/tests/type_panel.rs`：原测试断言旧灰框边框与嵌入顶/底边线的 `@Types`，需同步更新为新 `command_panel` 样式断言（青色边框、框内 `@Command  All · Built-in · Custom` 顶栏、1 行呼吸空白、彩色条目 + 右对齐 tag、框内底栏提示、空态居中、窄宽优先保名称藏 tag、Tab 槽位命中）。
- `src/app/update/todo/tests/type_panel.rs`：补充 `←`/`→` 切换 `All / Built-in / Custom` Tab、切 Tab 重置高亮与视口、`anchor`/`viewport` 分离测试；检查原有“输入 `@bu rest` 后用 `Left` 移动光标回到首 token”测试——注意此时面板尚未打开（光标在 `rest`），`Left` 仍正常移动光标，回到首 token 后才打开面板，不冲突！若测试在面板打开态按 `Left`/`Right` 期望移光标，则需同步更新为切 Tab 语义。
- `src/event/mouse/tests/type_panel.rs`：新增鼠标点击 Tab 切换、悬停不动窗口、滚轮不动高亮等测试。

---

## 模块五：Prompt 与 `lx` 输入框列表排版可读性优化（Track E）

### 5.1 问题根因与设计目标

在宽/中屏下编辑连续的多行无序列表（`- ` / `* ` / `+ `）、有序列表（`1. ` / `1) `）或任务列表（`- [ ] ` / `- [x] `）时，原有折行算法存在三个痛点：
1. **无悬挂缩进**：折行后的续行直接回到第 0 列，凸出到 `- ` 左侧，吞没列表符号、破坏层次感；
2. **多行长项紧贴无间距**：相邻多行列表项之间零空隙，视觉上粘连成整块文字墙；
3. **英文单词被字符硬截断**：行尾出现 `e / xplore`、`medium-ta / sk` 等劈词断行。

**目标**：在不修改用户原始 Markdown 文本（复制/保存/发送给 AI 保持 100% 原样）、不铺实心底色（兼容半透明背景图终端）的前提下，于 **Prompt 编辑器**与 **`lx` 输入框**统一落地三项纯视觉增强：
- **A. 悬挂缩进（Hanging Indent）**：列表项软换行时，续行自动向右缩进对齐首行正文起始列（跳过前导空格 + 列表标记 + 后随空格），留白处保持纯空白；
- **B. 纯视觉项间呼吸空行（Virtual List Spacer）**：复用现有 `VisualRow` 虚拟行模型（同 `&&&` 块 `top_border`），仅当上一条列表项发生软折行（占 ≥ 2 个视觉行）且下一行紧跟非空列表项时，在两项之间插入 1 行不可编辑的纯视觉空行；单行短项（如 `- Reference:` / `- Location:`）及用户已手写空行（`\n\n`）的场景绝不额外插空行；
- **C. 英文词边界软折（ASCII Word-Aware Wrap）**：仅当硬折点把连续 ASCII 非空白片段劈成两半且该词起点位于当前行/列表标记之后时，将断点前移至该词起点；不回退跨越中文字符，且**绝不丢弃任何字节**（前一行保留尾随空格，`prev.end == next.start` 恒成立）。

### 5.2 共享纯函数折行引擎 `src/app/prompt/wrap.rs`

避免在 `Prompt` 与 `Lx` 之间重复实现折行逻辑，新建共享纯模块 `src/app/prompt/wrap.rs`（`pub(crate)` 供 `app::prompt::viewport` 与 `app::state::lx` 共用）：

```rust
/// 续行保留的最小正文字宽：窄窗下若扣除悬挂缩进后剩余不足此宽，则退回 `hang = 0`。
const MIN_CONT_WIDTH: usize = 4;

/// 单条逻辑行软折后产出的一段视觉切片。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WrappedSlice {
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// 续行相对内容起点的悬挂缩进列数（首行与非列表行恒为 0）。
    pub(crate) hang: u16,
}

/// 逻辑行的列表折行元数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ListWrapMeta {
    pub(crate) is_list: bool,
    /// 列表标记结束字节偏移（首行词折断点不得回退到此偏移及之前，避免孤儿 `- `）。
    pub(crate) marker_end: usize,
    /// 续行悬挂缩进列数（窄窗自动降级为 0）。
    pub(crate) hang: u16,
}
```

核心规则：
1. **`list_wrap_meta(segment, row_width, allow_list)`**：
   - 若 `!allow_list`（围栏代码块内、展开粘贴芯片预览体、`Prompt` 块起止行、`Lx::plain()` / `LxInputMode::Shell`），返回 `ListWrapMeta::default()`；
   - 否则调用既有 `crate::app::prompt::list::parse_list_item(segment)`：
     - `raw_hang = display_width(&segment[..item.marker_end])`；
     - `hang = if raw_hang + MIN_CONT_WIDTH <= row_width { u16::try_from(raw_hang).unwrap_or(0) } else { 0 }`；
     - 返回 `ListWrapMeta { is_list: true, marker_end: item.marker_end, hang }`。
2. **`wrap_segment(line_start, segment, row_width, meta, word_wrap)`**：
   - 空行直接产出 1 条 `WrappedSlice { start: line_start, end: line_start, hang: 0 }`；
   - 首行可用宽 `avail = row_width.max(1)`（`hang = 0`），续行可用宽 `avail = row_width.saturating_sub(usize::from(meta.hang)).max(1)`（`hang = meta.hang`）；
   - 按 `char_width(ch)` 前进至 `end`（单宽字符超宽时至少推进 1 字符，防止死循环）；
   - 当 `word_wrap && end < segment.len()` 且 `is_ascii_word_glue(prev_ch) && is_ascii_word_glue(next_ch)`（其中 `is_ascii_word_glue(ch) = ch.is_ascii() && !ch.is_ascii_whitespace()`）：
     - 从 `end` 在 `segment[pos..end]` 内向左回溯连续 ASCII 非空白起点 `run_start`；
     - `min_break = if is_first { pos.max(meta.marker_end) } else { pos }`；
     - 若 `run_start > min_break`，令 `end = run_start`（超长 URL/路径因 `run_start <= min_break` 自动按原硬切点折断，不留异常大空白）；
   - 不变式：所有切片连续覆盖 `line_start..line_start + segment.len()`，绝不吞空格或丢字节。
3. **虚拟项间空行触发条件**：
   - 遍历逻辑行时维护 `prev_wrapped_list: bool`（上一逻辑行是否满足 `meta.is_list && slices.len() >= 2`）；
   - 当前行满足 `prev_wrapped_list && meta.is_list`（空行/非列表行/围栏内/展开预览行自然 `meta.is_list == false`，绝不重复插空行）时，在当前行首切片之前插入 1 条虚拟空行（`spacer: true, start: line_start, end: line_start, hang: 0`）。

### 5.3 数据模型与全链路坐标一致性

1. **Prompt 侧**：
   - `src/app/prompt.rs`：`VisualRow` 新增 `pub hang: u16` 与 `pub spacer: bool`，并提供 `pub fn is_virtual(self) -> bool { self.top_border || self.spacer }`。
   - `src/app/prompt/viewport.rs`：
     - `visual_rows()` 接入 `wrap::list_wrap_meta` + `wrap::wrap_segment` + `prev_wrapped_list` 虚拟空行；围栏状态由原始行（`mask_pasted_text` 后的行）同步追踪；展开芯片预览行经 `proj.segment_at(line_start)` 识别为 `SegmentKind::Chip { expanded: true, .. }` 并跳过列表排版；
     - `row_indent(row) = line_gutter(row.line).saturating_add(row.hang)` 统一用于 `cursor_cell`、`cell_range_for_display_span`、`selection_text_with`、`display_content_offset_at`；
     - `cursor_visual_in`、`cell_range_for_display_span`、`unit_cell_range`（三击选行）全部跳过 `row.is_virtual()`；
     - `selection_text_with` 遇到 `row.spacer` 直接 `continue`（不推进 `line_ranges`/`prev_end`），确保跨虚拟空行框选复制出的文本仍是精确的单个 `\n`、绝不夹带多余空行。
   - `src/app/prompt/navigation.rs`：`move_up` / `move_down` 跳过 `rows[i].is_virtual()`，并按屏幕视觉列 `screen_col = col + rows[index].hang` → `target_col = screen_col.saturating_sub(target.hang)` 保持垂直对齐。
   - `src/app/prompt/folded.rs`：`paste_hit_at_content` 对 `visual.is_virtual()` 返回 `None`，并扣除 `gutter + visual.hang`。
   - `src/ui/right_panel/prompt/mod.rs`：
     - `render()` 遇到 `row.spacer` 时仍绘制 `paint_block_bar(buf, area, y, info)`（保持 `&&&` / `+++` 左侧色条完整不断裂）与选区高亮后 `continue`；
     - 正文绘制起点改为 `text_start = area.x + block_gutter(info.is_some()) + row.hang`；
     - `first_text_row()` 按 `!row.is_virtual()` 判断，避免把 `spacer` 误判成首文本行。

2. **`lx` 输入框侧**：
   - `src/app/state/lx.rs`：`LxRow` 新增 `pub hang: u16` 与 `pub spacer: bool`，提供 `pub fn is_virtual(self) -> bool { self.spacer }`；
     - `visual_rows()` 在 `!self.plain && self.input_mode != LxInputMode::Shell` 时复用 `wrap::list_wrap_meta` + `wrap::wrap_segment` + `prev_wrapped_list` 虚拟空行（`AskEditor` 使用 `Lx::plain()`、Shell 模式保持原纯字符折行，零回归）；
     - `cursor_visual_in()` 跳过 `row.is_virtual()`，`continues` 检查 `!next.is_virtual() && next.start == row.end`，返回含 `row.hang` 的屏幕内容列 `(index, text_col + usize::from(row.hang))`。
   - `src/app/state/lx/edit.rs` & `selection.rs`：`move_up` / `move_down` / `select_up` / `select_down` 跳过 `rows[i].is_virtual()`，按屏幕列扣除 `target.hang` 垂直移动光标与选区。
   - `src/app/state/lx/folded.rs`：
     - `display_offset_at_cell`：对 `visual.is_virtual()` 返回 `visual.start`，正文行扣除 `visual.hang`；
     - `paste_hit_at`：对 `visual.is_virtual()` 或 `col < visual.hang` 返回 `None`，命中时扣除 `visual.hang`；
     - `selection_contains_cell`：对 `visual.is_virtual()` 或 `col < visual.hang` 返回 `false`，与高亮绘制 1:1 对齐。
   - `src/ui/main_content/lx/input.rs`：
     - `draw_input`：遇到 `row.spacer` 跳过 `paint_line`；光标列 `content_x + row.hang + text_col`；
     - `paint_line`：起始列 `cx = x.saturating_add(row.hang)`。

### 5.4 边界与测试点

- **纯折行单元测试（`src/app/prompt/wrap.rs`）**：
  - 无序（`- ` / `* ` / `+ `）、嵌套缩进（`  - `）、有序（`1. ` / `10) `）、任务列表（`- [ ] ` / `- [x] `）的 `hang` 计算准确；
  - 窄宽下 `raw_hang + 4 > row_width` 自动退回 `hang = 0`，不崩溃、不挤死正文；
  - ASCII 词优先折行：`"  - 需要委派 explore 工具"` 不断在 `e/xplore`，保留尾随空格、零字节丢失；中文连续字符正常满宽折行；超长单词/URL 自动硬切；
  - 围栏代码块内禁用 `hang`、禁用 `spacer`、禁用词折。
- **Prompt 集成测试（`src/app/prompt/tests.rs` & `src/ui/right_panel/prompt/tests.rs`）**：
  - 连续多行列表项之间插入 1 行 `spacer`，单行短项（如 `- Reference:` / `- Location:`）之间不插 `spacer`，已有空行不双重留空；
  - `↑`/`↓` 跳过 `spacer` 并跨悬挂缩进保持垂直列；点击 `spacer` 与续行悬挂列定位光标准确；
  - 跨 `spacer` 框选复制出的文本无多余 `\n`；
  - `&&&` 模板块内的 `spacer` 行左侧粉色色条连续不断裂，续行文本从 `gutter + hang` 起绘制。
- **`lx` 输入框集成测试（`src/app/state/lx/tests.rs` & `src/ui/main_content/lx/tests.rs`）**：
  - 连续多行列表项折行带 `hang` 与 `spacer`，`cursor_visual` / `move_up` / `move_down` / `select_up` / `select_down` / `display_offset_at_cell` / `paste_hit_at` / `selection_contains_cell` 坐标全一致；
  - `Lx::plain()`（`AskEditor`）与 `LxInputMode::Shell` 保持纯折行不受影响；
  - 渲染网格验证续行前 `hang` 列为空白、`spacer` 行为空行、光标落点正确。

---

## 模块六：非目标与风险清单

### 5.1 非目标
- 不新增数据库表/列迁移、不新增 `Cargo.toml` 外部依赖。
- 不修改设置页前端表单结构（`streamIdleTimeoutMs` 保持完全兼容）。
- 不为 Todo `@` 面板接入文件/refDir/Skills/MCP 异步扫描。
- 不在展开芯片预览区内部嵌套包裹新的 `<pasted-*>` 标签。

### 5.2 风险与缓解
1. **单文件行数限制（≤1000 行）**：`src/chat/client/mod.rs` 当前接近 920 行，必须拆出 `src/chat/client/retry.rs`；`src/app/update/menu.rs` 与 `src/event/overlay.rs` 改动时同步核对行数，超限按职责拆分子模块。
2. **编辑器色板隔离**：新增 `style::template_field()` 必须用 ANSI `Color::Yellow`（非 `Rgb`），并纳入 `ui::style::tests` 校验。
3. **Todo 多行编辑条目 + 小高度面板**：借助 `command_panel` 自带的 `roomy` 退化机制与子画布锚定，确保即使窗口极矮（3 行高）也不会覆盖编辑行或越界 panic。
4. **选区右键菜单状态漂移**：在 `OverlayTarget` 携带 `Range<usize>` 快照，执行前再次验证字节边界与 `can_wrap_range` / `folded_tokens` 匹配，杜绝越界 panic。

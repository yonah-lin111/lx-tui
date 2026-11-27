# Web DeepSeek 暂停 Rewind 修复、Web `/report` 与欢迎页 Tab 二级切换 — 详细设计 (`design.md`)

- **特性目录**：`docs/feature/lx-web-rewind-report-and-tab/`
- **关联任务**：[`task.md`](task.md)
- **当前状态**：**已合并至 `dev`（2026-11-27，merge `881ec987`）；T1–T12 与 [`review.md`](review.md) 全部 18 项 P0–P3 修复已完成并通过自动化校验，worktree 与特性分支已清理；TUI 交互/外观仍需用户实机 `cargo run` 确认**
- **涉及模块**：
  - Web 驱动与事件层：`src/chat/web/{deepseek_helpers.js,deepseek_script.js,gemini_helpers.js,gemini_script.js,grok_script.js}`、`src/event/chat/web.rs`、`src/event/chat/web/runner.rs`、`src/event/chat/web/report.rs`（新增）、`src/event/chat/compact.rs`
  - 状态与纯逻辑层：`src/app/state/lx.rs`、`src/app/state/lx/web.rs`、`src/app/state/lx/slash.rs`、`src/app/state/lx/slash/parse.rs`、`src/app/state/lx/report.rs`、`src/app/paste/folded.rs`、`src/app/state/lx/folded.rs`、`src/app/effects.rs`、`src/chat/compact.rs`、`src/chat/agent/report.rs`
  - 更新路由层：`src/app/update/pane.rs`、`src/app/update/pane/entry.rs`、`src/app/update/chat/web.rs`、`src/app/update/chat/web_report.rs`（新增）、`src/app/update/chat/slash.rs`、`src/app/update/chat/mod.rs`、`src/event/mouse/press/lx.rs`
  - UI 与文案层：`src/ui/main_content/lx.rs`、`src/ui/main_content/lx/brand.rs`、`src/ui/main_content/lx/slash.rs`、`src/ui/main_content/lx/chat_bar.rs`、`src/ui/style.rs`、`src/ui/text.rs`、`src/ui/text/detail.rs`
  - 文档更新：`docs/web/web-deepseek.md`、`docs/web/web-gemini.md`、`docs/web/web-grok.md`
- **硬性约束**：
  - 不新增 SQLite 迁移；
  - 不新增 `src/event/mod.rs` 顶层 `AppEvent` 变体（复用 `AppEvent::AiWeb(AiWebEvent::ReportFinished { .. })`）；
  - 生产文件严格遵守 1000 行上限（见 §7）；
  - 所有用户可见文案与模型提示词一律英文，中文只用于代码注释与日志。

---

## 0. 代码库现状核验（基于 codegraph / codebase-memory-mcp）

| 事实维度 | 文件与行号 | 当前行数 | 与本设计的关系 |
| :--- | :--- | ---: | :--- |
| **DeepSeek `/rewind` 硬报错** | `src/chat/web/deepseek_script.js:750-776` | 932 | `userItems[EDIT_INDEX]` 不存在时直接 `emit({ event: 'error', message: 'DeepSeek /rewind target turn not found' })` 并返回；未回退普通发送，也未等待历史 DOM 挂载或停止在途生成。 |
| **DeepSeek `stop` 动作缺陷** | `src/chat/web/deepseek_helpers.js:296-314` | 537 | ① 原生 `button.click()` 未优先走 `__reactProps*.onClick`；② 兜底选择器 `.ds-button--primary:not(.ds-button--disabled)` 在无停止图标时会误点发送按钮；③ 点击后未等待 `.ds-icon-stop` 消失。 |
| **Gemini `/rewind` 已有 `missing_turn` 兜底** | `src/chat/web/gemini_script.js:462-474` | 704 | `missing_turn` 时自动回退普通发送（`EDIT_INDEX === 0` 先 `ensureFreshChat()`），但无 `ensureGeminiIdle()` 停稳等待与 `user-query` 挂载等待。 |
| **Grok `/rewind` 固定普通追加** | `src/app/update/chat/web.rs:345-367`、`src/chat/web/grok_script.js:432-443` | 825 / 726 | TUI 侧不设 `ai_web_edit_user_index`，不会命中 `missing_turn`；但若暂停竞态未停稳，`submitGrokPrompt` 找不到被停止按钮顶替的 `chat-submit`。 |
| **AI Web 取消时 `stop` 无站点级串行化** | `src/event/chat/web.rs:786-795`、`src/event/chat/web/runner.rs:18-43` | 916 / 226 | `cancel` 分支杀掉 `chat` 子进程后 `spawn_action(site, "stop")` fire-and-forget；紧接着 `/rewind` 重发时，新 `chat` 与旧 `stop` 在同一 `ego-browser` 站点任务空间内并发竞态，旧 `stop` 可能晚到反而把新轮次停掉。 |
| **AI Web `/` 命令白名单与提示** | `src/app/state/lx/slash.rs:535-557`、`src/app/update/chat/slash.rs:339-361`、`src/app/update/chat/web.rs:97-148`、`src/ui/text.rs:276-277` | 739 / 731 / 825 / 999 | 当前只放行 `/model`、`/new`、`/resume`、`/rewind`、`/rename`、`/exit`；需加入 `/report`（仅 Web 可见，不进 `SlashCommand::ALL`）。 |
| **详情 `/report` 参考实现** | `src/app/state/lx/report.rs:1-113`、`src/app/update/chat/detail_report.rs:1-401`、`src/event/chat/detail_report.rs:1-195`、`src/app/update/chat/report_fill.rs:1-129` | 113 / 401 / 195 / 129 | 一次性本地模型总结 + `RequestPurpose::Report` + `format_report_body` + `sanitize_report_text` + `truncate_report_body` + `insert_report_chip`。但 `execute_compact` 强依赖 SQLite（4 处硬依赖）。 |
| **报告折叠芯片** | `src/app/paste/folded.rs:25-106,540-565,757-909`、`src/app/state/lx/folded.rs:150-233`、`src/ui/style.rs:632-650` | 953 / 645 / 963 | 现有 `SubagentReport` / `BtwReport`；需补 `FoldedKind::WebReport`（标签 `pasted-web-report`，显示 `[Pasted web report N lines]`）。 |
| **欢迎页 `Tab` 与 `←`/`→` 路由** | `src/app/update/pane.rs:539-558,622-637`、`src/app/update/pane/entry.rs:8-172,239-270` | 893 / 270 | `←`/`→` 在空输入首页切 4 个一级入口；`Tab` 原来也切 4 个一级入口（`entry.next()`）；需移除 `Tab` 切一级 Agent，改为仅在 `LxEntry::AiWeb` 下切换一/二级下划线焦点。 |
| **欢迎页一级入口与 Web 二级站点绘制** | `src/ui/main_content/lx.rs:422-446`、`src/ui/main_content/lx/brand.rs:290-331,353-393` | 843 / 653 | `draw_entries` 与 `draw_ai_web_sites` 目前都无条件给选中项画下划线，导致 Web 页同时出现两条下划线；改为由 `show_underline: bool` 控制互斥显示。 |
| **接近 1000 行的文件** | `src/ui/text.rs` (999)、`src/chat/web/grok_helpers.js` (999)、`src/ui/style.rs` (963)、`src/app/state/lx.rs` (956)、`src/app/paste/folded.rs` (953) | — | 禁止越线；新文案落 `src/ui/text/detail.rs` (71)，新逻辑拆到独立子模块 `web_report.rs` / `event/chat/web/report.rs`。 |

---

## 1. 目标与非目标

### 1.1 目标

1. **修复 Web DeepSeek 暂停 + `/rewind` 后无法发送的问题，并消除 Gemini / Grok 的同源暂停竞态**：
   - 修复 DeepSeek `stop` 动作的 React 事件触发与误点发送按钮隐患；
   - 在事件层引入按 `AiWebSite` 隔离的 `stop` 完成屏障（`wait_pending_stop`），杜绝旧 `stop` 与新 `chat` 并发踩踏；
   - DeepSeek / Gemini / Grok 三站点在提交或编辑前均主动检查并停稳仍在进行的生成；
   - DeepSeek `/rewind` 在等待历史挂载后，若目标轮次仍不存在（`missing_turn`），对齐 Gemini 自动回退为普通发送（第 0 轮重置新对话，后续轮次经底部输入框发送），不再死循环报错卡死。
2. **为 Web 新增 `/report [note]` 命令，支持选择 `Native Agent` 或 `Hybrid Agent`**：
   - 仅在 `LxEntry::AiWeb` 下开放 `/report`（不影响 Native / Hybrid / Automation 主命令集）；
   - 命令菜单选中 `/report` 回显 `/report ` 与灰色 `[note]` 提示，回车（或直接输入 `/report` / `/report 备注` 回车）打开目标选择面板（`Native Agent` / `Hybrid Agent` / `Cancel`）；
   - 复用 `btw` / `subagent` 同款本地 API 模型一次性总结管线（纯内存 transcript，不走 SQLite、不污染网页云端历史）；
   - 生成期间留在原 Web 页面并展示生成进度（Toast + `chat_bar` `Generating report... (Ns)`）；成功后再将当前窗格切换至所选 `Native` / `Hybrid` 空白会话，并在主输入框顶部写入 `[Pasted web report N lines]` 折叠芯片（不自动发送）；失败则停留在原 Web 对话并 Toast 提示，不丢失上下文。
3. **重构欢迎页 `Tab` 键逻辑与 Web 两级下划线指示**：
   - 移除 `Tab` 切换一级 Agent（`Native / Hybrid / Automation / Web`）的能力；
   - 选中 `Web` 时，默认焦点在一级（下划线只在 `Web` 下方，二级站点行加粗高亮但无下划线）；按 `Tab` 切到二级（`Web` 下划线消失，下划线移到当前选中站点 `DeepSeek` / `Gemini` / `Grok` 下方），此时空输入框 `←`/`→` 循环切换站点；再次按 `Tab`（或 `Esc`、或点击一级入口、或开始聊天）回到一级，下划线回到 `Web` 下方；
   - 鼠标点击二级站点同步切站点并将下划线落到该站点下方（进入二级态）。

### 1.2 非目标

- 不改 Native / Hybrid / Automation 主输入框的 `/` 命令集合（`/report` 仅在 Web 主输入框与 Agents/BTW 详情 composer 出现）。
- 不新增 SQLite 表或迁移（Web 聊天与 Web 报告均纯内存）。
- 不为 Web `/report` 增加 `Resend / Regenerate` 历史缓存面板（报告成功后即切离 Web 窗格）。
- 不改 Grok `/rewind` 的“保留旧轮次 + 普通追加”核心语义（该语义由 Grok 网页端后端行为决定，见 `docs/web/web-grok.md` §7.2）。
- 不改 `Tab` 在非首页场景（`@` 提及、`/` 面板、`#` 块面板、Shell 模式排队）的既有行为。

---

## 2. Grill Me 已确认决策

| 编号 | 决策主题 | 用户确认结论 |
| :--- | :--- | :--- |
| **Q1** | Web `/report` 正文生成方式 | **方案 A**：复用 `btw`/`subagent` 同款**本地 API 模型一次性总结**，读取当前 Web 窗格内存历史转写为 transcript，不向网页发消息、不污染云端历史；未配置本地 API 模型时 Warning Toast 提示。 |
| **Q2** | 选中 Native/Hybrid 后的切换时机与落位 | **方案 A**：**先留在原 Web 页面后台生成**，总结成功后再将当前窗格切换到所选 `Native` / `Hybrid` 空白会话，并以折叠芯片 `[Pasted web report N lines]` 填入输入框顶部、不自动发送；失败则留在原 Web 对话不丢上下文；生成期间用户主动切走/新开会话则安全丢弃结果。 |
| **Q3** | `/` 菜单采纳 `/report` 的交互 | **方案 A**：与 `btw`/`subagent` 一致，采纳后回显 `/report ` 与灰色 `[note]` 提示，回车（无备注或带备注）弹出目标选择面板（`Native Agent` / `Hybrid Agent` / `Cancel`）。 |
| **Q4** | DeepSeek 暂停 + `/rewind` 修复与三站点加固边界 | **方案 A**：三站点统一加发前停稳保护（含事件层 `stop` 屏障与脚本侧 `ensure*Idle`）；DeepSeek 修复 `stop` 点击逻辑、增加历史 DOM 挂载等待、并对 `missing_turn` 对齐 Gemini 自动回退为普通发送。 |
| **Q5** | 欢迎页 `Tab` 与 Web 一/二级下划线交互 | **方案 A**：移除 `Tab` 切一级 Agent；仅 `Web` 选中时 `Tab` 在一级与二级之间切换下划线位置，二级态下空输入 `←`/`→` 切 `DeepSeek / Gemini / Grok`，再按 `Tab` 或 `Esc` 退回一级；鼠标点击二级站点同时把下划线切到二级。 |

---

## 3. 模块一：DeepSeek 暂停 + `/rewind` 修复与三站点同源加固

### 3.1 根因链路与三站点对比

#### 故障复现链路（对应用户截图）

```text
Turn 1 ("你有什么功能？") 完成 → SessionBound(ai-web-ds-<uuid>)
  │
Turn 2 ("最近有什么新闻") 发送 → run_chat 启动 ego-browser
  │
用户双击 Esc → StopPanel → Stop
  ├─ run_chat 立即 child.kill() + spawn_action("stop") [后台异步，无等待]
  └─ TUI 立即收到 StopReason::Cancelled → 窗格变 Idle，本地 messages = [U1, A1, U2, A2(cancelled)]
  │
用户立刻执行 /rewind → rewind_ai_web:
  ├─ messages.truncate(2) → [U1, A1]
  └─ ai_web_edit_user_index = Some(1)   ← 指向第 2 条用户消息 (0-based = 1)
  │
用户修改/直接按 Enter 重发 → try_send_ai_web:
  ├─ 消费 edit_user_index = Some(1)，本地追加 [U2', A2'(streaming)]
  └─ 启动新 run_chat (EDIT_INDEX = 1)
       ├─ [竞态 1] 上一次后台 stop 尚未结束，与新 chat 同抢一个 DeepSeek 标签页
       ├─ [缺陷 2] DeepSeek stop 用原生 .click() + 误兜底 .ds-button--primary
       ├─ [缺陷 3] 若 Turn 2 停止太早未上屏，或 DeepSeek 回滚了被中止的轮次，
       │           DOM 中只有 userItems = [U1]，userItems[1] == undefined
       └─ [缺陷 4] deepseek_script.js:769 命中 missing_turn 直接报错退出：
                   "DeepSeek /rewind target turn not found"
  │
结果：A2' 变为 Failed；用户再次 /rewind 仍然算出 edit_user_index = Some(1) → 陷入死循环无法发送！
```

#### 三站点同源排查矩阵

| 站点 | 会出现 `target turn not found` 吗？ | 会出现“暂停后立刻 `/rewind` 重发失败”吗？ | 原因与本次修复 |
| :--- | :--- | :--- | :--- |
| **DeepSeek** | **会（必现/高发）** | **会** | ① `missing_turn` 直接硬报错未回退普通发送；② `stop` 动作原生点击 + 误点主发送按钮；③ 无站点级 `stop` 串行屏障；④ 无历史 DOM 挂载等待与发前停稳检查。**本次全量修复。** |
| **Gemini** | **不会**（`gemini_script.js:462-474` 已有 `missing_turn` 回退普通发送） | **会（竞态偶发）** | ① 无站点级 `stop` 串行屏障；② 若网页仍在生成中，目标 `<user-query>` 的 Edit 按钮不可见/禁用，会报 `Gemini edit button not found for /rewind`；③ 导航 `/app/<id>` 后未等 `user-query` 挂载就查 `EDIT_INDEX`。**本次补齐屏障 + 停稳 + 历史等待。** |
| **Grok** | **不会**（TUI 侧 `rewind_ai_web` 固定不设 `edit_user_index`，走普通追加） | **会（竞态偶发）** | ① 无站点级 `stop` 串行屏障；② 若网页仍在生成中，`button[data-testid="chat-submit"]` 被停止按钮顶替，会报 `Grok send button not available or message not submitted`。**本次补齐屏障 + 发前停稳。** |

---

### 3.2 Rust 侧：按站点串行化 `stop` 屏障（`src/event/chat/web/runner.rs` & `web.rs`）

在 `src/event/chat/web/runner.rs` 中新增按 `AiWebSite` 索引的待完成 `stop` 跟踪器，确保同一站点的下一次 `run_chat` 启动前等待前一次取消触发的 `stop` 脚本收尾（带上限超时且可被本次取消打断）：

```rust
// src/event/chat/web/runner.rs

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use tokio::sync::watch;

/// 每个 AI Web 站点最近一次后台 `stop` 动作的完成通知通道。
fn pending_stops() -> &'static Mutex<HashMap<AiWebSite, watch::Receiver<bool>>> {
    static STOPS: OnceLock<Mutex<HashMap<AiWebSite, watch::Receiver<bool>>>> = OnceLock::new();
    STOPS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 触发后台 `stop` 动作并登记完成信号：避免下一轮 `run_chat` 与旧 `stop` 在同一任务空间并发踩踏。
pub(super) fn spawn_stop_action(site: AiWebSite) {
    let (tx, rx) = watch::channel(false);
    if let Ok(mut map) = pending_stops().lock() {
        map.insert(site, rx);
    }
    tokio::spawn(async move {
        run_action_with_timeout(
            site,
            ScriptParams {
                action: "stop",
                ..Default::default()
            },
            std::time::Duration::from_secs(8),
        )
        .await;
        let _ = tx.send(true);
    });
}

/// 若该站点仍有在途后台 `stop`，在启动新一轮 `run_chat` 前先等待其收尾（最多 6s，可被取消打断）。
/// 返回 `false` 表示等待期间本轮请求已被用户取消。
pub(super) async fn wait_pending_stop(
    site: AiWebSite,
    cancel: &mut watch::Receiver<bool>,
) -> bool {
    let rx = pending_stops()
        .lock()
        .ok()
        .and_then(|map| map.get(&site).cloned());
    let Some(mut rx) = rx else {
        return true;
    };
    if *rx.borrow_and_update() {
        return true;
    }
    let deadline = tokio::time::sleep(std::time::Duration::from_secs(6));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            changed = cancel.changed() => {
                if changed.is_err() || *cancel.borrow() {
                    return false;
                }
            }
            res = rx.changed() => {
                if res.is_err() || *rx.borrow_and_update() {
                    return true;
                }
            }
            () = &mut deadline => {
                tracing::debug!(?site, "ai web: timed out waiting for prior stop action; continuing");
                return true;
            }
        }
    }
}
```

在 `src/event/chat/web.rs` 的 `run_chat` 中：
1. 入口处（`spawn` `ego-browser nodejs` 之前）调用 `if !wait_pending_stop(site, cancel).await { finished(&sender, key, StopReason::Cancelled); return; }`；
2. 取消分支将 `spawn_action(site, ScriptParams { action: "stop", .. })` 改为 `spawn_stop_action(site)`。

---

### 3.3 DeepSeek 驱动修复（`src/chat/web/deepseek_helpers.js` & `deepseek_script.js`）

#### (1) `deepseek_helpers.js`：统一 React 点击、修复 `stop`、新增 `ensureDeepSeekIdle` 与 `waitDeepSeekHistoryReady`

```javascript
// src/chat/web/deepseek_helpers.js

// 1. 修复 ACTION === 'stop'：
//    - 严禁回退点击 `.ds-button--primary:not(.ds-button--disabled)`（空闲时那是发送按钮！）
//    - 优先触发 React __reactProps*.onClick，点击后轮询最多 2500ms 等待 .ds-icon-stop 消失。
async function stopDeepSeekGeneration(waitMs = 2500) {
  const clicked = await js(String.raw`
    (() => {
      const clickReact = (el) => {
        if (!el) return false;
        const pk = Object.keys(el).find((k) => k.startsWith('__reactProps'));
        if (pk && el[pk] && typeof el[pk].onClick === 'function') {
          el[pk].onClick({ stopPropagation() {}, preventDefault() {} });
        } else {
          el.click();
        }
        return true;
      };
      const labelled = Array.from(document.querySelectorAll('button, [role="button"], .ds-button')).find((el) => {
        const text = (el.getAttribute('aria-label') || '') + ' ' + (el.title || '');
        return text.toLowerCase().includes('stop') || text.includes('停止');
      });
      const button =
        document.querySelector('.ds-button--primary .ds-icon-stop')?.closest('button, [role="button"], .ds-button')
        || document.querySelector('.ds-icon-stop')?.closest('button, [role="button"], .ds-button')
        || labelled;
      return clickReact(button);
    })()
  `).catch(() => false);
  if (!clicked) return false;
  const deadline = Date.now() + waitMs;
  while (Date.now() < deadline) {
    const stillGenerating = await js(`Boolean(document.querySelector('.ds-icon-stop'))`).catch(() => false);
    if (!stillGenerating) return true;
    await new Promise((r) => setTimeout(r, 120));
  }
  return true;
}

// 2. 发前停稳：若页面仍在生成（上一次后台 stop 尚未落地），主动点停并等空闲。
async function ensureDeepSeekIdle() {
  const busy = await js(`Boolean(document.querySelector('.ds-icon-stop'))`).catch(() => false);
  if (!busy) return;
  await stopDeepSeekGeneration(4000);
  await new Promise((r) => setTimeout(r, 150));
}

// 3. 等待历史虚拟列表挂载稳定：防止切回 /a/chat/s/<id> 或 stop 后瞬间 DOM 尚未就绪而误判 missing_turn。
async function waitDeepSeekHistoryReady(minUserTurns) {
  const deadline = Date.now() + 3500;
  let prevTotal = -1;
  let stable = 0;
  while (Date.now() < deadline) {
    const counts = await js(String.raw`
      (() => {
        const items = Array.from(document.querySelectorAll('[data-virtual-list-item-key]'));
        const users = items.filter((el) => !el.querySelector('.ds-markdown, .ds-think-content')).length;
        return { total: items.length, users };
      })()
    `).catch(() => null);
    if (counts && counts.users >= minUserTurns) {
      return;
    }
    const total = counts ? counts.total : -1;
    if (total > 0 && total === prevTotal) {
      stable += 1;
      if (stable >= 3) return;
    } else {
      stable = 0;
      prevTotal = total;
    }
    await new Promise((r) => setTimeout(r, 150));
  }
}
```

#### (2) `deepseek_script.js`：发前停稳 + 历史等待 + `missing_turn` 对齐 Gemini 回退普通发送

在 `ensureDeepSeekComposer()` 通过后、提交/编辑前执行：

```javascript
// src/chat/web/deepseek_script.js
await ensureDeepSeekIdle();
if (EDIT_INDEX >= 0) {
  await waitDeepSeekHistoryReady(EDIT_INDEX + 1);
}
```

然后修改 `EDIT_INDEX >= 0` 分支（750–808 行）：
1. 识别用户消息项时保持过滤助手节点（含 `.ds-markdown, .ds-think-content`），但注意：若某助手节点因提前停止只剩下无 `.ds-markdown` 的空/中止提示（没有编辑按钮），通过 `userItems` 定位时应过滤掉“明确带助手特征（如 `.ds-message-feedback` / `.ds-icon-regenerate` / 无用户气泡特征）”的节点，避免把被中止的空助手占位误算成用户消息！
2. 定位 `target = userItems[EDIT_INDEX]`：
   - 若 `!target`（返回 `missing_turn`）：**不再 `emit({ event: 'error', message: 'DeepSeek /rewind target turn not found' })`！**
     - 若 `EDIT_INDEX === 0`：调用 `await ensureFreshChat()` 确保处于干净空白页，并刷新 `window.__lxDeepSeekStream.seenKeys` 为空集；
     - 若 `EDIT_INDEX > 0`：刷新 `window.__lxDeepSeekStream.seenKeys` 为当前全部 `[data-virtual-list-item-key]` 键集合；
     - 保持 `submittedViaEdit = false`，自然落入下方 `if (!submittedViaEdit)` 底部输入框普通发送路径！
   - 若 `no_button`（可能是刚停完 React 操作栏还没重新渲染）：再调用一次 `await ensureDeepSeekIdle()` + 等待 300ms 重试查找一次编辑按钮；若仍找不到且 `EDIT_INDEX === 0`，同样回退 `ensureFreshChat()` + 普通发送；若 `EDIT_INDEX > 0` 仍无按钮，才返回清晰错误 `'DeepSeek edit button not found for /rewind'`（避免在云端已存在该轮次时盲目追加造成重复气泡）。

---

### 3.4 Gemini & Grok 驱动同源加固

1. **Gemini（`src/chat/web/gemini_helpers.js` & `gemini_script.js`）**：
   - `gemini_helpers.js` 新增 `stopGeminiGeneration(waitMs)` 与 `ensureGeminiIdle()`：`ACTION === 'stop'` 点击停止后等待最多 2500ms 至停止按钮与 `[aria-busy="true"]` 消失；`ensureGeminiIdle()` 在 `gemini_script.js` 发送/编辑前执行，确保编辑按钮恢复可用。
   - `gemini_script.js` 在 `EDIT_INDEX >= 0` 时增加最多 3000ms 的 `user-query` 挂载等待（避免导航 `/app/<id>` 后误判 `missing_turn`），并保留既有的 `missing_turn` 回退普通发送逻辑。
2. **Grok（`src/chat/web/grok_script.js`，`grok_helpers.js` 已 999 行不增加行数）**：
   - `grok_script.js` 新增 `ensureGrokIdle()`：在 `syncComposerAttachments()` / `fillGrokPrompt()` 之前，若 `await grokActiveStop()` 为真，点击停止按钮并轮询最多 4000ms 等待 `grokActiveStop()` 变为 `false`，避免 `chat-submit` 被停止按钮遮挡而报错。

---

## 4. 模块二：Web `/report [note]` 命令与目标选择（Native / Hybrid）

### 4.1 端到端交互流

```text
[Web 聊天页（DeepSeek / Gemini / Grok，已有 ≥1 轮完整对话）]
  │
  ├─ 用户输入 `/` → 命令面板仅显示 Web 允许命令（含新增 `/report`）
  ├─ 选中 `/report` 按 Enter / Tab → 输入框回显 `/report `，光标后显示灰色 `[note]` 提示
  ├─ 用户直接 Enter（无备注）或输入备注后 Enter（支持多行备注）：
  │     ├─ 预检：
  │     │    1. loading_session / request.is_busy() → Warning Toast: LX_WEB_REPORT_BUSY
  │     │    2. 已有 web_report 在途 → Warning Toast: LX_WEB_REPORT_RUNNING
  │     │    3. note.len() > MAX_MESSAGE_BYTES → Warning Toast: LX_REPORT_NOTE_LIMIT
  │     │    4. 当前内存 messages 中无完整问答轮次 → Warning Toast: LX_WEB_REPORT_EMPTY
  │     └─ 预检通过 → 清空输入框，在主输入框上方打开 `SlashPanel::WebReport`：
  │
  │         ╭ Report ────────────────────────────── web ╮
  │         │ ❯ Native Agent                            │
  │         │   Hybrid Agent                            │
  │         │   Cancel                                  │
  │         ╰ ↑↓ select · ↵ generate · esc close ───────╯
  │
  ├─ 用户操作目标选择面板：
  │     ├─ Esc 或选 Cancel → 关闭面板，留在 Web 原状
  │     └─ 选 Native Agent / Hybrid Agent 回车（或鼠标左键点击）：
  │           1. 关闭面板
  │           2. 构建纯内存 WebReportTranscript（仅含 status=="complete" 轮次，遵守 120k 字符上限）
  │           3. 登记 `lx.web_report = Some(WebReportRunning { operation_id, source_session_id, site, target_entry, started_at_ms, elapsed_ms: Some(0) })`
  │           4. 弹 Default Toast `Generating report…`，`chat_bar` 显示扫描动画 `Generating report... (Ns)`
  │           5. 入队 `Effect::GenerateWebReport { .. }`
  │
  ├─ 事件层 (`src/event/chat/web/report.rs`)：
  │     1. 解析本地 API 模型：`pane.lx.chat.effective_selection(&state.models).or_else(|| state.models.default_selection())` → `FrozenModel::resolve`
  │        若未配置本地模型 → 立即回投 `AiWebEvent::ReportFinished { result: Err(LX_CHAT_NO_MODEL) }`
  │     2. 拼装来源头：`web_report_header(site_label, session_title)` → `"[Web report] DeepSeek · DeepSeek功能概览"`
  │     3. 复用 `compact::report_request_from_transcript(...)` + 共享 `run_one_shot_report_stream(...)`（不碰 SQLite、不发网页消息）
  │     4. 成功输出经 `validate_report` → `format_report_body(header, summary, &[], 0)` → `sanitize_report_text` → `truncate_report_body`
  │     5. 回投 `AppEvent::AiWeb(AiWebEvent::ReportFinished { pane, operation_id, result })`
  │
  └─ 主循环处理 `AiWebEvent::ReportFinished` (`src/app/update/chat/web_report.rs`)：
        1. 校验 `target.lx.web_report` 存在且 `operation_id`、`entry == AiWeb`、`site`、`source_session_id` 全部匹配；不匹配则静默丢弃（用户已主动切走/新开会话）
        2. 取出并清空 `target.lx.web_report = None`
        3. 若 `Err(msg)` → 留在原 Web 页面，弹 Danger/Warning Toast 展示错误原因，上下文完整保留
        4. 若 `Ok(body)`：
             a. `crate::app::update::set_lx_entry(state, pane, pending.target_entry)`（切换当前窗格到 Native 或 Hybrid 空白新会话）
             b. `target.lx.insert_report_chip(FoldedKind::WebReport, &source, &body)`（在主输入框顶部插入 `[Pasted web report N lines]` 折叠芯片，不自动发送）
             c. 弹 Default Toast `text::detail::LX_REPORT_FILLED` (`"Report added to input"`)
```

---

### 4.2 关键数据结构与代码设计

#### (1) `SlashCommand::Report` 与解析（`src/app/state/lx/slash.rs` & `parse.rs`）

- 在 `SlashCommand` 枚举新增 `Report` 变体（**不加入 `SlashCommand::ALL`**，以免污染 Native / Hybrid / Automation 的主命令列表，与 `Agent`/`Reset`/`Tasks`/`Stop` 的组织方式一致）：
  - `name()` => `"report"`
  - `aliases()` => `&[]`
  - `text()` => `"/report"`
  - `description()` => `"Summarize this chat and send to Native or Hybrid"`
  - `echo_prefix()` => `Some("/report ")`
  - `argument_hint()` => `Some(crate::ui::text::detail::LX_REPORT_ARG_HINT)`（`"[note]"`）
- 在 `SlashPanel::command_entries_for(entry, query)` 中，当 `entry == LxEntry::AiWeb` 时，使用专门常量 `AI_WEB_COMMANDS`（`[Model, Resume, New, Rewind, Rename, Report, Exit]`）按 `command_score` / `alias_prefix_score` 排序生成 `SlashEntry::Command` 列表。
- 在 `src/app/state/lx/slash/parse.rs` 新增整段解析函数：
  ```rust
  /// 解析 Web 主输入框的 `/report [note]` 命令；支持多行备注，与详情 composer 保持一致。
  pub fn parse_report_command(input: &str) -> Option<&str> {
      let trimmed = input.trim_start_matches([' ', '\t']);
      let line = trimmed.strip_prefix('/')?;
      let (word, rest) = line
          .split_once(char::is_whitespace)
          .map_or((line, ""), |(word, rest)| (word, rest));
      if !word.eq_ignore_ascii_case("report") {
          return None;
      }
      Some(rest.trim())
  }
  ```
- 注意在 `src/app/update/chat/web.rs:97` 中，原来有 `if !draft.contains('\n') && draft.trim_start().starts_with('/')` 仅解析单行命令；`/report` 支持多行备注，因此应在 `try_send_ai_web` 入口最前面（在单行命令检查之前）优先调用 `web_report::try_submit(state, pane, &draft)`，确保 `/report` 无论单行还是多行备注都能命中且绝不误发到网页端！
- 在 `src/app/update/chat/slash.rs:339`（`apply_slash_command`）放行 `SlashCommand::Report`（仅当 `entry == LxEntry::AiWeb` 时回显 `/report ` 并关闭命令面板，同 `SlashCommand::Btw`）。

#### (2) 目标选择面板 `WebReportPanel`（`src/app/state/lx/report.rs`）

```rust
// src/app/state/lx/report.rs

/// Web `/report` 目标选择动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebReportTarget {
    Native,
    Hybrid,
    Cancel,
}

impl WebReportTarget {
    pub const ALL: [Self; 3] = [Self::Native, Self::Hybrid, Self::Cancel];
}

/// Web `/report` 目标选择面板（挂载于主输入框 `SlashPanel::WebReport`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebReportPanel {
    pub window: PanelWindow,
    pub actions: Vec<WebReportTarget>,
    /// `/report [note]` 的已 trim 备注。
    pub note: String,
}

impl WebReportPanel {
    pub fn new(note: String) -> Self {
        Self {
            window: PanelWindow::new(0),
            actions: WebReportTarget::ALL.to_vec(),
            note,
        }
    }

    pub fn len(&self) -> usize {
        self.actions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    pub fn active_target(&self) -> WebReportTarget {
        self.actions
            .get(self.window.active)
            .copied()
            .unwrap_or(WebReportTarget::Cancel)
    }

    pub fn move_active(&mut self, delta: isize) -> bool {
        let before = self.window.active;
        self.window.move_active(delta, self.actions.len());
        self.window.active != before
    }

    pub fn set_active(&mut self, index: usize) -> bool {
        if index >= self.actions.len() || self.window.active == index {
            return false;
        }
        self.window.set_active(index);
        true
    }
}
```

#### (3) 在途状态 `WebReportRunning`（`src/app/state/lx/web.rs`）与 `Lx` 接线

```rust
// src/app/state/lx/web.rs

/// Web `/report` 纯内存报告生成在途状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebReportRunning {
    pub operation_id: String,
    pub source_session_id: Option<String>,
    pub site: AiWebSite,
    pub target_entry: super::LxEntry,
    pub started_at_ms: i64,
    pub elapsed_ms: Option<i64>,
}
```

- 在 `Lx`（`src/app/state/lx.rs`）新增 `pub web_report: Option<WebReportRunning>`；
- 在 `LxChat` 心跳推进（`src/app/update/chat/mod.rs` 的 `advance_lx_loading` 与 `src/app/state.rs` 的 `has_streaming_lx`）纳入 `lx.web_report.is_some()`，使 `chat_bar` 实时渲染 `Generating report... (Ns)` 与扫描高亮帧；
- 在 `set_lx_entry`（跨入口）、`set_ai_web_site`（切站点）、`new_session`、`/resume` 加载完成（`on_ai_web_session_loaded`）时一律重置 `pane.lx.web_report = None`。

#### (4) 折叠芯片 `FoldedKind::WebReport`（`src/app/paste/folded.rs` & `src/ui/style.rs`）

- `src/app/paste/folded.rs`：
  - 新增枚举变体 `FoldedKind::WebReport`；
  - `tag_name()` => `Cow::Borrowed("pasted-web-report")`；
  - `chip_word()` => `"web report"`（显示 `[Pasted web report N lines]` / `[Pasted web report 1 line]`）；
  - `is_report()` => `matches!(self, Self::SubagentReport | Self::BtwReport | Self::WebReport)`；
  - `from_name()` => `"subagent-report" | "btw-report" | "web-report" => None`；
  - `try_parse_token()`：新增 `<pasted-web-report source="` 分支走 `parse_report_header`；
  - `compute_id()`：`FoldedKind::WebReport => 6u8`（保持既有变体哈希稳定）。
- `src/app/state/lx/folded.rs`：`strip_report_chips` 改用 `token.kind.is_report()`，自动覆盖 `WebReport`。
- `src/ui/style.rs`：`pasted_color_pair` 新增 `FoldedKind::WebReport => (Color::LightCyan, Color::Indexed(23))`（青色系与 `SubagentReport` 品红、`BtwReport` 亮蓝清晰区分）。

#### (5) 内存态 Transcript 与无 SQLite 共享总结流（`src/chat/compact.rs` & `src/event/chat/compact.rs` & `src/event/chat/web/report.rs`）

1. **`src/chat/compact.rs` 新增纯函数 `web_report_transcript`**：
   ```rust
   /// 从 Web 内存消息视图构建有界报告转写文本（只含完整 user/assistant 轮次，按 MAX_TRANSCRIPT_CHARS 截老留新）。
   #[derive(Debug, Clone, PartialEq, Eq)]
   pub struct WebReportTranscript {
       pub transcript: String,
       pub start_sequence: i64,
       pub end_sequence: i64,
       pub message_count: usize,
       pub omitted_turns: usize,
   }

   pub fn web_report_transcript(
       messages: &[crate::app::state::ChatMessageView],
   ) -> Option<WebReportTranscript> { ... }
   ```
   - 按 `turn_index` 分组：仅保留包含 `role == "user"` 且 `status == "complete"` 与 `role == "assistant"` 且 `status == "complete"` 且正文非空的完整轮次（过滤失败、取消、流中与空轮次）；
   - 每轮渲染为 `User:\n<user_text>\n\nAssistant:\n<assistant_text>`（忽略思考块 `PartKind::Reasoning`，只取正文 `PartKind::Text`，若有图片/文件附件追加简短 `[Attachments: ...]` 标注）；
   - 遵循 `MAX_TRANSCRIPT_CHARS`（120,000 字符），超限时从最老完整轮次起丢弃并累加 `omitted_turns`。

2. **`src/event/chat/compact.rs` 抽取共享流函数 `run_one_shot_report_stream`**：
   - 将 `run_compact` 第 190–299 行中不依赖 SQLite 的“一次性模型调用 + 超时 + 禁止工具调用校验 + `validate_report` + `format_report_body` + `sanitize_report_text` + `truncate_report_body`”抽成 `pub(super) async fn run_one_shot_report_stream(...) -> Result<String, String>`；
   - `run_compact`（`report == true` 时）与新建的 `src/event/chat/web/report.rs` 共享该函数，确保 Web `/report` 与 `btw`/`subagent` `/report` 在提示词、长度上限、净化与错误处理上完全同源。

3. **`src/event/chat/web/report.rs`（新文件，~130 行）**：
   - 消费 `Effect::GenerateWebReport`：
     - 解析模型：`pane.lx.chat.effective_selection(&state.models).or_else(|| state.models.default_selection())` → `FrozenModel::resolve(&state.models, &selection)`；
     - 无可用模型直接回投 `AiWebEvent::ReportFinished { pane, operation_id, result: Err(text::LX_CHAT_NO_MODEL.to_string()) }`；
     - 构造 `chat_request = compact::report_request_from_transcript(...)` 与 `header = crate::chat::agent::web_report_header(&site_label, session_title.as_deref())`；
     - `tokio::spawn` 执行 `run_one_shot_report_stream(...)`，完成后回投 `AppEvent::AiWeb(AiWebEvent::ReportFinished { pane, operation_id, result })`。

---

## 5. 模块三：欢迎页移除 `Tab` 切 Agent，改为 Web 一级/二级下划线切换

### 5.1 状态与模型

1. **`src/app/state/lx/web.rs`**：为 `AiWebSite` 新增循环切换方法：
   ```rust
   impl AiWebSite {
       /// 二级焦点下 `→` 循环切换站点（`Deepseek → Gemini → Grok → Deepseek`）。
       pub const fn next(self) -> Self {
           match self {
               Self::Deepseek => Self::Gemini,
               Self::Gemini => Self::Grok,
               Self::Grok => Self::Deepseek,
           }
       }

       /// 二级焦点下 `←` 循环切换站点（`Deepseek → Grok → Gemini → Deepseek`）。
       pub const fn prev(self) -> Self {
           match self {
               Self::Deepseek => Self::Grok,
               Self::Gemini => Self::Deepseek,
               Self::Grok => Self::Gemini,
           }
       }
   }
   ```
2. **`src/app/state/lx.rs`**：在 `Lx` 新增字段：
   ```rust
   /// 欢迎页选中 `Web` 时，焦点是否位于二级站点行（`DeepSeek / Gemini / Grok`）。
   ///
   /// `false`（默认）：下划线在 `Web` 下方，`←`/`→` 切换 4 个一级入口；
   /// `true`：`Web` 下划线消失、下划线落在当前选中站点下方，`←`/`→` 循环切换站点。
   pub ai_web_site_focus: bool,
   ```
   - 同步修订 `LxEntry::next` 文档注释（去掉过时的 `Tab` 说明，只保留 `→`）。

### 5.2 键盘与鼠标交互矩阵

#### 键盘交互（`src/app/update/pane.rs`）

前置通用欢迎页无浮层条件 `home_nav_ready`：
```rust
let home_nav_ready = !panel_open
    && lx.is_home()
    && !lx.shell_mode()
    && !lx.mention_visible()
    && !lx.refer_active()
    && lx.slash.is_none()
    && !lx.chat.request.is_busy()
    && lx.chat.pending_shells.is_empty()
    && !lx.chat.has_running_shell();
```

| 按键 | 条件 | 新行为 |
| :--- | :--- | :--- |
| **`Tab`** | `home_nav_ready && lx.entry == LxEntry::AiWeb` | **切换层级**：`lx.ai_web_site_focus = !lx.ai_web_site_focus`（在一级 `Web` 与二级站点之间往返切换下划线）。 |
| **`Tab`** | `home_nav_ready && lx.entry != LxEntry::AiWeb` | **静默无动作**（彻底移除 `Tab` 切换一级 Agent）。 |
| **`Tab`** | 非上述条件（如 Shell 模式排队、面板打开等） | 保持原逻辑（面板采纳已在上游分支处理；Shell 模式走 `super::chat::queue_shell`）。 |
| **`←` / `→`** | `home_nav_ready && lx.input.is_empty() && lx.entry == LxEntry::AiWeb && lx.ai_web_site_focus` | **切换 Web 二级站点**：调用 `entry::set_ai_web_site(state, pane_id, next_site)`，并**保持 `ai_web_site_focus = true`**。 |
| **`←` / `→`** | `home_nav_ready && lx.input.is_empty()`（一级态或非 Web 入口） | **切换一级入口**：调用 `entry::set_lx_entry(state, pane_id, next)`（`ai_web_site_focus` 复位为 `false`）。 |
| **`Esc`** | 无选区/无面板/无展开芯片，`lx.is_home() && lx.entry == LxEntry::AiWeb && lx.ai_web_site_focus` | **退出二级态回到一级**：`lx.ai_web_site_focus = false`，下划线回到 `Web` 下方。 |

#### 鼠标与生命周期复位

| 触发点 | `ai_web_site_focus` 变化 | 说明 |
| :--- | :--- | :--- |
| 鼠标点击一级入口（`set_lx_entry`） | 置为 `false` | 包括重复点击 `Web` 本身：无论是否跨入口，点一级 `Web` 都应让下划线回到一级 `Web` 下方。 |
| 鼠标点击二级站点（`press/lx.rs` → `set_ai_web_site`） | 置为 `true` | 即使点击的是当前已选中站点，也将下划线落到该二级站点下方（进入二级态，与 `←`/`→` 焦点统一）。 |
| 开始发送聊天（`try_send_ai_web`）、`/new`（`new_session`）、`/resume` 加载（`on_ai_web_session_loaded`） | 置为 `false` | 离开首页或重置会话后回到默认一级态。 |

### 5.3 下划线互斥渲染（`src/ui/main_content/lx/brand.rs` & `lx.rs`）

- 修改 `brand::draw_entries` 签名新增 `show_underline: bool`：
  ```rust
  pub(super) fn draw_entries(
      grid: &mut Grid,
      selected: LxEntry,
      entries: &[(LxEntry, Rect)],
      horizontal: bool,
      show_underline: bool,
  ) {
      // ... 文字渐变加粗仍按 `*entry == selected` 绘制 ...
      if show_underline && *entry == selected {
          // 绘制 ENTRY_UNDERLINE ('─')
      }
  }
  ```
- 修改 `brand::draw_ai_web_sites` 签名新增 `show_underline: bool`：
  ```rust
  pub(super) fn draw_ai_web_sites(
      grid: &mut Grid,
      rect: Rect,
      selected: crate::app::state::AiWebSite,
      show_underline: bool,
  ) {
      // ... 文字品牌渐变与加粗仍按 `*site == selected` 绘制 ...
      if show_underline && is_selected && can_underline {
          // 绘制 ENTRY_UNDERLINE ('─')
      }
  }
  ```
- `src/ui/main_content/lx.rs` 调用处：
  ```rust
  let web_sub_focus = lx.entry == LxEntry::AiWeb && lx.ai_web_site_focus;
  brand::draw_entries(&mut grid, lx.entry, &lay.entries, lay.horizontal, !web_sub_focus);
  if let Some(rect) = lay.inventory {
      match lx.entry {
          LxEntry::AiWeb => {
              brand::draw_ai_web_sites(&mut grid, rect, lx.ai_web_site, web_sub_focus)
          }
          ...
      }
  }
  ```
- **布局稳定性保证**：`page_layout.rs` 对一级与二级行仍照常预留 `UNDERLINE_ROWS = 1`，因此按 `Tab` 切换焦点层时页面**零抖动**，仅有 `─` 下划线在 `Web` 与当前 Web 站点底部平滑切换。

---

## 6. 失败模式、边界条件与不变量

| 编号 | 场景 / 失败模式 | 预期处理与不变量 |
| :--- | :--- | :--- |
| **E1** | DeepSeek 第 1 轮还没绑定云端 `session_id` 就暂停并 `/rewind` 重发 | `EDIT_INDEX = 0` 且 `SESSION_ID = ""`；若 DOM 无该轮次，`missing_turn` 触发 `ensureFreshChat()` 并回退底部输入框普通发送，不会报错卡死。 |
| **E2** | DeepSeek / Gemini / Grok 暂停后 100ms 内立刻 `/rewind` 重发 | `wait_pending_stop` 等待前一次后台 `stop` 完成（最多 6s，可被新取消打断），随后脚本侧 `ensure*Idle()` 二次确认停止图标消失后再编辑或提交。 |
| **E3** | DeepSeek 网页端已存在第 N 轮（`EDIT_INDEX > 0`），但停止瞬间编辑按钮尚未挂出 | `ensureDeepSeekIdle()` + 300ms 重试查找；若确实找不到气泡（`missing_turn`）则回退普通发送；若气泡存在但始终不可编辑则返回明确错误避免重复气泡。 |
| **E4** | Web 对话只有 1 轮且已失败/被取消，用户执行 `/report` | `web_report_transcript` 返回 `None` → 预检直接弹 Warning Toast `No completed conversation to report yet`，不打开目标选择面板、不发模型请求。 |
| **E5** | Web `/report` 选完目标后，用户尚未配置任何本地 API 模型 | 事件层立即回投 `Err(LX_CHAT_NO_MODEL)` → 留在原 Web 页面并弹 Warning Toast，不清空 Web 对话。 |
| **E6** | Web `/report` 生成中用户又敲 `/report` 或主动切到 Native / 切到 Gemini / 点 `/new` | 重复 `/report` 被 `lx.web_report.is_some()` 拦住并提示 `A report is already generating`；主动切走/切站/新会话会清空 `web_report`，迟到的 `ReportFinished` 按 `operation_id` 校验不通过并静默丢弃。 |
| **E7** | Web `/report` 成功后切到 Native/Hybrid，输入框里原本有旧草稿 | `set_lx_entry` 切入空白目标会话，`insert_report_chip` 写入 `[Pasted web report N lines]` 芯片（光标落在芯片后），不自动发送；之后用户若在 Native/Hybrid 执行 `/new` 或 `/resume`，`strip_report_chips` 自动清理该芯片。 |
| **E8** | 在 Web 欢迎页输入框已输入文字（非空），按 `Tab` 或 `←`/`→` | `←`/`→` 正常移动输入光标（不切站点也不切一级入口）；`Tab` 在非空输入时同样不切换 `ai_web_site_focus`（与 `←`/`→` 判空口径严格一致，避免出现焦点下划线跳到站点却无法用方向键切站的假死陷阱）；`@`/`/`/`#` 面板打开时 `Tab` 仍由面板优先消费。 |
| **E9** | Web 欢迎页处于二级态（下划线在 `Gemini` 下），用户鼠标点一级 `Web` | `set_lx_entry(state, pane, LxEntry::AiWeb)` 虽然 `crossing == false`，仍必须把 `ai_web_site_focus = false`，使下划线回到 `Web` 下方；反之点击二级站点仅在 `is_home()` 为真时才进入二级态，且矮屏/多行输入无二级下划线空间时自动保留一级下划线不双灭。 |
| **E10** | DeepSeek / Gemini `EDIT_INDEX === 0` 触发 `ensureFreshChat()` 回退，或 `KEEP_FILES` 非空 | 触发 `ensureFreshChat()` 后必须重新校验 composer、重新同步模型/思考档位并重新挂载流采集器与 `runId`（防整页跳转销毁 `window.__lx*Stream`）；若 `KEEP_FILES.length > 0` 则禁止静默回退底部输入框并显式报错提示。 |

---

## 7. 文件行数预算与模块拆分（严格遵守 1000 行上限）

| 文件 | 现有行数 | 预计变动 | 改后预计 | 处理策略 |
| :--- | ---: | ---: | ---: | :--- |
| `src/ui/text.rs` | 999 | 0 行（仅改 1 行字符串） | **999** | 新文案全部放入 `src/ui/text/detail.rs`（71 → ~95） |
| `src/chat/web/grok_helpers.js` | 999 | 0 行 | **999** | Grok 停稳助手写在 `src/chat/web/grok_script.js`（726 → ~760） |
| `src/chat/web/deepseek_script.js` | 932 | +25 行 | **~957** | `stopDeepSeekGeneration` / `ensureDeepSeekIdle` / `waitDeepSeekHistoryReady` 写在 `deepseek_helpers.js`（537 → ~615） |
| `src/app/state/lx.rs` | 956 | +8 行 | **~964** | 仅加 `ai_web_site_focus` 与 `web_report` 字段 |
| `src/app/paste/folded.rs` | 953 | +22 行 | **~975** | 仅加 `FoldedKind::WebReport` 编解码分支 |
| `src/ui/style.rs` | 963 | +1 行 | **~964** | 仅加 `FoldedKind::WebReport` 色对 |
| `src/ui/main_content/lx/slash.rs` | 934 | +28 行 | **~962** | 仅加 `SlashPanel::WebReport` 渲染分支 |
| `src/event/chat/web.rs` | 916 | +18 行 | **~934** | 报告执行逻辑独立至新文件 `src/event/chat/web/report.rs`（~130 行） |
| `src/app/update/chat/web.rs` | 825 | +10 行 | **~835** | 报告更新逻辑独立至新文件 `src/app/update/chat/web_report.rs`（~180 行） |
| `src/app/update/chat/mod.rs` | 930 | +15 行 | **~945** | 仅加 `pub mod web_report;` 导出与 loading tick 接线 |
| `src/app/update/pane.rs` | 893 | +25 行 | **~918** | 仅调整 `Tab`、`←`/`→`、`Esc` 与 `SlashPanel::WebReport` 守卫 |
| `src/event/chat/web/runner.rs` | 226 | +65 行 | **~291** | 站点级 `PENDING_STOPS` 屏障与带超时 action 执行 |
| `src/chat/compact.rs` | 758 | +85 行 | **~843** | `WebReportTranscript` 与纯内存转写构造 |
| `src/event/chat/compact.rs` | 571 | +15 行 | **~586** | 抽出 `pub(super) async fn run_one_shot_report_stream` |

# Settings Sandbox 脏点误报修复、`lx` 消息列表 `Cmd+C` 复制修复与 `lx` 设置生效机制分析 — 设计文档

> 状态：**已完成，等待用户确认是否合并到 `dev`**（工作区：`.worktrees/sandbox-dirty-lx-copy-and-settings-reload`，分支：`feature/sandbox-dirty-lx-copy-and-settings-reload`；Bug 1 与 Bug 2 已按 [task.md](task.md) 完成实现、单测与门禁校验；需求三本次仅输出完整分析与未来改造蓝图，不改跨进程重载代码）
> 日期：2026-11-19
> 参考源码仓库（均已通过 `codebase-memory-mcp` / `codegraph` 与源码实查核验）：
> - `/Users/yonah/projects/agent/codex-main`（`codex-rs/tui/src/app/session_lifecycle.rs`、`codex-rs/tui/src/app/new_session.rs`、`codex-rs/tui/src/app/config_persistence.rs`、`codex-rs/core/src/config/runtime_refresh.rs`、`codex-rs/core/src/session/config_refresh.rs`、`codex-rs/core/src/session/turn_context.rs`、`codex-rs/app-server/src/skills_watcher.rs`）
> - `/Users/yonah/projects/agent/openclaude-main`（`src/utils/settings/changeDetector.ts`、`src/utils/settings/applySettingsChange.ts`、`src/utils/skills/skillChangeDetector.ts`、`src/commands/clear/conversation.ts`、`src/services/mcp/useManageMCPConnections.ts`）
> - `/Users/yonah/projects/agent/opencode-dev`（`packages/core/src/config.ts`、`packages/core/src/config/watch.ts`、`packages/core/src/session/runner/llm.ts`、`packages/core/src/session/context.ts`、`packages/core/src/permission.ts`）
> 执行任务清单见 [task.md](task.md)。

---

## 0. 现状核实（写设计前已逐项核对代码）

| 需求 | 核实事实 | 现有代码位置 | 对本设计的影响 |
| :--- | :--- | :--- | :--- |
| 需求一<br>Sandbox 黄点 | `GET /api/sandbox` 与 `PUT /api/sandbox` 统一调用 `body()`，其中 `serde_json::to_value(settings)` 因未启用 `preserve_order` 使用 `BTreeMap`，输出字段按**字母序**排列（`escalation, mode, network_access, writable_roots`） | `src/settings/service/sandbox.rs:99-101`<br>`Cargo.toml:24` | 服务端响应中的 `payload.config` 键序恒为字母序，与落盘文件声明序不同 |
| 需求一<br>Sandbox 黄点 | 前端 `loadSandbox()` 与 `saveSandbox()` 直接把原始 `payload.config` 深拷贝给 `sandboxBaseline`，而 `sandboxValues()` 构造的对象字面量键序为 `mode, network_access, escalation, writable_roots`；`sandboxDirty()` 直接比对 `JSON.stringify(sandboxValues()) !== JSON.stringify(sandboxBaseline)` | `assets/settings_sandbox.js:30-45, 97-137` | 键序恒不同 ⇒ 一打开 Sandbox 页即触发 `.dirty` 黄点，且点击 `Save` / `Reset` 后仍恒为脏，甚至导致全局 `anySettingsDirty()` 恒真 |
| 需求一<br>Sandbox 黄点 | `assets/settings_sandbox.js:139` 存在空壳函数 `updateSandboxDirtyDots() {}`，并在 `assets/settings.js:144` 被调用 | `assets/settings_sandbox.js:139`<br>`assets/settings.js:144` | 无实际作用的死代码，应一并清理 |
| 需求一<br>Sandbox 黄点 | General Tab 在加载与保存后先渲染 DOM 再用 `generalBaseline = generalValues()` 生成基线，MCP/Skills/Subagents 均做了规范化对比 | `assets/settings.js:243`<br>`assets/settings_mcp.js:80-88` | Sandbox 只需对齐 General 的模式：先 `renderSandbox()` 再 `sandboxBaseline = sandboxValues()` |
| 需求二<br>`lx` `Cmd+C` | 拆分独立 agent（提交 `42286565` / `a304bddf`）后，工作区主区窗格恒为 `PaneView::Terminal`，`lx` 以子进程跑在 PTY 中（`LX_TUI_PANE=1`、`run_standalone`），鼠标拖选经 SGR 鼠标上报进入内层 `lx` 的 `state.lx_selection`，外层 `state.terminal_selection` 为 `None` | `src/app/state.rs:550-555`<br>`src/event/standalone.rs:45-85`<br>`src/event/mouse/press.rs:719` | 外层 `copy_terminal_selection(state)` 返回 `false`，按键继续流向外层 `input::route` → `encode::encode_key` |
| 需求二<br>`lx` `Cmd+C` | `src/input/encode.rs:17-27` 在提交 `d4af018a` 中为防止 `claude` 把 `CSI 99;9u` 误当字符 `c` 插入，即使子进程已开启 Kitty 键盘协议，也强制拦截纯 `Super+C` 返回 `None` | `src/input/encode.rs:17-27`<br>`src/input/encode/tests.rs:443-450` | 内层独立 `lx` 永远收不到外层转发的 `Cmd+C`（`\x1b[99;9u`），导致消息列表和输入框的 `Cmd+C` 复制全部失效 |
| 需求二<br>`lx` `Cmd+C` | 内层 `lx` 在 `src/input/mod.rs:225` 将 `Super+C` 与 `Ctrl+C` 同映射到 `LxInput::Clear`；无选区时 `apply_lx_input` 会清空输入框、在审批面板打开时会拒绝审批并停流、在撤销选中态会取消选中 | `src/input/mod.rs:218-226`<br>`src/event/input.rs:289-302`<br>`src/app/update/pane.rs:614`<br>`src/app/update/chat/approval.rs:36-50` | 拆分独立的 `LxInput::Copy` 后，`Cmd+C` 变为纯复制语义：有选区复制选区、`/resume` 复制会话 ID、无选区严格无副作用 |
| 需求三<br>设置生效 | 独立 `lx` 进程（`src/event/standalone.rs:75-85`）仅在启动时加载一次 `models`、`connect_env`、`subagents_config`、`sandbox`，且无 `SettingsEvent` 通道、无文件监听、`/new`（`reset_session_view`）也不重读磁盘 | `src/event/standalone.rs:75-85`<br>`src/event/inventory.rs:52-116`<br>`src/app/state/lx/chat.rs:786-823` | 宿主 Settings 页写盘后，运行中的独立 `lx` 进程（除 `rules/*.rules` 与滞后一轮的 `skills`/`mcp` 外）完全不会更新，即使 `/new` 也不会更新，必须重启进程 |

---

## 1. 已确认决策汇总（Grill Me 收口）

| 编号 | 决策维度 | 确认结论 |
| :--- | :--- | :--- |
| D1 | 需求三范围与 Codex 配置加载文档化 | 本次任务**仅输出完整分析与未来改造设计**并写入本 `design.md`，不在本次改动中顺带改造跨进程热重载代码；**重点写透 Codex 的配置加载与 `/new` 全量重读机制**，并给出 `lx` 后续复刻该能力的落地蓝图。 |
| D2 | 外层 `lx-tui` 转发 `Cmd+C` 的白名单范围 | 采用**仅对 `AgentKind::Lx` 白名单放行**：在外层 `lx-tui` 没有终端选区（`copy_terminal_selection` 返回 `false`）且焦点窗格已启用 Kitty 键盘协议（`DISAMBIGUATE_ESC_CODES \| REPORT_ALL_KEYS_AS_ESC`）且前台探测为 `AgentKind::Lx` 时，将纯 `Super+C` 编码为 `CSI 99;9u`（`\x1b[99;9u`）转发给 PTY；其他终端/Agent（如 `claude`、普通 shell）继续拦截，零回归风险。 |
| D3 | 内层 `lx` 收到 `Cmd+C` 但无选区时的行为 | 将 `Cmd+C` 与 `Ctrl+C` 解耦，新增 `LxInput::Copy`：`Super+C` 映射为 `LxInput::Copy`，仅在有可见选区（消息列表 / 输入框 / Ask 手写框 / 后台任务搜索与编辑框 / 展开粘贴预览）时复制选区，或在 `/resume` 历史面板打开且未被遮挡时复制高亮会话 ID；**其余场景严格无副作用**（不清空输入框、不拒绝审批、不取消 rewind 选中态）。`Ctrl+C` 继续映射为 `LxInput::Clear`，保持原有全部语义。 |
| D4 | Settings → Sandbox 脏点修复范围 | **仅修前端基线归一化**（对齐 General Tab 的 `generalBaseline = generalValues()`）：在 `loadSandbox` 与 `saveSandbox` 中先执行 `renderSandbox()`，再用 `sandboxBaseline = sandboxValues()` 采集规范基线，同时移除无用的空函数 `updateSandboxDirtyDots()` 及其调用；后端 `src/config/sandbox.rs:normalize_roots` 保持不变，不改变 POSIX 路径解析语义。 |

---

## 2. 模块结构与变更文件清单

本次代码改动严格限定在 Bug 1 与 Bug 2 范围内，严格遵守 `app/`（纯状态与更新）、`input/`（纯路由与编码）、`event/`（IO 与剪贴板分发）、`assets/`（零构建原生静态资源）边界；所有涉及生产文件均远低于 1000 行上限：

```text
assets/
  settings_sandbox.js           Bug 1: loadSandbox / saveSandbox 先 renderSandbox() 再以 sandboxValues() 建基线；移除空壳 updateSandboxDirtyDots
  settings.js                   Bug 1: 移除 refreshActionBars 中对已删除 updateSandboxDirtyDots 的无效调用
tests/
  web_assets.rs                 Bug 1: 新增 Node.js 运行时回归测试，验证字母序 payload.config 加载/编辑/Reset/Save 与含首尾空白 writable_roots 下的 sandboxDirty() 行为

src/
  input/
    encode.rs                   Bug 2: 抽取 encode_key_with_super_c(key, mode, allow_super_c)；encode_key 保持默认 allow_super_c = false
    encode/tests.rs             Bug 2: 补充 allow_super_c = true/false 在 Kitty 与 Legacy 模式下对 Super+C / Super+Shift+C 的编码矩阵单测
    mod.rs                      Bug 2: 新增 route_for_pane(..., forward_super_c)（原 route 委托 false）；lx_input_key 将 Super+C 改为 Some(LxInput::Copy)
    tests/mod.rs                Bug 2: 更新 cmd('c')/cmd('C') 断言为 LxInput::Copy；补充 route_for_pane 在 forward_super_c = true/false 下的路由单测
  app/
    actions.rs                  Bug 2: LxInput 新增 Copy 变体（纯复制，无选区不清空输入）
    update/
      pane.rs                   Bug 2: apply_lx_input 顶部专设 LxInput::Copy 守卫（仅在未被遮挡的 /resume 历史面板复制会话 ID，其余直接 return 零副作用）
  event/
    input.rs                    Bug 2: 计算 forward_super_c（active pane 为 AgentKind::Lx）传入 route_for_pane；Routed::Lx(LxInput::Copy) 先试 copy_lx_selection，否则仅在 /resume 时调 apply_lx_input
    tests/
      focus_and_paste.rs        Bug 2: 补充端到端事件测试：
                                       (1) 外层终端窗格（AgentKind::Lx + Kitty 模式 + 无外层选区）按 Cmd+C 向 PTY 写入 \x1b[99;9u；
                                       (2) 外层终端窗格（AgentKind::Claude + Kitty 模式）按 Cmd+C 不写入 PTY；
                                       (3) 外层终端窗格（AgentKind::Lx + 有外层 terminal_selection）按 Cmd+C 优先复制外层选区且不写 PTY；
                                       (4) 独立 lx 窗格（PaneView::Lx）消息列表有 lx_selection 时按 Cmd+C 复制选区并弹窗格内 toast；
                                       (5) 独立 lx 窗格无选区且输入框有草稿时按 Cmd+C 不清空草稿、不改变审批/rewind 状态；
                                       (6) 独立 lx 窗格打开 /resume 历史面板时按 Cmd+C 复制高亮会话 ID
```

---

## 3. Bug 1 详细设计：Settings → Sandbox 打开即误报黄色脏点

### 3.1 完整根因链路

1. **后端按字母序序列化**：
   `src/settings/service/sandbox.rs:99-101` 中 `body()` 使用：
   ```rust
   let config = serde_json::to_value(settings).unwrap_or_else(|_| json!({}));
   ```
   `Cargo.toml:24` 使用默认 `serde_json = "1.0"`（未开启 `preserve_order`），`serde_json::Value::Object` 底层为 `BTreeMap`，导致 `GET /api/sandbox` 与 `PUT /api/sandbox` 返回的 `payload.config` 键序永远是字母序：
   ```json
   {
     "escalation": "ask",
     "mode": "workspace-write",
     "network_access": false,
     "writable_roots": []
   }
   ```
2. **前端按声明序构造当前值并直接 `JSON.stringify` 对比**：
   `assets/settings_sandbox.js:30-45` 与 `:102-109`：
   ```javascript
   function sandboxValues() {
     return {
       mode: sandboxModeSelect ? sandboxModeSelect.value() : 'workspace-write',
       network_access: document.getElementById('sandbox-network').checked,
       escalation: sandboxEscalationSelect ? sandboxEscalationSelect.value() : 'ask',
       writable_roots: document.getElementById('sandbox-roots').value
         .split('\n')
         .map((line) => line.trim())
         .filter((line) => line.length > 0)
     };
   }

   function sandboxDirty() {
     if (!sandboxBaseline) { return false; }
     return JSON.stringify(sandboxValues()) !== JSON.stringify(sandboxBaseline);
   }
   ```
   `loadSandbox()` 中 `sandboxBaseline = JSON.parse(JSON.stringify(sandboxState))` 完整保留了服务端字母序（`escalation` 打头），而 `sandboxValues()` 固定为 `mode` 打头。JavaScript 的 `JSON.stringify` 严格按属性插入顺序输出字符串，因此：
   - 打开 Sandbox 页调用 `loadSandbox()` → `refreshActionBars()` → `sandboxDirty()` 立刻返回 `true` → `tab-sandbox` 被加上 `.dirty` 类 → `assets/settings.css:8` 渲染出黄色小圆点（`background: var(--warn)`）；
   - 点击 `Save` 后 `PUT /api/sandbox` 同样经 `body()` 返回字母序对象，再次覆盖 `sandboxBaseline` → **保存后黄点依然不消失**；
   - 点击 `Reset` 后虽然值被还原，但基线仍是字母序 → **Reset 后依然恒脏**；
   - **连带副作用**：只要打开过一次 Sandbox 页，`assets/settings.js:55-57` 的 `anySettingsDirty()` 恒为 `true`，导致用户在任意其他 Tab 点 `Save` 时，`saveAllDirty()`（`assets/settings.js:59-84`）都会连带重复 `PUT /api/sandbox`，无谓写盘并推送 `SettingsEvent::SandboxChanged`。

### 3.2 修复方案与关键代码

对齐 General Tab（`assets/settings.js:243` 的 `generalBaseline = generalValues()`）的做法，让 `sandboxBaseline` **始终从 `renderSandbox()` 之后的 `sandboxValues()` 派生**，彻底消除一切“服务端序列化形态 vs 表单读值形态”的偏差（同时兜住 `writable_roots` 手改 JSON 首尾空白、空 `payload.config` 兜底等边缘场景）：

#### `assets/settings_sandbox.js`

```javascript
async function loadSandbox(force) {
  if (sandboxState && !force) { return; }
  const host = document.getElementById('sandbox-status');
  if (host) { host.textContent = 'Loading…'; }
  try {
    const payload = await api('/api/sandbox');
    sandboxState = payload.config || {};
    sandboxCapabilities = payload.capabilities || null;
    sandboxRules = payload.rules || null;
    sandboxWarning = payload.warning || null;
    renderSandbox();
    // 必须先渲染控件再经 sandboxValues() 采集基线，确保键序、布尔值与
    // writable_roots 规范化口径与 sandboxDirty() 严格同源。
    sandboxBaseline = sandboxValues();
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    if (sandboxWarning) {
      showToast(sandboxWarning, 'error');
    }
  } catch (error) {
    if (host) { host.textContent = error.message; }
    showToast(error.message, 'error');
  }
}

async function saveSandbox() {
  try {
    const payload = await api('/api/sandbox', {
      method: 'PUT',
      body: JSON.stringify(sandboxValues())
    });
    sandboxState = payload.config || sandboxValues();
    sandboxCapabilities = payload.capabilities || sandboxCapabilities;
    sandboxRules = payload.rules || sandboxRules;
    sandboxWarning = payload.warning || null;
    renderSandbox();
    sandboxBaseline = sandboxValues();
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    showToast('Sandbox settings saved', 'ok');
  } catch (error) {
    showToast(error.message, 'error');
    throw error;
  }
}
```

同时：
1. 删除 `assets/settings_sandbox.js:139` 无用的空函数 `function updateSandboxDirtyDots() {}`。
2. 删除 `assets/settings.js:144` 对 `updateSandboxDirtyDots` 的空调用。
3. 验证 `resetSandbox()`（`assets/settings_sandbox.js:90-95`）：
   - `sandboxBaseline` 已是规范形态（键序为 `mode / network_access / escalation / writable_roots`），`resetSandbox()` 执行 `sandboxState = JSON.parse(JSON.stringify(sandboxBaseline)); renderSandbox(); refreshActionBars();` 后，`sandboxValues()` 与 `sandboxBaseline` 字段值与键序完全一致，`sandboxDirty()` 精确回归 `false`。
4. 验证 `renderSandbox()` 在 `payload.config` 缺失字段时的兜底：
   - 若 `sandboxState.mode` 缺失，`sandboxModeSelect.setValue(sandboxState.mode || 'workspace-write')` 与 `sandboxEscalationSelect.setValue(sandboxState.escalation || 'ask')` 可防止 `select` 变成无选项的 `undefined` 状态，再由 `sandboxValues()` 采样基线，保证异常回退下也不误脏。

### 3.3 回归测试设计（`tests/web_assets.rs`）

在 `tests/web_assets.rs` 新增测试 `sandbox_dirty_baseline_handles_alphabetical_api_payload`（Node.js 不可用时与现有 `browser_scripts_parse_with_node` 一致跳过，不阻断纯 Rust 环境）：
- 使用 `node -e` 在最小模拟 DOM + `vm` 上下文中加载 `assets/settings_sandbox.js`；
- 模拟 `api('/api/sandbox')` 返回与 Rust `serde_json::to_value` 字节序一致的字母序 payload：
  `{ config: { escalation: 'ask', mode: 'workspace-write', network_access: false, writable_roots: ['  /tmp/work  '] } }`；
- 断言：
  1. `await loadSandbox()` 后 `sandboxDirty() === false`（打开即干净，无误报黄点，且含空白路径不误脏）；
  2. 修改 `sandbox-network` 为 `true` 后 `sandboxDirty() === true`；
  3. 调用 `resetSandbox()` 后 `sandboxDirty() === false` 且 `sandbox-network.checked === false`；
  4. 修改 `mode` 为 `'read-only'` 并 `await saveSandbox()`（PUT 返回字母序 `{ escalation: 'ask', mode: 'read-only', network_access: false, writable_roots: [] }`）后 `sandboxDirty() === false`。

---

## 4. Bug 2 详细设计：独立 `lx` 消息列表无法 `Cmd+C` 复制

### 4.1 根因与全链路对比

#### 拆分前（宿主内 `PaneView::Lx`）
```text
用户鼠标拖选 lx 消息列表 -> 宿主 state.lx_selection 写入选区
按下 Cmd+C (CSI 99;9u -> KeyCode::Char('c') + SUPER)
  -> src/event/input.rs:52 pane_lx == true（跳过 copy_terminal_selection）
  -> src/input/mod.rs:207 lx_input_key -> Some(LxInput::Clear)
  -> src/event/input.rs:290 copy_lx_selection(state, rects, cache)
  -> ui::main_content::lx::copy_text -> copy_with_toast -> platform::write_clipboard + pane.lx.toast
```

#### 拆分后（外层 `lx-tui` 终端窗格 + 内层独立 `lx` PTY 子进程）
```text
用户鼠标拖选 lx 消息列表
  -> 外层 pane.view == PaneView::Terminal 且开启 SGR_MOUSE
  -> 鼠标事件经 forward_pane_mouse_event 写入 PTY，外层 state.terminal_selection 为 None
  -> 内层 lx 写入内层 state.lx_selection

按下 Cmd+C (CSI 99;9u -> KeyCode::Char('c') + SUPER)
  -> 外层 src/event/input.rs:56-64: copy_terminal_selection(state) 返回 false（外层无选区）
  -> 外层 src/input/mod.rs:209: encode::encode_key(key, mode)
  -> ❌ 外层 src/input/encode.rs:21-26:
       if !kitty || (key.modifiers == KeyModifiers::SUPER && matches!(key.code, KeyCode::Char('c' | 'C'))) {
           return None;
       }
  -> 字节被丢弃，内层 lx 永远收不到 Cmd+C！
```

### 4.2 双层修复方案与关键代码

#### 第一层：外层 `lx-tui` 对 `AgentKind::Lx` 窗格白名单放行 Kitty `Super+C`

1. **`src/input/encode.rs`** — 拆分内部可控参数，保持原 `encode_key` 签名与默认安全边界不变：

```rust
/// 把按键编码为写入 PTY 的字节；不支持的按键返回 None。
///
/// 默认拦截纯 `Super+C`（保留给宿主复制选区，避免在 `claude` 等不识别 `CSI 99;9u`
/// 的子 TUI 中误插入字符 `c`）。若目标窗格已确认为支持 Kitty `Super+C` 的 `lx` 进程，
/// 请使用 [`encode_key_with_super_c`] 放行。
pub fn encode_key(key: KeyEvent, mode: TermMode) -> Option<Vec<u8>> {
    encode_key_with_super_c(key, mode, false)
}

/// 与 [`encode_key`] 相同，但允许在 Kitty 键盘协议激活时按 `CSI u` 转发纯 `Super+C`。
pub fn encode_key_with_super_c(
    key: KeyEvent,
    mode: TermMode,
    allow_super_c: bool,
) -> Option<Vec<u8>> {
    let kitty =
        mode.intersects(TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALL_KEYS_AS_ESC);
    let report_all = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);

    if key.modifiers.contains(KeyModifiers::SUPER) {
        // Legacy 终端无法表达 Super（Cmd），直接丢弃以免把 Cmd+C/Cmd+Z 当成普通字符打进 shell；
        // Kitty 协议下默认拦截纯 Super+C（避免在 claude 中误插入 `c`），仅在调用方显式放行
        // （如前台进程为独立 `lx`）时编码为 `\x1b[99;9u` 转发给子进程。
        let block_super_c = !allow_super_c
            && key.modifiers == KeyModifiers::SUPER
            && matches!(key.code, KeyCode::Char('c' | 'C'));
        if !kitty || block_super_c {
            return None;
        }
    }
    // ... 其余逻辑完全不变，KeyCode::Char('c' | 'C') + SUPER 在 kitty=true 下经 encode_char
    // 产出 csi_u(99, KeyModifiers::SUPER) == b"\x1b[99;9u"
```

2. **`src/input/mod.rs`** — 暴露 `route_for_pane`，原 `route` 委托 `forward_super_c = false`（零破坏现有 20+ 测试调用点）：

```rust
pub fn route(
    key: KeyEvent,
    mode: TermMode,
    focus: FocusedContainer,
    overlay: Option<OverlayKind>,
    pane_lx: bool,
) -> Option<Routed> {
    route_for_pane(key, mode, focus, overlay, pane_lx, false)
}

/// 与 [`route`] 相同，额外控制焦点终端窗格在 Kitty 模式下是否放行纯 `Super+C`。
pub fn route_for_pane(
    key: KeyEvent,
    mode: TermMode,
    focus: FocusedContainer,
    overlay: Option<OverlayKind>,
    pane_lx: bool,
    forward_super_c: bool,
) -> Option<Routed> {
    // ... 浮层 / Sidebar / Prompt / Todo / pane_lx 逻辑不变 ...
    encode::encode_key_with_super_c(key, mode, forward_super_c).map(Routed::Pane)
}
```

3. **`src/event/input.rs`** — 仅当前焦点窗格前台探测为 `AgentKind::Lx` 时开启 `forward_super_c`：

```rust
    let forward_super_c = !pane_lx
        && state.active_pane().is_some_and(|pane| {
            pane.agent
                .as_ref()
                .is_some_and(|agent| agent.kind == crate::detect::AgentKind::Lx)
        });
    let Some(routed) =
        input::route_for_pane(key, mode, state.focus(), overlay, pane_lx, forward_super_c)
    else {
        return;
    };
```

**优先级与安全不变量验证**：
- 外层有终端选区（例如用户按住 `Shift` 拖选外层终端）→ `src/event/input.rs:56-64` 先命中 `copy_terminal_selection(state)` 并 `return`，绝不转发到 PTY；
- 外层无终端选区 + 焦点为 `AgentKind::Lx` + `lx` 开启了 Kitty 协议 → 转发 `\x1b[99;9u` 到 PTY；
- 外层无终端选区 + 焦点为 `AgentKind::Claude` / `Codex` / 普通 Shell → `forward_super_c == false` → 返回 `None`，绝不向 `claude` 插入 `c`；
- 外层无终端选区 + 焦点为 `AgentKind::Lx` 但处于 Legacy 非 Kitty 模式（如刚退出回 shell 尚未刷掉快照）→ `kitty == false` → 返回 `None`，绝不向 shell 插入 `c`。

#### 第二层：内层 `lx` 将 `Cmd+C` 拆分为纯复制命令 `LxInput::Copy`

1. **`src/app/actions.rs`** — 在 `LxInput` 中新增 `Copy` 变体：

```rust
    /// Ctrl+C：有选区时复制，`/resume` 打开时复制会话 id，审批面板打开时拒绝并停流，否则清空输入框。
    Clear,
    /// Cmd+C：纯复制（有可见选区时复制选区，`/resume` 历史面板打开时复制高亮会话 id，其余场景无副作用）。
    Copy,
    /// Ctrl/Cmd+X：剪切输入框选区（复制到剪贴板并删除，记一步撤销）。
    Cut,
```

2. **`src/input/mod.rs`** (`lx_input_key`) — `Super+C` 映射到 `LxInput::Copy`：

```rust
    if modifiers.contains(KeyModifiers::SUPER) {
        return match key.code {
            KeyCode::Char('z' | 'Z') if shift => Some(LxInput::Redo),
            KeyCode::Char('z' | 'Z') => Some(LxInput::Undo),
            KeyCode::Char('y' | 'Y') => Some(LxInput::Redo),
            // Cmd+C 走纯复制语义：无选区且非 /resume 时绝不清空输入框或误触审批拒绝。
            KeyCode::Char('c' | 'C') => Some(LxInput::Copy),
            // Cmd+X：剪切输入框选区。
            KeyCode::Char('x' | 'X') => Some(LxInput::Cut),
            // ...
```

（`Ctrl+C` 在 `src/input/mod.rs:279` 仍保持 `'c' | 'C' => Some(LxInput::Clear)`，独立窗口空输入双击 `Ctrl+C` 退出由 `src/event/standalone.rs:386-430` 的 `handle_quit_key` 处理，完全不受影响。）

3. **`src/event/input.rs`** — 分发 `Routed::Lx(LxInput::Copy)`：

```rust
        Routed::Lx(command) => {
            if command == crate::app::actions::LxInput::Copy {
                if copy_lx_selection(state, &geometry.rects, cache) {
                    *dirty = true;
                } else if state.active_pane().is_some_and(|pane| {
                    pane.lx.task.is_none()
                        && pane.lx.approvals.is_empty()
                        && pane.lx.ask.is_none()
                        && matches!(
                            pane.lx.slash,
                            Some(crate::app::state::SlashPanel::History(_))
                        )
                }) {
                    update::apply_lx_input(state, command);
                    *dirty = true;
                }
            } else if command == crate::app::actions::LxInput::Clear
                && copy_lx_selection(state, &geometry.rects, cache)
            {
                *dirty = true;
            } else if command == crate::app::actions::LxInput::Cut {
                if cut_lx_selection(state) {
                    *dirty = true;
                }
            } else {
                update::apply_lx_input(state, command);
                *dirty = true;
            }
        }
```

4. **`src/app/update/pane.rs`** (`apply_lx_input`) — 在最顶部专设 `LxInput::Copy` 守卫，保证即使被单元测试直接调用也不会误触 `task` / `approvals` / `ask` / `rewind` / `input`：

```rust
pub fn apply_lx_input(state: &mut AppState, command: LxInput) {
    if command == LxInput::Escape && super::escape_clear_selection(state) {
        return;
    }
    let pane_id = state.active_tab().layout.focus();
    // Cmd+C 为纯复制命令：选区复制由事件层完成；状态层仅在未被遮挡的 `/resume`
    // 历史面板打开时复制高亮会话 id，其余场景严格无副作用（不清空输入框、不拒绝审批、
    // 不取消 rewind 选中态）。
    if command == LxInput::Copy {
        if state.pane_anywhere(pane_id).is_some_and(|pane| {
            pane.lx.task.is_none()
                && pane.lx.approvals.is_empty()
                && pane.lx.ask.is_none()
                && matches!(
                    pane.lx.slash,
                    Some(super::super::state::SlashPanel::History(_))
                )
        }) {
            super::resume_edit::copy_resume_session_id(state, pane_id);
        }
        return;
    }
    // ... 现有 LxInput::Clear 及后续分发完全不变 ...
```

并在 `apply_lx_input` 下方 `match command`（`src/app/update/pane.rs:412`）显式写出 `LxInput::Copy | LxInput::Cut => {}`，确保语义自文档化且 `edits_text(LxInput::Copy)` 保持 `false`。

5. **剪贴板与 Toast 合规确认**：
   - `copy_lx_selection` 命中消息列表选区后，调用 `ui::main_content::lx::copy_text` 取词，再调用 `copy_with_toast(state, &text, Some(pane))`；
   - `copy_with_toast`（`src/event/mouse/hit.rs:751-764`）调用 `platform::write_clipboard(text)`（macOS 后台线程执行 `pbcopy` 直接写入系统剪贴板 + OSC 52）与 `update::show_toast_at(state, Some(pane), ...)` → 写入 `pane.lx.toast`（严格符合 `AGENTS.md` “lx 页的 toast 必须显示在 lx 页内”规范），选区高亮保持不变。

---

## 5. 需求三深度分析：修改设置后 `lx` Agent 的生效机制、三家源码对比与 Codex 风格重载设计蓝图

> 本节为需求三的完整技术分析交付件（本次不改跨进程重载生产代码）。

### 5.1 核心结论（一句话版）

**不会无条件“马上更新”，更不会“不管当前 session 都更新”。**
在拆分独立 `lx` 进程后，当前真实行为受 **四层机制** 制约：
1. **跨进程断链（当前最突出的事实）**：浏览器 Settings 服务（`SettingsService`）运行在**外层宿主 `lx-tui` 进程**里，它发出的 `SettingsEvent` 是进程内 Tokio `mpsc` 通道（`src/settings/service.rs:86`）；运行在工作区窗格里的独立 `lx` 子进程（`src/event/standalone.rs:45`）**完全收不到任何 `SettingsEvent`**，且既无文件监听、`/new` 也不重读磁盘——因此改完模型、Provider、Subagents、Sandbox、日志级别后，**已运行的独立 `lx` 进程哪怕点 `/new` 都不会更新，必须重启 `lx` 进程**（仅 `rules/*.rules` 与滞后一轮的 `skills`/`mcp` 例外）。
2. **无独立的 `lx` 主 Agent 角色编辑页**：Settings 共有 8 个 Tab（`general` / `sandbox` / `commands` / `model` / `provider` / `mcp` / `skills` / `subagents`）。`lx` 主 agent 的身份名（`AGENT_NAME = "lx"`，`src/chat/prompt.rs:25`）与核心系统提示（`LX_SYSTEM_PROMPT`，`src/chat/prompt.rs:52`）是编译期不可变常量；`Subagents` 页只管子 agent 全局参数与子角色。
3. **在途轮次（In-flight Turn）冻结**：即便在单进程收到 `SettingsEvent` 的前提下，一旦进入 `start_stream`（`src/event/chat/stream_start.rs:8`）或 `launch_child_turn`（`src/event/chat/subagent/launch.rs:17`），模型（`FrozenModel`）、系统提示、`ModelContext`、工具清单、`SandboxPlan`、MCP 快照、Web Search Key 均冻结至本轮结束，以保证单轮内 Prompt Cache 前缀稳定及工具/权限契约一致。
4. **会话级覆盖与内存缓存优先**：即便到了下一轮或 `/new`，`pane.lx.chat.selection`、`workspace.lx_model`、`pane.lx.sandbox_mode`（及 DB 持久化列）、`streams.pinned_subagent_models`、`streams.subagent_budgets` 仍可能覆盖或锁住旧值。

---

### 5.2 独立 `lx` 进程（`run_standalone`）的配置加载现状核查

在 `src/event/standalone.rs:75-85`，独立 `lx` 进程启动时执行一次性加载：

```rust
chat::connect::load_models_snapshot(state).await;
state.connect_env = crate::config::ai::collect_preset_env_snapshot();
state.effects.push(crate::app::effects::Effect::RefreshModelsCatalog {
    pane: None,
    provider_id: None,
});
state.subagents_config = crate::config::subagents::load_subagents_or_default();
state.sandbox = crate::config::sandbox::load_sandbox_or_default();
```

在随后的主循环 `while !state.should_quit`（`src/event/standalone.rs:113-331`）中：
- **没有** `drain_settings_events`（因为 `SettingsService` 只在工作区主循环 `src/event/mod.rs:338-348` 中存在）；
- **没有**对 `config/ai.json`、`config/connect.json`、`config/subagents.json`、`config/sandbox.json`、`settings.json` 的任何 `notify` watcher 或 mtime 轮询；
- `/new` 执行的 `reset_session_view`（`src/app/state/lx/chat.rs:786-823`）只清空消息列表与 `sandbox_mode`，**既不重读任何配置文件，也不清空 `self.selection`**。

因此，在当前“宿主 `lx-tui` + 窗格内独立 `lx`”双进程形态下，只有以下 3 类走每轮磁盘探测的能力能跨进程感知变更：
1. `rules/*.rules`：`start_stream`（`src/event/chat/stream_start.rs:381`）与 `launch_child_turn`（`src/event/chat/subagent/launch.rs:307`）每轮起点调 `exec_policy::reload_if_changed()` 按 mtime 重读，**下一轮立即生效**；
2. `skills`：`@[refer-skill]` 发送时现读盘；`## Skills` 目录靠每轮 `catalog_signature` mtime 触发后台重扫，**滞后一轮生效**；
3. `mcp`：无 `SettingsEvent` 主动 `prewarm`，需等下一轮 `snapshot_for_turn` 触发异步连接，**就绪后的再下一轮生效**。

---

### 5.3 全部 Settings 配置项 × 全场景生效矩阵

下表同时区分**单进程直连 `SettingsEvent` 的行为**与**当前独立 `lx` 子进程（跨进程）的真实行为**：

| 设置项（Settings Tab） | 单进程：在途主轮 | 单进程：当前/其他空闲会话下一轮 | 单进程：历史会话重开 (`/resume`) | 单进程：新建会话 (`/new` / 新 Tab / 分屏) | **当前独立 `lx` 子进程（跨进程）** |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`defaultModel`** (`Model`) | ❌ 冻结 | ⚠️ 仅 `chat.selection == None` 的空白窗格生效；已发过消息/选过模型的窗格被锁住（除非旧模型失效） | ❌ 恢复 DB 记录的模型（除非旧模型失效） | ⚠️ `/new` 不清空 `selection`；同工作区新 Tab/分屏继承 `workspace.lx_model` | **❌ 完全不更新**（`/new` 也不更新，需重启） |
| **Provider 参数** (`apiKey` / `baseUrl` / `limit` / `variants` / `web_search`) | ❌ 冻结 | ✅ 下一轮 `FrozenModel::resolve` 即生效 | ✅ 下一轮生效 | ✅ 立即生效 | **❌ 完全不更新**（需重启） |
| **常驻子 Agent 模型** (`pinned_subagent_models`) | ❌ 冻结 | ⚠️ 已固定模型的常驻子 agent 在 `send_input` / `resume_agent` 时继续读旧内存 `FrozenModel` 缓存 | ✅ 重启后重解析，同进程仍读旧缓存 | ✅ 新 `spawn_agent` 生效 | **❌ 完全不更新**（需重启） |
| **Subagents 设置** (`delegationMode` / `maxConcurrent` / `maxDepth` / `defaultMaxTokens` / 角色 CRUD) | ⚠️ 主轮 prompt 与 tool schema 冻结；但轮内新 `spawn_agent` 实时读最新 `subagents_config`；已 spawn 预算沿用 `subagent_budgets` | ✅ 下一轮生效（`@` 列表即时刷新） | ✅ 下一轮生效（`subagent_budgets` 除外） | ✅ 立即生效 | **❌ 完全不更新**（需重启） |
| **Sandbox 全局 `mode`** | ❌ 冻结 | ⚠️ 未 `/permission` 覆盖的会话下一轮生效；已覆盖的保持会话级 `sandbox_mode` | ⚠️ DB `sandbox_mode IS NULL` 时生效；否则沿用 DB 记录 | ✅ 立即生效（`/new` 会清空 `sandbox_mode`） | **❌ 完全不更新**（需重启） |
| **Sandbox `network_access` / `escalation` / `writable_roots`** | ❌ 冻结 | ✅ 下一轮立即生效 | ✅ 下一轮立即生效 | ✅ 立即生效 | **❌ 完全不更新**（需重启） |
| **Sandbox `rules/*.rules`** | ❌ 冻结 | ✅ 下一轮按 mtime 读盘立即生效 | ✅ 下一轮立即生效 | ✅ 立即生效 | **✅ 下一轮读盘立即生效** |
| **MCP Servers / OAuth** | ⚠️ 工具声明冻结；后台停止/重启连接会导致本轮后续 MCP 工具调用失败 | ⏳ 后台异步 `prewarm`，就绪后的下一轮生效（未就绪前拿到旧/空快照） | ⏳ 同左 | ⏳ 同左 | **⏳ 滞后一轮**（无主动预热，下一轮才触发后台连接，再下一轮可用） |
| **Skills 增删改 / 启停** | ❌ 目录冻结（新 steer 中的 `@[refer-skill]` 现读盘） | ✅ `SkillsChanged` 清缓存，下一轮同步/预扫描立即生效 | ✅ 下一轮立即生效 | ✅ 立即生效 | **⏳ 目录滞后一轮**（`@[refer-skill]` 立即读盘） |
| **Logging (`log_level` / `log_payload`)** | ✅ 真正实时生效（无 env 覆盖时） | ✅ 即时生效 | ✅ 即时生效 | ✅ 即时生效 | **❌ 完全不更新**（需重启） |
| **Commands（自定义 `/` 命令）** | N/A（仅作用于宿主右侧 Prompt 面板） | N/A | N/A | N/A | N/A（不进入 `lx` agent） |

---

### 5.4 最易踩坑的 5 个缓存 / 覆盖陷阱

1. **改 `defaultModel` 但模型没切**：`effective_selection`（`src/app/state/lx/chat/queries.rs:29-40`）优先级为 `pane.lx.chat.selection > defaultModel > recentModels > 第一个可用模型`，而首次发消息（`src/app/update/chat/mod.rs:321`）、`/model`、`reset_session_view` 不清 `selection`、新建 Tab 继承 `workspace.lx_model` 都会把模型钉死。
2. **改 Sandbox 默认 `mode` 但模式没变**：曾执行 `/permission` 写过会话级 `pane.lx.sandbox_mode` 或 DB `agent_session.sandbox_mode` 时，会话覆盖优先于全局默认（`src/app/state.rs:794-796`）。
3. **改 Provider 密钥或子角色绑定模型但已常驻子 Agent 没变**：`streams.pinned_subagent_models`（`src/event/chat/subagent/model_resolve.rs:356-362`）与 `streams.subagent_budgets`（`src/event/chat/subagent/runner.rs:873-877`）在进程内按 `agent_id` 缓存旧快照。
4. **改 MCP 后立刻发下一轮找不到新工具**：`snapshot_for_turn_with_disabled`（`src/event/chat/mcp.rs:37-57`）非阻塞读取 `cached_snapshot`，若后台 `prewarm` 尚未就绪，该轮会拿到旧/空快照。
5. **跨进程独立 `lx` 收不到 `SettingsEvent`**：当前最主要的断链点，详见 5.2。

---

### 5.5 业界三家源码对比（Codex vs Claude Code vs OpenCode vs 当前 `lx`）

| 维度 | **Codex** (`codex-main`) | **Claude Code** (`openclaude-main`) | **OpenCode V2** (`opencode-dev`) | **当前独立 `lx`** |
| :--- | :--- | :--- | :--- | :--- |
| **核心哲学** | **会话配置稳定 + `/new` 全量重读磁盘**，外加显式白名单热刷新 | **settings/skills 文件监听热更新** + `/clear` 重建 MCP + `/reload-plugins` 刷插件/agents | **全量文件监听 + step 边界热切换** + `/reload` 重建 Location | 进程内 `SettingsEvent` 设计未适配独立进程，当前跨进程失联 |
| **配置文件监听** | ❌ 无 `config.toml` watcher（仅 `SkillsWatcher` 监听 skills，10s 防抖） | ✅ `chokidar` 监听 `settings.json`（~1.5s）与 `skills`（3s 防抖）；❌ 不监听 `agents` / `.mcp.json` / `CLAUDE.md` | ✅ `@parcel/watcher` + `fs.watch` 监听 `opencode.json(c)` 与 agent/skill/command 目录（100ms 防抖） | ❌ 无配置文件 watcher，无 mtime 轮询 |
| **在途轮次（In-flight）** | ❌ 永不打断、永不改当前 turn 快照（`config_refresh_tests.rs:213`） | ❌ 不中断；但同轮后续工具实时读新 permissions / sandbox | ❌ 当前 step 冻结（工具/模型/prompt）；仅权限校验实时；下一 step 生效 | ❌ 整轮冻结（与 Codex 一致） |
| **老会话下一轮** | 外部手改 `config.toml` **不重读**；仅内部写入或 `Op::ReloadUserConfig` 刷新 MCP/plugins/features（`model`/`permissions` 不在刷新白名单） | `settings.json` 改动下一轮生效（受 session override 约束）；MCP/agents 不生效 | 下一 step / 下一轮全部生效（但已有 `session.model` / `session.agent` 优先） | 跨进程除 `rules/*.rules` 外均不立即生效 |
| **新建会话（`/new` / `/clear`）** | **✅ `/new` 全量重读磁盘构建新 `Config`**（model / sandbox / MCP / skills / rules / agents 全部最新） | ✅ `/clear` 重建 MCP 与清缓存（settings 本就热更新；agents 需 `/reload-plugins`） | ✅ 新会话不缓存全局配置，立即生效 | ❌ `/new` 不重读磁盘、不清空 `selection` |
| **多终端独立进程** | 互不感知外部改动，但任意终端执行 `/new` 立即读到最新磁盘配置 | 各自监听磁盘，~1.5s 后同步 | 同 server 广播；`--standalone` 各自监听磁盘 | 互不感知，必须重启进程 |

---

### 5.6 重点展开：Codex 的配置加载与 `/new` 全量重读机制（源码拆解）

Codex 的设计特别适合**独立单进程 / 无常驻守护进程**的 TUI Agent（正是 `lx` 拆分独立进程后的定位）：既不需要维护复杂脆弱的跨平台全文件 watcher，又能保证“**老会话不抖动、新建会话一定最新、显式刷新可控**”。其核心由四块机制组成：

#### 1. `/new`（含 `/clear`、`/fork`、resume）全量重读磁盘配置
Codex TUI 在新建会话时**绝不复用进程启动时的旧 `Config`**，而是从磁盘重新走一遍完整分层加载：
- **入口**：`codex-rs/tui/src/chatwidget/slash_dispatch.rs:244-246`（`SlashCommand::New` → `AppEvent::NewSession`）→ `tui/src/app/event_dispatch.rs:263-274` → `start_fresh_session`。
- **重读逻辑**：`codex-rs/tui/src/app/session_lifecycle.rs:1279-1307` 的 `prepare_fresh_session` 调用 `load_new_session_config`（`codex-rs/tui/src/app/new_session.rs:64-161`）：
  1. 本地经 `rebuild_config_for_cwd_from`（`codex-rs/tui/src/app/config_persistence.rs:108-135`）重新通过 `ConfigBuilder` 读取磁盘上的全部配置层（`config.toml`、项目层、managed 层等）；
  2. 若连接了 app-server，再请求 `config/read`（`config_processor.rs:119` `load_latest_config`）获取权威有效配置；失败时优雅降级回退到旧 `Config`（`new_session.rs:120-125`）；
  3. app-server 启动新线程时（`thread_processor.rs:1473-1476`）再次执行 `config_manager.load_with_overrides(...)`。
- **结果**：在外部编辑器或另一窗口改完 `config.toml` 后，运行中的 Codex 只需敲 `/new`，新会话的 **model、sandbox、MCP、skills、rules、agent roles 全部按最新磁盘文件生效**，且不会破坏旧会话已跑完的历史上下文。

#### 2. 单会话跨 Turn 的稳定快照（`build_per_turn_config`）
- `codex-rs/core/src/session/turn_context.rs:994-1054`：老会话的每个 turn 均从 `session_configuration.original_config_do_not_use` 克隆配置，不会在每轮悄悄读盘导致配置漂移或 Prompt Cache 失效。
- 用户在当前会话内通过 `/model` 等做的调整作为 session step settings 覆盖在快照之上。

#### 3. 显式运行时刷新（`Op::ReloadUserConfig`）与受控白名单
- 当需要在**不新建会话**的情况下刷新运行时能力（如 TUI 内修改配置或工具持久化审批后），Codex 显式派发 `Op::ReloadUserConfig`（`core/src/session/mod.rs:2584-2680`）：
  - **严格不打断在途 turn**（`core/src/session/config_refresh.rs:115-124`：“Publish host rollout changes only to future turn snapshots”，由单测 `config_refresh_tests.rs:213` 锁定）；
  - **严格限定刷新白名单**（`core/src/config/runtime_refresh.rs:40-222` `Config::resolve_runtime_refresh`）：只刷新 **MCP servers**（置 `mark_mcp_runtime_dirty`）、**features**、**plugins**、**skills 缓存清理**、**`tool_suggest`**；**刻意不覆盖当前会话的 `model` 与 `permissions`**（`config_processor.rs:174-192` 标记为 `session_defaults_only`），防止改全局默认把用户当前手动选好的模型或权限意外切走。

#### 4. 目录类资源按需轻量监听（`SkillsWatcher`）
- 仅对高频手改的 `skills` 根目录在 `app-server/src/skills_watcher.rs:26,43,133-170` 维护防抖 10s 的 `SkillsWatcher`，变更时清缓存并通知 TUI，核心在每轮从共享 `HostSkillsService`（`core/src/skills.rs:91-142`）取快照。

---

### 5.7 面向独立 `lx` 的后续落地蓝图（供下个任务立项评审）

参考 Codex 的“**`/new` 全量重读 + 可选显式 `/reload` / 轻量 mtime 检测**”架构，独立 `lx` 进程完全不需要依赖外层 `lx-tui` 嵌套或 IPC 通道，后续可按两个低耦合阶段演进：

#### 阶段 A（核心：复刻 Codex 的 `/new` 全量重读配置）
在独立 `lx`（及工作区路径统一共用）新增 `reload_disk_config(state, persistence)` 函数，并在 `/new`（`reset_session_view` 对应的事件层处理处）调用：
1. **重读全部配置文件**（带失败回退旧值 + `tracing::warn!` + 非阻断 toast，绝不因 JSON 写坏导致 `/new` 崩溃）：
   - `config/ai.json` + `config/connect.json` + 环境变量快照 → 更新 `state.models`、`state.connect`、`state.connect_env`，触发 `Effect::RefreshModelsCatalog`；
   - `config/subagents.json` → 更新 `state.subagents_config`，刷新 `@` Subagents 提及候选；
   - `config/sandbox.json` → 经 `update::apply_sandbox_changed` 更新 `state.sandbox`；
   - `settings.json` → 调用 `crate::logging::apply(&updated)` 热更新日志级别与 payload 开关；
2. **清除跨会话残留的旧默认覆盖**：
   - 清空 `pane.lx.sandbox_mode = None`（已有），使新会话立即采用最新全局默认 `sandbox.mode`；
   - 将 `pane.lx.chat.selection` 重置为 `None`（或仅在用户未显式本会话切过模型时清零，让新会话按最新 `defaultModel` 生效——具体取舍在下个任务中用 Grill Me 确认）；
   - 清空常驻子 agent 内存缓存（新会话本无旧 `agent_id`，天然干净）；
3. **刷新外部目录型资源**：
   - `skills::invalidate_skill_cache()` + 触发 `spawn_skills_preload`；
   - `mcp::prewarm_projects` + `refresh_mcp` 刷新目录与 `@` 候选（与 Codex 同步刷新 MCP 保持一致）。

#### 阶段 B（增强：老会话可选同步——`/reload` 命令或轮次起点轻量 mtime 校验）
如果后续还希望**不敲 `/new` 也能在老会话下一轮拿到最新 Provider API Key / Subagents / Sandbox**：
- **方案 B1（最贴近 Codex `Op::ReloadUserConfig`）**：提供显式斜杠命令 `/reload`，在当前会话空闲（或下一轮前）手动调用 `reload_disk_config`，**保留**当前会话已显式设置的 `chat.selection` 与 `sandbox_mode`（`session_defaults_only` 语义），但刷新 Provider 凭证/URL/限额、Subagents、Sandbox 非模式项、Skills、MCP 与日志等级，**绝不打断在途轮次**。
- **方案 B2（零手工成本的轻量 mtime 检查）**：在 `run_standalone` 维护一张 `ConfigStamp { ai_mtime, connect_mtime, subagents_mtime, sandbox_mtime, settings_mtime }`，在每次用户发送新轮（`try_send` / `start_stream` 起点）或低频空闲唤醒时仅做 5 次 `fs::metadata().modified()`（微秒级、零后台 watcher 依赖、跨平台零坑），发现任一文件 mtime 变化即触发对应的增量重载（遵循 B1 的 `session_defaults_only` 与在途冻结原则）。
- **额外修复子 agent 缓存陈旧**：当 `ai.json` / `connect.json` 发生重载时，清理或按配置指纹失效 `streams.pinned_subagent_models`（仅重新解析 `api_key`/`base_url`/`limit`，保留子 agent 固定的 `(provider_id, model_id, effort)` 选择）。

---

## 6. 风险、边界与验证策略

### 6.1 潜在风险与缓解
1. **外层 `pane.agent` 探测延迟边界（Bug 2）**：
   - 新建窗格刚执行 `lx` 启动后的约几百毫秒内，若前台进程尚未被轮询识别为 `AgentKind::Lx`，`forward_super_c` 暂为 `false`；一旦 `lx` 完成启动进入界面并能拖选消息，探测早已完成。且即使未命中，也只是暂时拦截 `Cmd+C`，不会误插字符。
2. **外部终端直接运行 `lx`（不经过 `lx-tui`）的边界（Bug 2）**：
   - 在 Ghostty / iTerm2 / Terminal.app 直接运行独立 `lx` 时，macOS 终端默认会自己吞掉 `Cmd+C` 执行终端复制；需要终端侧支持把无终端选区的 `Cmd+C` 透传为 Kitty `CSI 99;9u`（如 Ghostty 的 `performable:super+c=copy_to_clipboard`，见 `docs/standards/tui-design-requirements.md:96`）。本次修复解决的是 `lx-tui` 内嵌窗格在已收到 `CSI 99;9u` 时被 `encode_key` 拦截的问题。
3. **Node.js 缺失环境的测试兼容性（Bug 1）**：
   - `tests/web_assets.rs` 新增的运行时测试复用现有的 `node_available()` 门控：本机有 Node.js 时真跑完整 JS 回归逻辑，纯 Rust CI 无 Node.js 时平滑跳过不阻断编译测试。

### 6.2 验证策略
- 遵循 `docs/standards/code-writing-standards.md`：“修复 bug 必须先补复现测试，再改代码”。
- 定向验证：
  - `rtk cargo test --test web_assets`
  - `rtk cargo test input::encode::`
  - `rtk cargo test input::tests::`
  - `rtk cargo test event::tests::focus_and_paste`
  - `rtk cargo test app::update::`
- 全量门禁：
  - `rtk cargo fmt --check`
  - `rtk cargo clippy --all-targets -- -D warnings`
- 人工交互确认（由用户运行 `cargo run` 验证）：
  1. 打开浏览器 Settings → 点击 Sandbox Tab：确认左侧导航无黄色圆点、Save/Reset 置灰；修改任意项出现黄点；点 Reset 消失；再修改并点 Save 后黄点消失且刷新保持；
  2. 在 `lx-tui` 窗格内启动 `lx` → 鼠标拖选消息列表文本 → 按 `Cmd+C`：确认剪贴板获得选中文本且 `lx` 窗格内弹出 `Copied` toast；在输入框键入草稿且无选区时按 `Cmd+C`：确认草稿不被清空；在 `claude` 窗格按 `Cmd+C`：确认不会插入字母 `c`。

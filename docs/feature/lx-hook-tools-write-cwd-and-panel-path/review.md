# Feature Code Review：`lx-hook-tools-write-cwd-and-panel-path`

> 审查基线：`dev...HEAD`（merge-base `7cba7c74`..`a0ba7ada`；已修复于 `13ad7cea`，合并入 `dev` 提交 `c0a7121`）
> 审查日期：2026-11-30
> 审查范围：模块一（Hook 指定工具配置）、模块二（写工具工作区单焦点边界、写前自动切换、`AutoBeforeWrite` 内联 `■ Change directory` 卡片、`ReadRegistry` 刷新与可选化、`edit` 乱序与四级匹配）、模块三（Panel 右上角路径、`OSC 777;lx-cwd`、`compact_path_middle` 路径折叠与独立终端回退）、以及项目级工程规范（行数上限、安全卫生、测试分布、文档一致性）。

---

## 审查结论概览

| 优先级 | 数量 | 状态 | 说明 |
| --- | --- | --- | --- |
| **P0** | 0 | — | 无崩溃、数据损坏或直接安全逃逸问题 |
| **P1** | 1 | **已修复** | Hook 精确工具与 MCP 通配混选时退化为未锚定正则 → 已引入 `HookMatcher::Mixed` 与顶层 `\|` 安全拆分 |
| **P2** | 7 | **已修复** | 已修复符号链接写死锁、Hooks 拆组索引偏移、未信任项目 MCP 泄露、重定位失败静默吞错、菜单路径与顶边框分裂、`tests/web_assets` 超限拆分、文档回写同步 |
| **P3** | 9 | **P3-1~P3-6 已修复；P3-7~P3-9 备案** | Glass 样式/清单同步、OSC `;` 与绝对路径校验、`compact_path_middle` 窄宽与去重、`slash_hooks` 列宽、`edit` 多尾插保序与混合报错详情、过期注释均已修复；历史超限文件拆分等架构债务记录备案 |

---

## P0（阻断性缺陷）

无。

---

## P1（高优先级：功能/拦截语义错误）

### P1-1：`HookMatcher` 混选精确工具与 MCP 通配（如 `write|mcp__srv__.*`）时退化为未锚定子串匹配

- **关键位置**：
  - `src/chat/hooks/matcher.rs:19-45, 57-65`
  - `src/chat/hooks/dispatcher.rs:181-185`
  - `assets/settings_hooks_tools.js:72, 98-127`
- **错误原因**：
  1. `HookMatcher` 仅有 `All`、`Exact(Vec<String>)`、`Regex(Regex)` 三态。
  2. 在 Web 设置页 `Specific tools` 模式下，同时勾选内置工具（如 `write`）和 MCP 服务通配符（`mcp__srv__.*`）时，前端序列化为 `mcp__srv__.*|write`。
  3. 由于 `.*` 含正则元字符，`HookMatcher::parse` 跳出 `Exact` 快路径并整串编译为未锚定 `Regex::new("mcp__srv__.*|write")`。Rust `regex::Regex::is_match` 为**子串匹配**，`write` 分支随即退化为任意子串命中：
     - 勾选 `write` + 任一 MCP 通配 → 误命中 `write_stdin`；
     - 勾选 `search` + 通配 → 误命中 `web_search`；
     - 勾选 `read` / `edit` + 通配 → 误命中含 `read` / `edit` 子串的 MCP 工具（如 `mcp__fs__read_file`）。
- **影响**：`PreToolUse` / `PermissionRequest` 属于阻断型 Hook，会意外拦截或自动放行不相关工具。
- **修复方案**：
  - 在 `HookMatcher` 新增 `Mixed { exact: Vec<String>, regex: Vec<Regex> }`；
  - `parse` 按**顶层 `|`（不破坏 `(...)`、`[...]` 与 `\|` 转义）**拆分支：全为规范精确名走 `Exact`；存在混合时精确名分支进入 `exact` 严格等值比对，正则分支进入 `regex`（其中 `mcp__<server>__.*` 形式的前缀通配自动锚定为 `^(?:...)$`，防止命中带额外前缀的符号）；全为单支或纯正则保持原 `Regex` 语义；
  - 抽取 `pub fn is_exact_tool_pattern(pattern: &str) -> bool` 统一给 `matcher.rs`、`src/config/hooks/discovery.rs`（当前遗漏 `-`）、`src/ui/main_content/lx/slash_hooks.rs` 复用，消除三处规则漂移；
  - 补充 `write|mcp__srv__.*` 不误命中 `write_stdin` 与 `^foo|bar$` 复杂正则不被拆散的单测。

---

## P2（中优先级：边界错误、状态不一致、规范违例）

### P2-1：`sandbox_gate` 对 `logical` 与 `resolved` 双重检查工作区边界，遇到跨工作区符号链接时陷入无解死锁

- **关键位置**：`src/chat/tools/sandbox_gate.rs:41-57`、`src/chat/tools/sandbox_gate/tests.rs:90-109`、`src/chat/tools/cwd.rs:370-399`
- **错误原因**：
  - 当工作区 `/repo` 内存在指向外部目录 `/outside/target` 的符号链接 `link` 时，写入 `/repo/link/x.txt` 产生分叉：`logical = /repo/link/x.txt`（归属 `/repo`）而 `resolved = /outside/target/x.txt`（归属 `/outside/target`）。
  - `ensure_writable_resolved` 对 `[logical, resolved]` 逐个调用 `check_write_workspace_boundary(&ctx.cwd, candidate)`，要求两个路径**同时**落在同一个 `ctx.cwd` 内，数学上无解：
    - `cwd = /repo` 时，`resolved` 触发 `NeedsSwitch(/outside/target)`；
    - 切换到 `cwd = /outside/target` 后，`logical` 触发 `NeedsSwitch(/repo)`；
    - 同时 `AutoBeforeWrite` 仅检查 `logical`（`extract_write_or_edit_targets`），会立即把 `cwd` 自动切回 `/repo`，然后再被 `sandbox_gate` 拒绝，造成死循环。
- **影响**：工作区内指向外部（即便已加入 `writable_roots`）的合法符号链接目录彻底无法写入。
- **修复方案**：
  - `ensure_writable_resolved` 中的 `check_write_workspace_boundary` 仅对 `logical` 执行工作区单焦点边界检查；
  - `resolved` 继续由后续的 `ensure_path` / `ensure_danger_path` 执行沙箱写权限策略（未授权的外部符号链接目标仍被 `SandboxDenied` 拒绝，符合 `symlink_pointing_outside_is_rejected_after_resolution`；已明确授权或切至物理路径后直接写入均不再死锁）；
  - 补充"符号链接指向外部 `writable_roots` 授权目录 / 切换至目标目录后不再回弹"的回归测试。

### P2-2：Web 设置页 Hooks 拆组造成 `groupIndex` 偏移，`hooksState.entries` 开关/信任键全面错位；且 `*` 与空值引发无谓拆组

- **关键位置**：`assets/settings_hooks.js:239-243, 614-637`、`src/config/hooks/discovery.rs:354`
- **错误原因**：
  1. `hooksState.entries` 的每条记录以 `"{prefix}:{snake_event}:{group_idx}:{handler_idx}"` 为键，前端 `entryForRef` 按 `:event:groupIndex:handlerIndex` 后缀匹配。
  2. `syncHookEditorToDraft` 在多 handler 同组修改 `matcher` 时执行 `splice(prevGroupIdx + 1, 0, newGroup)`，导致后续组索引全量 `+1`、新组自身变为 `(prevGroupIdx + 1, 0)`、原组剩余 handler 的 `handlerIndex` 前移，但 `hooksState.entries` 未同步重编号，导致列表中禁用徽标错位、编辑器 `Enabled` 复选框失效或切错条目开关。
  3. 比较 `nextMatcher !== prevMatcher` 时未把 `*` 与 `undefined`（缺省）归一化，多 handler 组点击 `All tools (*)` 也会触发不必要的拆组。
- **影响**：用户修改共享组某条 Hook 的目标工具后，同事件其他 Hook 的禁用状态显示与切换错乱，甚至保存后失活 Hook 静默复活。
- **修复方案**：
  - `syncHookEditorToDraft` 比较前将 `""` / `"*"` 统一归一化为 `undefined`（选中 `All tools (*)` 不写入多余 `"*"` 或拆组）；
  - 抽取 `remapHooksStateEntriesAfterEdit`：在同组拆组、跨事件移动、删除 handler 时同步重映射内存中 `hooksState.entries` 对应 `scope` 与 `event` 的组/处理器下标后缀；
  - 在 `tests/web_assets` Node VM 测试中新增断言：拆组后 `entryForRef` 仍准确命中原各条目的 `enabled` 状态，且 `*` 与空值不触发拆组。

### P2-3：`GET /api/hooks` 对未信任项目仍读取 `cached_snapshot` 暴露 MCP Server，且单测存在假覆盖

- **关键位置**：`src/settings/service/hooks.rs:167-193`、`src/settings/service/tests/hooks.rs:264-273`
- **错误原因**：
  - `effective_servers` 正确跳过了未信任项目的 MCP 配置，但随后 `if let Some(proj) = selected` 无条件读取 `manager.cached_snapshot(&proj.root)` 并把 `snapshot.servers()` / `snapshot.tools()` 写入 `availableTools`，未检查 `proj.trusted`。
  - 测试 `hooks_api_lists_enabled_mcp_servers_without_disabled_or_untrusted_ones` 虽创建了 `untrusted_repo`，却从未将其注册到项目历史或向其缓存快照注入 server，导致未信任过滤实际未测。
- **影响**：未信任仓库缓存的 MCP server 名仍出现在 Hooks 选择器中。
- **修复方案**：
  - 仅在 `proj.trusted` 为 `true` 时读取 `proj.root` / `repo_root` 的项目级 `cached_snapshot`；未信任项目仅返回已启用的用户级配置及安全过滤结果；
  - 完善单测：在未信任项目缓存中注入独占 server，明确通过 `?project=<untrusted>` 查询 `GET /api/hooks` 并断言其不出现在 `availableTools.mcpServers` / `mcpTools`。

### P2-4：`AutoBeforeWrite` 在 `Moved` 之后若相对路径重定位失败被静默吞掉

- **关键位置**：`src/chat/agent_loop/cwd_switch.rs:279-284`、`src/chat/tools/cwd.rs:403-451`
- **错误原因**：
  - `host.change_directory` 返回 `Moved` 后，`context.set_cwd(to)` 已生效，但紧随其后的 `relocate_write_or_edit_arguments` 使用 `if let Some(relocated) = ...` 静默忽略了 `None`。
  - 若未来解析边界变化导致重定位返回 `None`，`write`/`edit` 将携带基于 `old_cwd` 的相对路径在 `new_cwd` 下执行，造成路径双拼错写（例如 `new_cwd/.worktrees/feat/src/...`）。
- **修复方案**：
  - `relocate_write_or_edit_arguments` 返回 `None` 时拒绝继续写盘，返回 `PreWriteSwitchOutcome::Reject(...)` 并携带明确错误（同步补充边界单测）。

### P2-5：`Copy path` / `Sync workspace to terminal cwd` 对 `lx` 窗格读取陈旧 `pane.cwd`，与顶边框展示矛盾

- **关键位置**：`src/app/update/menu/mod.rs:415-420, 602-608`、`src/ui/main_content/panes.rs:146-154`
- **错误原因**：
  - 嵌套在 `lx-tui` 内的 `lx` 进程不调用 `chdir`，`/cd` 或写前自动切换只更新会话级 `active_cwd` 并经 `OSC 777;lx-cwd` 同步给外层 `pane.terminal.lx_cwd()`。
  - `panes.rs` 顶边框已优先读取 `pane.terminal.lx_cwd()`，但右键菜单的 `CopyPath` 与 `SyncWorkspaceToTerminalCwd` 仍只读 `pane.cwd`（启动目录），导致“窗格右上角显示目录 A，右键 Copy path 复制出目录 B”。
- **修复方案**：
  - 在 `Pane` 上提供只读辅助方法（或 `menu/mod.rs` 共用逻辑）：当 `pane.agent` 为 `AgentKind::Lx` 时优先取 `pane.terminal.lx_cwd()`，否则回退 `pane.cwd`，使顶边框展示、复制路径、同步工作区目录三者口径一致，并补充单测。

### P2-6：`tests/web_assets.rs` 膨胀至 1758 行，违反 1500 行测试文件上限

- **关键位置**：`tests/web_assets.rs`（原 1548 行，本分支新增 210 行至 1758 行）
- **错误原因**：遵循 `docs/standards/code-writing-standards.md`“单测试文件上限 1500 行、按场景维度拆分子文件”规范，本次 Hooks 工具选择器 Node 测验未拆分直接堆入单体文件。
- **修复方案**：将 `tests/web_assets.rs` 拆分为 `tests/web_assets/main.rs` + `tests/web_assets/hooks.rs` + `tests/web_assets/i18n.rs`（保持 `cargo test --test web_assets` 目标名不变，每文件控制在 1000 行内）。

### P2-7：`design.md` 与 `task.md` 多处与最终实现滞后或冲突

- **关键位置**：`docs/feature/lx-hook-tools-write-cwd-and-panel-path/design.md`、`task.md`
- **错误原因**：后续迭代修改了多处关键实现但未回写特征文档：
  1. 文档状态仍标注 `待用户审核确认（未开始代码实现）`；
  2. `AutoBeforeWrite` 已改为 `CwdSwitchSource::Tool` + 合成 `auto-cd:<parent_call_id>` 内联 `■ Change directory` 卡片 + `replay_pair` 跳过（而非 `CwdSwitchSource::User` + `◆ Working directory`）；
  3. 新增 `ReadRegistry` 写后即时刷新（`refresh_from_disk`/`remove`）与 `write.read_version` / `edit.read_versions` 参数可选化未入档；
  4. 新增 `edit/locate.rs` 乱序独立 hunk 回退与四级匹配引擎未入档；
  5. M3 已升级为 `compact_path_middle` 按目录层级折叠与 `MAX_PATH_WIDTH = 36` 封顶，文档仍写 `ellipsize_middle` 与宽窗格无封顶。
- **修复方案**：全面回写 `design.md` 与 `task.md`，并同步更新本 `review.md` 状态。

---

## P3（低优先级：健壮性、一致性与债务清理）

### P3-1：Web 规范与 Glass 主题未同步 `settings_hooks_tools.js`

- **位置**：`docs/standards/html-assets.md:35, 50`、`assets/theme.css:669-685`、`assets/settings_hooks_tools.js:142-148`
- **原因**：`html-assets.md` 清单与加载顺序未列出 `settings_hooks_tools.js`；`theme.css` 未给 `.hooks-tools-panel` / `.hooks-tool-chip` / `.hooks-matcher-mode` 补 Glass 胶囊圆角与毛玻璃覆盖（`.hooks-matcher-mode` 还被 `.provider-tabs` 规则加了 `margin-bottom: 10px` 和直边底线）；`repo` 只读态下 `#hook-tools-filter` 过滤框未同步禁用。
- **修复**：本次一并修复。

### P3-2：`OSC 777;lx-cwd` 含 `;` 路径断同步且未限制绝对路径

- **位置**：`src/terminal/mod.rs:109-131`
- **原因**：`osc_dispatch` 写死 `[b"777", b"lx-cwd", payload]`，合法 POSIX 路径含 `;` 时被多段切片丢弃导致外层路径静默冻结；`parse_lx_cwd` 未检验 `Path::is_absolute()`，允许相对路径伪造展示。
- **修复**：`osc_dispatch` 当 `params.len() >= 3 && params[0] == b"777" && params[1] == b"lx-cwd"` 时以 `;` 拼接 `&params[2..]`；`parse_lx_cwd` 增加 `Path::new(text).is_absolute()` 校验并补单测。

### P3-3：`compact_path_middle` 窄宽边界、`panes.rs` 注释/冗余与 `lx.rs` 重复块

- **位置**：`src/ui/text/workspace.rs:802`、`src/ui/main_content/panes.rs:22, 161-163`、`src/ui/main_content/lx.rs:578-597, 749-767`、`src/ui/text/tests.rs`、`src/ui/main_content/lx/tests/input_cwd.rs`
- **原因**：
  - `workspace.rs:802` 判断 `max_width > head_w + 2` 导致 `6` 列宽时跳过 `~/…/<leaf>` 退回整串省略，与 `panes.rs:22` 注释不一致（`~/…/a` 实为 5 列）；
  - `panes.rs:161-163` 先 `normalize_path` 再调内部同样 `normalize_path` 的 `paths_equal` 属于双重恒等调用；
  - `lx.rs` 欢迎页与聊天页复制了两遍相同的 `show_input_cwd` 逻辑（且 `lx.rs` 已 933 行）；
  - `compact_path_middle` 缺 CJK/Windows/极窄边界测试，`input_cwd.rs` 缺独立模式切换青色样式与窄宽隐藏测试。
- **修复**：本次一并修复与补测。

### P3-4：`slash_hooks.rs` 列宽截断用字节长度且未计入 `tools: ` 前缀

- **位置**：`src/ui/main_content/lx/slash_hooks.rs:150-162`
- **原因**：`part.len()` 按字节计算且未计入 `"tools: "` 7 列前缀，长工具名会直接溢出由外层 `truncate_to_width` 硬切而丢失 `+N` 提示。
- **修复**：改用 `UnicodeWidthStr::width` 并控制 `"tools: "` + 片段总宽，保证多工具场景优先留出 `+N`。

### P3-5：`edit/locate.rs` 乱序双尾插顺序反转 & 混合工作区错误提示缺路径信息

- **位置**：`src/chat/tools/edit/locate.rs:114-140`、`src/chat/agent_loop/cwd_switch.rs:178-189`
- **原因**：
  - `try_apply_unordered` 允许多个 `appended_tail`（`old_len == 0 && pos == lines.len()`）共存，但随后 `into_iter().rev()` 倒序 `splice` 会把同一末尾的多次纯插入按**相反顺序**写入；
  - `cwd_switch.rs` 跨工作区混合报错未列出冲突路径与工作区根，不利于模型自纠拆分。
- **修复**：`try_apply_unordered` 排序键保持同位置 `appended_tail` 的原始 `hunk_num` 正序（同 `pos` 时 `rev()` 不会颠倒 `hunk_num`——即排序按 `(pos, old_len, Reverse(hunk_num))` 或插入同起点尾部切片前统一合并/正序追加），并补充混合工作区报错详情与单测。

### P3-6：`write.rs` 与 `read_version/tests.rs` 过期注释

- **位置**：`src/chat/tools/write.rs:6-9`、`src/chat/tools/read_version/tests.rs:156-157`
- **原因**：仍写“必须带 `read_version` / `read_versions`”，与 `1b198269` 改成的可选参数语义矛盾。
- **修复**：本次同步注释。

### P3-7：`poll_process_cwds` 将 `terminal_agent_pid` 目录写入 `pane.cwd` 的语义外溢评估

- **位置**：`src/event/session.rs:158-174`
- **原因**：`poll_process_cwds` 把前台 Agent 进程 `cwd` 写入 `pane.cwd`，使原本代表 shell 目录的 `pane.cwd` 同时影响新建工作区预设根、AI Web `@` 根等非标题消费者；且 `poll_active_agents` 只扫描激活标签页而 `poll_process_cwds` 扫描 `all_pane_ids()`，非激活标签页的陈旧 `terminal_agent_pid` 在极端 PID 复用时有漂移风险。
- **处理**：记录为后续架构优化项（拆出独立 `pane.agent_cwd` 并在切换标签页/失活时校验），本次避免过度侵入与既有 `pane.cwd` 测试耦合，暂保持注释明确约束，先通过 P2-5 补齐 `lx_cwd()` 菜单一致性。

### P3-8：其他历史超限文件与模块拆分债务（记录备案）

- **位置**：
  - 生产文件：`src/chat/agent/exec/runner.rs`（1046 行）、`src/app/state.rs`（1036 行）、`src/chat/context/mod.rs`（1006 行）、`src/chat/agent_loop/mod.rs`（996 行，余量仅 4 行）、`src/chat/tools/cwd.rs`（533 行混杂 4 项职责）
  - 测试文件：`src/ui/tests.rs`（2917 行）
- **处理**：本分支仅向上述前 3 个生产文件微增 2–5 行字段/分支；后续迭代向其加新逻辑时需先按职责拆分子模块，避免继续膨胀。

### P3-9：Web `/api/hooks` 未选项目时的全局 MCP 工具快照与 UI 可访问性细节

- **位置**：`src/settings/service/hooks.rs:167`、`assets/web.html:1136-1140`
- **原因**：无任何项目选中时未从用户级默认根补充全局 MCP 工具快照（仅返回已配置的 `mcpServers`）；`#hook-matcher-label` 在工具事件下关联被隐藏的 `#hook-matcher`。不影响核心功能，记录备案。

---

## 修复执行记录与验证结果

1. **已修复 P1-1**：`src/chat/hooks/matcher.rs` 新增 `HookMatcher::Mixed`、`split_top_level_alternations` 与 `is_exact_tool_pattern`（`discovery.rs`、`slash_hooks.rs` 同步复用），`mcp__<server>__.*` 锚定为 `^(?:...)$`，`write|mcp__srv-a__.*` 不再误命中 `write_stdin`。
2. **已修复 P2-1 ~ P2-7**：
   - `P2-1`：`src/chat/tools/sandbox_gate.rs` 仅对 `logical` 调用 `check_write_workspace_boundary`，`resolved_target` 继续由策略拦截，消除外部授权符号链接互弹死锁；
   - `P2-2`：`assets/settings_hooks.js` 新增 `*` 归一化与 `remapHooksStateEntriesAfterEdit`，同步维护拆组/移动/删项后的 `hooksState.entries` 下标；
   - `P2-3`：`src/settings/service/hooks.rs` 仅在 `proj.trusted == true` 时读取项目级 `cached_snapshot`，`tests/hooks.rs` 补全真实未信任项目快照与配置测试；
   - `P2-4`：`src/chat/agent_loop/cwd_switch.rs` 在 `Moved` 后若 `relocate_write_or_edit_arguments` 返回 `None` 直接拒绝写盘；
   - `P2-5`：`src/app/update/menu/mod.rs` 抽取 `pane_effective_cwd` 并同步 `src/app/update/workspace.rs`，使 `CopyPath` 与 `SyncWorkspaceToTerminalCwd` 对 `AgentKind::Lx` 优先读取 `terminal.lx_cwd()`；
   - `P2-6`：`tests/web_assets.rs` 拆分为 `tests/web_assets/{main,hooks,i18n,openclaw,glass}.rs`，全部测试文件 ≤ 535 行；
   - `P2-7`：全面更新 `design.md` 与 `task.md` 对齐最终代码实现。
3. **已修复 P3-1 ~ P3-6（P3-7 ~ P3-9 备案观察）**：同步 `docs/standards/html-assets.md` 与 `assets/theme.css` Glass 样式、禁用只读 `#hook-tools-filter`、`src/terminal/mod.rs` 兼容 `;` 路径与绝对路径校验、`compact_path_middle` 6 列边界与 CJK/Windows 测试、`lx.rs` 抽取 `draw_local_input_top_labels`、`slash_hooks.rs` 按显示列宽截断、`cwd_switch.rs` 混合工作区报错携带冲突路径、`edit/locate.rs` 补锁多尾插顺序测试、清理 `write.rs`/`read_version/tests.rs` 过期注释。
4. **最终校验（已实测通过）**：
   - `cargo fmt --check`：通过
   - `cargo clippy --all-targets -- -D warnings`：0 errors
   - `node --check assets/settings_hooks_tools.js assets/settings_hooks.js`：通过
   - `cargo test --test web_assets`：**12 passed, 0 failed**
   - 受影响 `--lib` 测试全集（覆盖 `chat::hooks` / `config::hooks` / `settings::service` / `chat::tools` / `chat::agent_loop` / `chat::context` / `chat::prompt` / `chat::agent::exec` / `event::chat` / `event::standalone` / `terminal` / `app::update::menu` / `app::update::pane` / `app::state::lx` / `ui::main_content` / `ui::text` / `ui::standalone` / `ui::tests`）：**470 passed, 0 failed**。

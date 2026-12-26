# lx 会话费用与 Shell report：工作区代码与文档评审报告（`review.md`）

> 评审范围：分支 `feat/lx-session-cost-and-shell-report-audit`（`9357dabb..004569f6`，共 13 个提交，48 个变更文件）  
> 评审方式：3 路并行只读 `explore` 子代理分区审查 + CodeGraph 调用链与接线核验 + 对照 `design.md` / `task.md` / `plan.md` / `AGENTS.md`  
> 评审日期：2026-12-26

---

## 总览统计

| 级别 | 数量 | 定义 |
| --- | ---: | --- |
| **P0** | 0 | 必现崩溃、数据损坏、严重安全漏洞或阻塞编译 |
| **P1** | 6 | 违背真实性原则、核心能力未接线、计费错算或破坏消息语义配对 |
| **P2** | 14 | 真实边界缺陷、诊断误导、关键约束丢失或文档与实现显著脱节 |
| **P3** | 6 | 代码卫生、文案失真、死代码与单测边界缺口 |

---

## P0（阻塞级）

无。经 13 个提交全量核验，未发现必现 panic、数据库损坏、越权或终端恢复顺序回归。

---

## P1（高优先级）

### P1-1：`summarize_shell_verification` 可能谎报 `0 failed`，且 `error:` 抢先吞掉失败测试列表
- **位置**：`src/chat/tools/output.rs:342-407`
- **关键点**：
  1. `exit_code == Some(0)` 的多套件汇总仅检查 `test_result_lines.len() >= 2` 与 `total_passed > 0`，未验证每一行都为 `test result: ok.` 且 `; 0 failed;`。
  2. 非零退出时 `line.starts_with("error:")` 位于 `failed_tests` 检查之前，且未排除 Cargo 标准尾行 `error: test failed, to rerun pass ...`。
- **错误原因**：
  - 当命令以 `cargo test || true` 或 `cargo test a; cargo test b` 形式返回退出码 `0`，但前序套件出现 `test result: FAILED. 2 passed; 1 failed` 时，函数会直接返回 `all 2 test suites passed (5 passed, 0 failed).`，违反事实真实性约束。
  - 真实 `cargo test` 失败时末尾恒输出 `error: test failed, to rerun pass '--lib'`，被 `error:` 分支抢先匹配，导致 `failed_tests` 列表永不可达。
- **修复方案**：多套件汇总前严格校验所有套件行均为 `test result: ok.` 且 `; 0 failed;`（若含 `FAILED` 则明确回报失败数）；非零退出优先提取 `error[E` / `error: could not compile` 与 `failed_tests`，将泛化 `error:` 兜底后移并排除 `error: test failed`。

### P1-2：`pack_next_compact_chunk` 按单条 `ModelItem` 切分会拆断 `AssistantToolCall` / `ToolResult` 配对
- **位置**：`src/chat/agent_loop/auto_compact.rs:77-90, 525-555`
- **关键点**：注释与 `design.md` §5.3 要求保护工具调用与回执配对不跨块，但实际循环逐项比较 `cur_chars + chars > budget`。
- **错误原因**：当批量工具调用中的某条 `ToolResult` 跨过当前块剩余字符预算时，`AssistantToolCall` 留在 Chunk N 而其对应 `ToolResult` 被推入 Chunk N+1，摘要模型在两块中都只能看到半边上下文。
- **修复方案**：在 `pack_next_compact_chunk` 中按原子单元打包（将连续 `AssistantToolCall` 及其紧随匹配的 `ToolResult` 视为一组），整组能放下才一起纳入；仅当单个原子单元本身大于 `budget` 时回退有界投影。

### P1-3：`catalog_refresh.rs` 自定义供应商计费回填绕过本地与 OAuth `$0` 护栏并污染 `ai.json`
- **位置**：`src/config/ai/catalog_refresh.rs:628-648`（关联 `src/config/ai/pricing.rs:612-622`）
- **关键点**：后台全量刷新会无条件对 `ai.json` 中 `pricing: None` 的自定义供应商模型执行跨供应商定价回填并落盘。
- **错误原因**：未跳过 `lmstudio`、`is_local_base_url`、ChatGPT OAuth 与 `lxAuthSource == "oauth"`。若用户在本地端点（如 `127.0.0.1:11434`）运行与云端同名的模型，云端正价会被写回 `ai.json`；而 `pricing.rs` 对本地端点会优先采信显式正价，导致本地模型被永久误计费。
- **修复方案**：回填循环开头跳过 `lmstudio`、本地 `base_url`、ChatGPT OAuth 及 `lxAuthSource == "oauth"` 的供应商。

### P1-4：`opencode-go` 的 `cost == 0` 目录回退未限定精确目录定价，可能将新增免费模型误计为付费
- **位置**：`src/chat/usage_recorder.rs:137-148`（关联 `src/config/ai/pricing.rs:632-644`）
- **关键点**：`build_usage_log_insert` 仅以 `pricing.has_positive()` 判断是否丢弃服务端显式 `cost: 0`，未区分 `pricing` 来自 `opencode-go` 自身目录/配置还是跨供应商兜底。
- **错误原因**：当 `opencode-go` 上线未收录的新免费模型且返回 `cost: 0`（无 `opencode.allowance`）时，`resolve_billing_pricing` 会跨供应商返回其他渠道正价，触发回退把免费模型算成付费。
- **修复方案**：仅当 `opencode-go` 精确模型配置或 `catalog_model_pricing_exact("opencode-go", model_id)` 存在正价时才回退，跨供应商兜底价保留服务端显式 `cost: 0`。

### P1-5：`cache_diag` 预期重建登记与观测归类在生产路径零调用
- **位置**：`src/chat/cache_diag.rs:245-282, 330-372`（关联 `src/chat/agent_loop/micro_compact.rs`、`auto_compact.rs`、`src/event/chat/rewind.rs`、`src/chat/context.rs`）
- **关键点**：`record_expected_rebuild` 与 `classify_observation` 在生产代码无调用点，所有受控前缀改写仍触发 `WARN category="prefix_change"`。
- **错误原因**：W0a 实现了分类数据结构与单测，但未在 `micro_compact` / `auto_compact` / `rewind` / `replace_mcp_snapshot` 改写点登记 `ExpectedRebuildKind`，也未在响应结束时把真实 `cache_read` 用量接入 `classify_observation`。
- **修复方案**：在 4 个受控前缀改写点登记 `record_expected_rebuild(session_id, kind)`，并把 `classify_observation` 接入 usage 观察日志，消除 `#[allow(dead_code)]`。

### P1-6：`session_family_cost_coverage` 与 `session_cost_coverage_label` 未接入 TUI 底栏渲染与状态加载链
- **位置**：`src/ui/text/chat.rs:262-287`、`src/db/chat/usage_card.rs:198-266`、`src/ui/main_content/lx/status.rs:126-128`、`src/db/service/chat_load.rs:183`、`src/event/chat/rewind.rs:653`、`src/event/inventory.rs:105`
- **关键点**：W5 新增的覆盖率查询与文案函数处于未接线状态，底栏仍只显示 `session_cost_label(micro_usd)`。
- **错误原因**：`ChatStatus` 未保存 `total_requests` / `priced_requests`，加载与实时更新路径仍只维护单一 `session_cost_micro_usd`，导致全部缺价时隐藏费用、部分缺价时不显示 `(partial · x/y priced)`。
- **修复方案**：在 `ChatStatus` 与 `SessionCostUpdate` 增补 `session_cost_total_requests` / `session_cost_priced_requests`，在加载、rewind、inventory、实时 usage 更新全链路维护，底栏改为调用 `session_cost_coverage_label`，移除 `#[allow(dead_code)]`。

---

## P2（中优先级）

### P2-1：`summarize_shell_verification` 缺少截断感知且终态/普通非零退出覆盖不全
- **位置**：`src/chat/tools/output.rs:298-409`、`src/event/chat/background_reports.rs:182-189`
- **关键点**：后台报告仅含 50 KiB `snapshot.tail`，前台输出可被 `enforce_output_bounds` 或 RTK 200 行裁剪；同时未覆盖 `"stopped"`/`"cancelled"`、`"failed"`/`"error"` 与无诊断行的普通非零退出。
- **错误原因**：输出被尾部截取后可能丢掉前面 `38 passed` 仅剩空 doctest `0 passed`，从而误报 `No tests matched`；普通非零命令返回 `None` 未达到 W4 验收项。
- **修复方案**：引入截断标记感知（截断时不断言 `No tests matched` 或 `all N test suites passed`）；补齐 `"stopped" | "cancelled"`、`"failed" | "error"` 与普通非零退出摘要。

### P2-2：多分块自动压缩虚报 `omitted_turns`，且单项超限截断丢尾部并超出预算
- **位置**：`src/chat/agent_loop/auto_compact.rs:362-385, 543-549`
- **关键点**：`omitted_items = total_items - chunk_items` 把前后分块条目误报为“因上限被丢弃”；单项超限时 `.take(budget)` 丢弃末尾关键错误/约束，且追加提示后总长超出 `budget`。
- **错误原因**：多块摘要请求传入了全局起止序号与跨块差值作为 `omitted_turns`；超限单项仅保留头部而未预留后缀长度。
- **修复方案**：分块调用传真实块内序号与 `omitted_turns = 0`；超限单项改为扣除标记长度后的头+尾有界切片，并附省略字符数。

### P2-3：`stream_start.rs` 静默吞掉 `load_chat_session` 读库错误
- **位置**：`src/event/chat/stream_start.rs:335-344`
- **关键点**：`db.load_chat_session(...).ok().flatten()` 将 DB IO/锁错误与 `Ok(None)` 混同。
- **错误原因**：视图重建的工具记录默认 `context_cleared_at_ms = None`，读库失败若不告警静默跳过，已清理工具正文会无声复活。
- **修复方案**：改为显式 `match`，`Err(err)` 时输出 `tracing::warn!`（含 `reason = "replay_state_unknown"`、`session`、`error`）后再降级。

### P2-4：`compact::render_tool` 与 `replay.rs` 在无 `model_output` 失败工具上占位符不一致且重复输出 `error_text`
- **位置**：`src/chat/compact.rs:313-349`（对照 `src/chat/context/replay.rs:517-552`）
- **关键点**：`render_tool` 未走 `failure_content` 回退，导致清理态占位符字节数与 `replay.rs` 不一致；非清理态若 `model_output` 已含 `error_text` 会重复写两遍错误。
- **错误原因**：两处分别实现正文回退逻辑，未共享同一正文选择规则。
- **修复方案**：对齐 `replay.rs` 的 `failure_content` 分支，并在非清理态正文已包含 `error_text` 时跳过重复 `error:` 行。

### P2-5：`classify_observation` 在 `cache_read` 用量缺失时误归类为 `ReuseOrAppend`
- **位置**：`src/chat/cache_diag.rs:254-272`
- **关键点**：当 `has_usage == true` 且已有基线，但 `prev_cache_read` 或 `cur_cache_read` 为 `None` 时返回 `ReuseOrAppend`。
- **错误原因**：仅在两者均为 `Some` 时才检查回落，漏掉了“有 `input`/`output` 但缺缓存读字段”的观测缺失场景。
- **修复方案**：无预期变化但 `prev_cache_read.is_none() || cur_cache_read.is_none()` 时返回 `UnknownUsage`。

### P2-6：`micro_compact::estimate_payback_requests` 缺有限性校验且未接入日志
- **位置**：`src/chat/agent_loop/micro_compact.rs:190-221`
- **关键点**：极小 `p_r` 下溢或大数相乘上溢时可返回 `Some(f64::INFINITY)`；函数带 `#[allow(dead_code)]` 未输出到 `maybe_micro_compact` 日志。
- **错误原因**：只校验了输入有限性，未对除法结果校验 `.is_finite()`；未将估算结果带入清理诊断事件。
- **修复方案**：返回值改用 `steps.is_finite().then_some(steps)`；在 `maybe_micro_compact` 触发清理时记录回收估算诊断信息，移除 `#[allow(dead_code)]`。

### P2-7：`extract_reported_cost_nano_usd` 漏查 `response.opencode.allowance` / 丢弃显式 `0.0`，且 `usage_recorder` 未匹配 `opencode.ai/zen/go` 自定义端点
- **位置**：`src/chat/transport/mod.rs:321-329`、`src/chat/usage_recorder.rs:137-148`
- **关键点**：Responses API 封装在 `root.response` 下；`usage.cost` 缺失且 `opencode.allowance == 0.0` 时被 `*v > 0.0` 过滤；自定义 provider 配 `opencode.ai/zen/go` 未命中回退。
- **错误原因**：未与紧邻的 `copilot_usage` 检查链保持一致；`usage_recorder` 仅按 `provider == "opencode-go"` 硬匹配而忽略了已传入的 `base_url`。
- **修复方案**：补齐 `root.get("response").and_then(|r| r.get("opencode"))`；区分有效非负 `0.0` 与非法/缺失值；`usage_recorder` 同时识别 `base_url` 指向 `opencode.ai/zen/go`（仅精确目录匹配时回退）。

### P2-8：`catalog_refresh.rs` 用 `model.pricing.is_some()` 会跳过空对象 `pricing: {}`
- **位置**：`src/config/ai/catalog_refresh.rs:632`
- **关键点**：`Some(json!({}))` 时 `is_some()` 为 `true` 但 `parsed_pricing()` 为 `None`。
- **错误原因**：未通过 `ModelConfig::parsed_pricing()` 判断是否存在有效定价。
- **修复方案**：改为 `if model.parsed_pricing().is_some() { continue; }`。

### P2-9：`edit` 诊断与空 `old_string` / `edits[]` 回滚提示的三处边界缺陷
- **位置**：`src/chat/tools/edit/diagnostics.rs:169-180`、`src/chat/tools/edit/replace.rs:74, 135, 310-319`
- **关键点**：
  1. 传入 `format_closest_mismatch` 的行已剥离 `\r`，`\r` 检测不可达且无论是否含 `\r` 都报 `TAB (\t) or CR (\r)`；
  2. `edits[]` 失配时 `detect_already_applied` 检查的是已应用前序批次的内存 `lf_working`，若 `edits[#1]` 恰好引入了 `edits[#2].new_string` 会误导模型丢弃 `edits[#2]`；
  3. 空 `old_string` 提示移除了空/新文件使用 `write` 的出口。
- **错误原因**：未区分 TAB 与 CR 提示、未保留原文件 LF 视图作比对、重写提示词时删除了空文件兜底。
- **修复方案**：分别按实际命中的控制字符生成 TAB / CR 提示（并在 `replace.rs` 对原始行检测孤立 `\r`）；`detect_already_applied` 仅针对原始文件 `lf_original` 检查；空 `old_string` 提示补回 `or use write for an empty/new file`。

### P2-10：`spill.rs` 中段诊断提取未分级，前 16 条 `test result: ok.` 会饿死真实错误
- **位置**：`src/chat/tools/spill.rs:198-231`
- **关键点**：顺序扫描到 16 条即 `break`，低优先级的 `test result: ok.` 与高优先级 `error[E` / `FAILED` / `panicked at` 混排。
- **错误原因**：多套件测试输出中先通过的 16 个子套件占满配额后，后方真实编译错误/测试失败被完全丢弃。
- **修复方案**：将高优先级错误/失败行与普通汇总行分级收集（优先保留错误/失败/panic，仅在配额有余时补充 `test result: ok.`），并去重相邻重复行。

### P2-11：`schema.rs` 与 `subagent.rs` 精简描述丢失 3 项有效约束
- **位置**：`src/chat/tools/schema.rs:53-54`、`src/chat/tools/subagent.rs:20-31, 309`
- **关键点**：
  1. `write` 丢掉“覆盖已有非空文件需先 `read`/引用”；
  2. `send_input` 丢掉“`trigger_turn=false` 不能与 `delivery="steer"` 同用”；
  3. `spawn_agent` 丢掉“后台报告是证据而非用户批准”。
- **错误原因**：压缩工具描述体积时误删了 `LX_SYSTEM_PROMPT` 中并无等价覆盖的运行时校验/安全边界。
- **修复方案**：用最简短英文（各约 6–12 词）将这 3 条约束补回对应工具/参数描述。

### P2-12：`skills/render.rs` 骨架/缩略模式与 `INTRO` 文案冲突且会产生极短残片
- **位置**：`src/skills/render.rs:8, 20, 76-102`
- **关键点**：进入骨架模式后列表不含描述，但 `INTRO` 仍称列出了描述；`per_desc` 在 `6..18` 时会截出 `long…` 这类无用残片。
- **错误原因**：未根据实际渲染模式切换/追加提示，且描述下限阈值 `6` 过低。
- **修复方案**：将最小描述阈值提高到 `18` 字符；省略或缩略描述时追加一句明确说明（`Descriptions omitted/shortened for budget; read SKILL.md to confirm relevance.`）。

### P2-13：四端离线计价测试绕过了生产计价函数
- **位置**：`src/chat/transport/responses/tests.rs:989-996`
- **关键点**：使用测试内联闭包 `price` 计算费用，未直接调用 `UsageRates::compute_with_reported`。
- **错误原因**：若生产计价公式变更，该测试无法捕获回归。
- **修复方案**：改为通过 `UsageRates::compute_with_reported` 计算并断言四端均精确等于 `$0.014000`。

### P2-14：feature 文档（`design.md` / `task.md` / `plan.md`）状态与内容滞后
- **位置**：`docs/feature/lx-session-cost-and-shell-report-audit/{design.md,task.md,plan.md}`
- **关键点**：文档头仍写“待实施 / 产品实施未开始”；W6 之后 6 个提交（`opencode-go` 目录热覆盖与 `allowance`、高上下文微循环提醒、多套件测试汇总、`schema`/`subagent` 精简、`edit` 诊断）及 R1→R3 实测数据均未写入；`task.md` 存在多项超前勾选 `[x]`。
- **错误原因**：连续迭代与基准验证后未回写 feature 文档，导致文档与代码脱节。
- **修复方案**：同步更新 `design.md`、`task.md`（按真实代码完成度核准每一项勾选并补充 W6 后优化与 R1→R3 实测结果）及本文档修复状态。

---

## P3（低优先级）

### P3-1：`doom_loop.rs` 高上下文单步提醒对只读子代理/非 Rust 项目文案失真、可同歩双发且漏 `glob`
- **位置**：`src/chat/agent_loop/doom_loop.rs:150-189`
- **修复方案**：按 `context.is_subagent()` 区分通用只读/常规文案（去掉硬编码 `cargo test` 改为泛化表述）；若同一步已注入 `pending_warning` 则跳过效率软提醒；将 `"glob"` 纳入单探针探测集合。

### P3-2：`cache_diag.rs` `turns` 回退路径复用域分离标签 `5u8`
- **位置**：`src/chat/cache_diag.rs:211`
- **修复方案**：改为独立标签 `7u8`。

### P3-3：`resolve_previous_turn_finished_at_ms` 未核对 DB 行自身终态
- **位置**：`src/event/chat/stream_start.rs:44-60`
- **修复方案**：查库行时增加 `.filter(|row| row.status == "complete")`。

### P3-4：`output.rs` 死代码与 `ignored` 测试误判
- **位置**：`src/chat/tools/output.rs:346, 354-375`
- **修复方案**：移除不可达 `if code == 0` 分支与被包含的冗余条件；`0 passed; 0 failed` 检查同时要求 `; 0 ignored;` 才报 `No tests matched`；多套件仅统计成功解析的套件数。

### P3-5：细节卫生（`spill.rs` 截断符、`spill/tests.rs` 临时目录 PID、`replace.rs` 复用 `batch_multi`、`skills/render.rs` $O(n)$ 字符计数）
- **位置**：`src/chat/tools/spill.rs:209`、`src/chat/tools/spill/tests.rs:78`、`src/chat/tools/edit/replace.rs:315`、`src/skills/render.rs:108-111`
- **修复方案**：超长行截断补 `…`；测试目录拼 `std::process::id()`；复用 `batch_multi`；维护累加字符数避免循环内反复 `chars().count()`。

### P3-6：单测边界补齐
- **位置**：`src/chat/transport/tests.rs`、`src/event/chat/tests/stream_start_backfill.rs`、`src/chat/agent_loop/micro_compact/tests.rs`、`src/chat/agent_loop/tests/auto_compact.rs`、`src/chat/agent_loop/tests/doom_loop.rs`、`src/chat/tools/output/tests.rs`、`src/chat/tools/edit/diagnostics/tests.rs`、`src/chat/tools/spill/tests.rs`、`src/chat/cache_diag/tests.rs`、`src/chat/compact/tests.rs`
- **修复方案**：随上述每项 P1/P2/P3 修复同步补齐外部单测覆盖。

---

## 修复执行跟踪

> 全部 P1–P3 问题已在分支 `feat/lx-session-cost-and-shell-report-audit` 分批修复并完成 `cargo fmt`、`cargo clippy --all-targets -- -D warnings`（0 errors）及定向 `cargo test --lib` 回归验证：

- [x] **P1-1** `output.rs` 真实性与 `failed_tests` 优先级修复（提交 `5e43f298`，`chat::tools::output::tests` 35 passed）
- [x] **P1-2** `auto_compact.rs` 工具 call/result 原子单元分块修复（提交 `ea0c43f3`，`chat::agent_loop::tests::auto_compact` 12 passed）
- [x] **P1-3** `catalog_refresh.rs` 本地 / OAuth `$0` 护栏修复（提交 `6fe1df14`，`config::ai::tests::connect` 25 passed）
- [x] **P1-4** `usage_recorder.rs` `opencode-go` 精确目录定价回退修复（提交 `6fe1df14`，`chat::usage_recorder::tests` 6 passed）
- [x] **P1-5** `cache_diag.rs` 预期重建登记与响应观测归类全链路接线修复（提交 `ea0c43f3`，`chat::cache_diag::tests` 4 passed）
- [x] **P1-6** `ChatStatus` / 底栏定价覆盖率全链路接线修复（提交 `6fe1df14`，`ui::main_content::lx::status::tests` 33 passed、`db::chat::usage_card::tests` 7 passed）
- [x] **P2-1 ~ P2-13** 全部中优先级代码缺陷修复（提交 `6fe1df14`、`ea0c43f3`、`5e43f298`，含 `responses::tests` 31 passed、`compact::tests` 29 passed、`micro_compact::tests` 5 passed、`stream_start_backfill` 2 passed、`spill::tests` 6 passed、`edit` 76 passed、`skills::render::tests` 6 passed）
- [x] **P2-14** `design.md`、`task.md` 与 `review.md` 状态和内容同步（本提交）
- [x] **P3-1 ~ P3-6** 全部低优先级卫生与边界单测修复（提交 `6fe1df14`、`ea0c43f3`、`5e43f298`，含 `doom_loop` 8 passed、`transport::tests` 2 passed）

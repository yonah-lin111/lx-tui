# lx 工具错误、重复读取保护与实时费用设计

> 2026-12-27 · 实施定稿 v2 · 源码基线 `6b0561e2` · [执行清单与验收](task.md) · [代码评审报告](review.md)
>
> **已完成实施与评审修复**（分支 `feat/lx-tool-progress-and-live-cost`）。下文原“拟议”条目已按实测与 [review.md](review.md) 完成落地与校准，关键修订已标注为“实施口径”。本文用 `src/` 相对仓库根定位代码。

## 1. 先看结论

| 会话 | 直接回答 | lx 需要改的地方 |
| --- | --- | --- |
| `sess-18f48378ab216830-0`（A） | 35 次调用有 6 次工具失败，另有 3 次工具成功启动但命令退出 1。包括文件不存在、Plan 禁用工具、Git 子命令不合法、`ls` 重复传程序名。 | 让 Plan 说明、参数示例、错误分类与实际准入一致。保留真实的文件未命中和权限拒绝。 |
| `sess-18f4c20082b5da18-0`（B） | 5 条后台 Shell 汇报中 3 条 `exit 101`：两次测试断言失败，一次链接失败。另 2 条 `exit 0`。**失败来自运行的命令**，5 条均成功投递。 | 纠正模型与卡片终态不一致、摘要丢失有效诊断、截断标志靠猜测、进程起止时间错记。 |
| `sess-18f4cd58ee8ccea0-0`（C） | 主线前期有 74 次成功文件变更；末两段 93 次只读调用、零文件变更，约 18 分 56 秒，已计价 $13.60674195。滑窗重读未被精确指纹捕获，旧结果反复清理放大了重读。 | 在已有检测器里增加按实际读取范围判断的两阶段保护。保留原有精确重复保护。 |
| C 的费用 | 主线 393 笔合计 $29.113998，子代理 60 笔未定价。运行时已计价，daemon 未把单步费用同步给 TUI；结束时重载账本才补齐。 | 入账后通知、按会话族取绝对快照；底栏只显示 `$29.11`，悬停展示 Main、Subagents、BTW 和计价覆盖。 |

### 1.1 已确认边界

1. 费用刷新和展示，以及能由现场记录和代码证实、能先写回归用例的 lx 缺陷，均纳入审核后的实施。外部测试本身、历史工作区源码不在修复范围。
2. 新增重读保护限高上下文 Build 主会话。先提示，持续高重复才暂停当前轮；用户可继续。正常只读调研、Plan、Explorer 不套用统一调用总数限制。
3. 费用按会话来源分组，**不按输入/输出 token 项拆价**。底栏只放金额，明细移入 tooltip。无正金额沿用隐藏规则。
4. 允许按证据涉及 `chat/agent_loop`、`chat/tools`、`chat/process`、`daemon`、`event`、`app`、`db`、`ui` 和对应测试。复用现有表；不迁移、不回写旧记录、不改变费率。`src/chat/agent/` 主要提供子代理和汇报相关能力，主循环不是在这个目录里运行。
5. 本次只新增两份评审文档。用户确认文档后再执行 [task.md](task.md) 中未勾选的任务；确认某个边界不等于批准全部实现。

### 1.2 证据口径与复查方法

- 三个 explore 分别只读检查 A、B、C；主线另核对计价日志、daemon 投影、状态栏和重读规则。Codegraph 用于追调用和获取源码，Codebase Memory 项目 `Users-yonah-projects-agent-lx-tui` 用于符号、调用方和索引覆盖核查。关键分支按当前工作区源码定位。
- 数据来自开发库 `~/.lx-t-dev/db/lx.db`（只读）及 `~/.lx-t-dev/logs/lx-tui.log.2026-12-26`。文内时间为 UTC+8，日志为 UTC。A 的 `turn_context` 为 `lx-30`，B、C 为 `lx-32`；提示版本只能辅助定位，不能反推当时二进制精确提交。
- `turn_index` 从 0 开始；`position` 是同一条消息内正文、工具等混排位置，不是第几次调用；`sequence` 是会话消息序号。steer 可拆出新消息段而仍在同一个 daemon run 内。`usage_log` 一笔是一次模型请求，不能与工具次数一一对应。
- 只对指定 session 和关联子会话取证。没有重跑历史命令。下列查询是只读复核模板，`:sid` 绑定目标主会话；不要把完整输出、命令参数、用户正文、模型内部推理或本机绝对项目路径复制进回归夹具。

```sql
-- 工具结果与进程返回分开计数；只对有 exit_code 的结果解释退出码。
SELECT m.turn_index, t.name, t.status,
       json_extract(t.result_json, '$.exit_code') AS exit_code,
       count(*) AS calls, count(t.context_cleared_at_ms) AS cleared
FROM agent_tool_call t JOIN agent_message m ON m.external_id = t.message_id
WHERE t.session_id = :sid AND m.session_id = :sid
GROUP BY 1, 2, 3, 4 ORDER BY 1, 2, 3, 4;

-- 进程行主键 p.id 与后台 sh_N 的 N 不同；N 在不同 runtime_epoch 可复用。
SELECT p.id, p.runtime_epoch, p.process_session_id, p.state, p.exit_code,
       p.started_at_ms - t.started_at_ms AS start_lag_ms,
       p.ended_at_ms - p.started_at_ms AS recorded_duration_ms,
       p.output_start, p.output_end, p.dropped_bytes
FROM agent_process p JOIN agent_tool_call t
  ON t.session_id = p.chat_session_id AND t.call_id = p.origin_call_id
WHERE p.chat_session_id = :sid ORDER BY t.started_at_ms;

-- 只读核对会话族，UNION 去重；与现有 root + 递归子代理 + 直接 BTW 口径一致。
WITH RECURSIVE tree(sid) AS (
  SELECT :sid UNION SELECT a.child_session_id FROM agent_subagent a
  JOIN tree ON a.parent_session_id = tree.sid
), family(sid) AS (
  SELECT sid FROM tree UNION SELECT child_session_id FROM agent_btw_thread
  WHERE parent_session_id = :sid
)
SELECT session_id, purpose, status, count(*) AS requests,
       count(total_cost_usd) AS priced, sum(total_cost_usd) AS known_usd
FROM usage_log WHERE session_id IN (SELECT sid FROM family)
GROUP BY 1, 2, 3;
```

## 2. A：工具失败和命令退出是两件事

2026-12-25 21:51:45–21:55:43，单轮主会话，无子代理，最终 `complete`。工具表 29 条 `completed`、6 条 `failed`。下表列出所有 9 个异常位置，互不重复。

| position | 现场输入特征 | 结果与归因 | 后续 |
| --- | --- | --- | --- |
| 7 | `read` 探测仓库根 `AGENTS.md` | `not_found`，该文件不存在；不是读取器故障 | 通过 `glob` 和 `README.md` 确认结构 |
| 19、24、28 | `program=ls` 且 `args` 又以 `ls` 开头，后接 `-la` 或 `-1A` | 三次均 `completed`、`exit_code=1`。现场输出把 `ls` 和选项当成不存在的路径；参数传错 | 换用 `glob`、`find`、`read`，未真正改正这组 argv |
| 29、30 | 已在 position 2 进入 Plan，仍用 `exec_command` 做只读探测 | 两次 `permission_denied`。Plan 禁用整个执行工具，与命令内容是否只读无关 | 后续停止使用该工具 |
| 35 | `git` 的 `args[0]=config` | 不在只读子命令许可范围，拒绝正确 | 依靠已有 Git 信息继续 |
| 38、39 | `git` 的 `args` 分别是 `["--stat","HEAD"]`、`["--name-only"]` | 少了 `diff` 等子命令，当前也显示 `permission_denied`，把可纠正的形状错误混成权限错误 | 未再次执行这两条 |

### 2.1 关键代码与最小修复

- `src/chat/agent_loop/mod.rs:1219–1246`：轮中切 Plan 保持工具声明前缀稳定；`src/chat/work_mode.rs:599–604` 却只明确禁止非只读 Shell，容易让模型推断可用 `exec_command` 做只读操作。`src/chat/agent_loop/admission.rs:170–196` 才是真正的执行边界。
- `src/chat/tools/schema.rs:624–635` 说明 argv 和 Git 白名单，但未说明 `args` 排除程序名。`src/chat/tools/inspect_command.rs:224–244,384–398,634–702` 校验 Git 子命令、透传 `ls` 参数。`src/chat/tools/types.rs:462–468` 的工具失败语义和子进程退出码不同。

```rust
// 现状：所有 inspect 参数解析错误都被映射成同一种 deny。
if let Err(msg) = parse_inspect_args_in_workspace(
    &call.arguments_json,
    Some(&plan_cfg.inspect_programs),
    Some(&context.cwd),
) {
    return Some(deny(msg));
}
```

拟议：在已有解析处区分参数形状和策略拒绝，由准入与实际执行共用分类，避免按错误字符串反推原因。只把缺子命令、选项占子命令位等明确形状错误映射到 `InvalidArguments`。未允许的程序、子命令、受限选项、目录策略仍拒绝；设置禁用 `inspect_command` 优先于任何参数提示。检查现有调用方，保留其错误传播和原有权限上限。

| 位置 | 拟议英文内容或行为 |
| --- | --- |
| Plan 模式说明 | `Plan mode disables exec_command and write_stdin, even for read-only commands.` 仅在允许时建议使用 `inspect_command`，按已有配置展示可用项。 |
| `args` 描述 | `Exclude the program name. For ls use ["-la"]; for git put the allowed subcommand first, e.g. ["diff","--stat","HEAD"].` 保留原工具限制。 |
| 错误反馈 | 缺子命令时给一个合法示例。`ls` 首参数也为 `ls` 且随后像选项、进程非零退出时，提示检查重复程序名；不修改真实参数、输出或 exit code。 |

`ls` 可以是合法文件名，`ls -- ls` 必须可用。禁止静默删首参数、猜测 Git 子命令、自动重跑或放开 Plan 权限。提示只在模型可见的既有说明/结果格式化处生成，复用同一回放文本。变更系统提示结构时按规范同步 `PROMPT_VERSION` 与预算测试。对 `not_found` 不隐藏、不伪装成功。仅凭错误次数不能证明编辑器、模型供应商或 MCP 发生故障。

## 3. B：Shell report 为什么红

主会话 196 次工具调用，其中 32 次 `exec_command`，工具表全部 `completed`。进程表 26 次前台退出、1 次停止、5 次超过前台等待窗口后继续在后台运行；6 个子会话没有 Shell 进程。7 条携带汇报数组的消息展开为 6 条子代理汇报和 5 条 Shell 汇报。不能直接数消息行。5 条 Shell 正文都等于对应的持久化输出尾部。

| 消息 sequence / 报告 | 进程行 id | exit | 现场证据 | 判断 |
| --- | ---: | ---: | --- | --- |
| 14 / `sh_9` | 2201 | 101 | `71 passed; 6 failed`，含 Todo 多行编辑光标列和续行位置断言 | 测试未通过 |
| 16 / `sh_13` | 2205 | 101 | `181 passed; 1 failed`，Prompt Todo 选择范围边界断言 | 测试未通过 |
| 18 / `sh_14` | 2206 | 0 | 多组测试成功尾部 | 该命令成功 |
| 26 / `sh_1` | 2219 | 101 | `ld: symbol(s) not found for architecture arm64`、`clang: error: linker command failed` | 构建链接失败。内层链接器退出 1，外层命令退出 101，不能据此判定缺符号的更深原因 |
| 28 / `sh_2` | 2220 | 0 | 后续验证命令退出 0 | 该命令成功，不覆盖前次失败 |

`120s` 是这五次转后台的等待窗口，不是五次进程超时终止。初始工具卡保留交还控制权时的结果，最终进程状态单独结算。不得把后台启动时 `exit_code=null` 当成成功退出，亦不能重写初始工具记录来消除错误状态。

### 3.1 状态分裂与摘要

`src/event/chat/process_events.rs:168–192` 将所有正常退出都映射为 `completed`。`src/event/chat/background_reports.rs:171–223` 将该字串带给模型，再按退出码单独计算卡片状态。因此三条失败在模型侧为 `completed` 加 `exit_code=101`，卡片为 `failed`。这解释了冲突，但没有制造测试或链接错误。

```rust
// 当前两个映射分别存在于不同文件。
ProcessState::Exited { code: Some(0) } => "completed",
ProcessState::Exited { .. } => "completed",
// 卡片的另一层判断：
if item.exit_code.is_some_and(|c| c != 0) { "failed" } else { "completed" }
```

拟议：在已认领后台汇报的终态快照上统一计算**命令结果**，卡片和模型共用同一判定，保留细分原因。进程表生命周期仍为 `exited` 等原值；`failed` 指命令失败，不等于工具启动失败。原 `claimed_bg_report` 一次性认领和去重逻辑保留。

| 终态输入 | 模型 state / 卡片 state（UI 徽标） | 必须保留 |
| --- | --- | --- |
| 退出 0 | `completed` / `completed`（无错误徽标） | 真实退出码；输出有失败证据时摘要指出冲突，不擅改码 |
| 非零退出 | `failed` / `failed`（红色 `command failed`） | `exit_code`、命令标题和诊断 |
| 退出码缺失 | `failed` / `failed`（红色 `command failed`），说明 `Exit status unavailable` | 不编造 0 或声称工具未启动 |
| 启动或运行时故障 | `error` / `error`（红色 `process error`） | 独立原因；不冒充命令自报错 |
| 超时、中断、主动停止 | `timed_out` / `interrupted` / `cancelled`（红色 `timed out` / `interrupted`、黄色 `cancelled`） | 保留原因，不概括为测试失败 |

*实施口径（视觉一致性）*：`▲ Shell report` 三角标记与动词恒定保持绿色工具色（`style::chat_tool_verb()`），代表“汇报投递本身成功”；命令/进程异常仅通过右侧分隔符后的彩色细分徽标区分。

`src/chat/tools/output.rs:346–478` 现有识别优先保留编译器错误和具名失败测试。增加两个受限兜底：有 `test result: FAILED.` 但缺少 `test … ... FAILED` 时取失败套件统计，必要时从 `---- … stdout ----` 取有界名称；针对 `ld: symbol(s) not found`、`clang: error: linker command failed` 取有界链接诊断（最多保留 2 条关键行以同时保留缺失符号与内层退出码 1，且优先级排在测试失败之后避免测试 stdout 误报）。先查具体错误再用泛化文案，保留已有退出 0、零测试命中、部分输出规则。汇报原文与模型摘要分开，卡片不重复贴模型包装。

### 3.2 时间与截断

| 证据 | 当前路径 | 拟议修复 |
| --- | --- | --- |
| 5 个 `started_at_ms` 晚于调用启动 120,006–120,034 ms | `src/event/chat/tool_calls.rs:376–457` 交还工具结果时才建行，`src/db/chat/process.rs:98–115` 取当时的时间 | 从已有进程快照传实际启动时刻，未取得才回退现有时钟。不得简单减常量 120 秒。 |
| `sh_1` 汇报 161,035 ms、DB 起止相减 320,926 ms；`sh_2` 为 234,508 / 145,859 ms | `src/db/chat/process.rs:162–200` 更高 revision 可重写终态时间，部分结束时间与运行时清理对齐 | 优先真实 `ended_at_ms`，首次终态写后固定；迟到快照只允许按原 revision 规则补输出，禁止重置终态或重复汇报。 |
| `sh_1` 总末偏移 903,157，展示自 851,957 起，保留 51,200 字节，环形缓冲已丢 641,013 字节 | `src/chat/process/manager/handle.rs:284–291`、`src/chat/process/output.rs:16–19` 有两级保留；`background_reports.rs:182–183` 却按 48 KiB 和单词猜截断 | 分开记录“报告略去的前缀”和“缓冲区已淘汰”。从快照透传真实偏移；不可把两数相加，也不可因正文长就认定截断。 |

报告首行 `nced from:` 是尾部切片结果。`OutputBuffer::read_tail_line_aligned` 基于**原始字节**判断 `from - 1` 是否已位于行边界（`\n`/`\r`）；仅确认首行残缺且首个原始 `\n` 后仍有非空白内容时才跳过残行并同步推进真实原始字节偏移 `start`；超长单行（含末尾空行）保留有界尾部。`PendingShellReport` 向模型和卡片传递截断事实（`output_truncated: bool`，旧持久化记录缺字段时默认 `false` 可正常加载），卡片以英文短标识 `Output truncated` 提醒并纳入历史缓存指纹。外部压缩器产生的省略提示和 lx 自身截断分别处理。`src/ui/main_content/lx/history/report.rs` 保持既有独立折叠、压暗 Markdown、行高与命中共用几何。

## 4. C：为什么看起来一直在查却没有交付

### 4.1 时间线和费用

2026-12-26 20:25:33–23:38:23，主模型 `google/gemini-4-neon`。主线 378 次调用（366 完成、12 失败），3 个只读 Explorer 共 57 次，合计 435 次。主线 11 次编辑失败主要是旧文本未匹配或匹配多处，另一次读错 `lx/mod.rs` 路径。成功变更对应 67 次 `edit`、7 次 `write`；变更次数不等于文件数。

| turn_index | 现场活动 | 结论 |
| --- | --- | --- |
| 0–2 | 调研、3 个 Explorer、3 次 `ask` 等答约 2,006 秒，写设计文档 | 不把等待用户算成空转 |
| 3–17 | 进入 Build、实现、验证；13 条后台验证回报，10 条退出 101；第 13 段单文件 5 次编辑失败后成功 | 有真实变更和失败重试。不能根据没有立即写入或相似命令推断死循环 |
| 18 | 建立 5 个验证文件，段末输入约 240k | 到此已有全部 74 次成功变更 |
| 19，23:19:28–23:32:42 | 用户要求修折叠闪现、Plan 删除线与 Ask 配色。49 `read`、22 `search`、3 `mcp_call`（图检索）、1 `glob`；75 笔 $10.3576416 | 仅检索，零编辑、零验证命令；之后因 steer 分段 |
| 20，23:32:42–23:38:23 | 用户追问进度，15 `read`、3 `search`；19 笔 $3.24910035，含末次取消请求 | 仍未产生改动，最终用户停止 |

最后两段的费用按主线 `usage_log.created_at_ms` 对齐 assistant 时间窗，边界无重叠记录。运行日志显示同一个 pane 8、generation 1 的第 19 轮从 23:19:28 持续到 23:38:23，`reason=cancelled`，与数据库中 steer 后分成两段一致。一次请求可返回多个工具，也可以没有工具。

### 4.2 现有保护为何没拦住

1. `src/chat/agent_loop/doom_loop.rs:18–30,75–130,247–257` 以工具名和规范化参数做指纹。相同调用 3 次警告、5 次中断，另查 2–4 步短周期。现场同段相邻精确重复为 0。读取 `plan.rs` 的 `246+120` 与 `245+120` 对文件范围几乎相同，指纹却不同。
2. `doom_loop.rs:174–198` 对预测上下文至少 50k、单步单次 `read/search/glob/exec_command` 连续 6 次只提示一次；MCP 会打断计数。`src/chat/agent_loop/mod.rs:735–742,889–892` 在 steer 或无工具步重置。内存提示不是持久化注入记录，不能仅凭 DB 断定提示有没有到达模型。
3. 末两段 `history/tool/plan.rs` 读 13 次、`history/tool/tree.rs` 10 次、`grid.rs` 7 次。第 19 段 75 条里 **70 条后来有清理时间**，分 8 批，部分发生在下一段；不是 70 次独立清理，也不能证明每次重读前内容均已丢失。
4. `src/chat/agent_loop/micro_compact.rs:21–29,125–128,181–186,245–293` 保护最近 10 条，软阈值上限 200k，压力分支最低节省 10k；先写清理标记再以占位替换旧结果。`auto_compact.rs:25,64–75` 默认上限 360k。现场没有完整 compact checkpoint。末段实测输入 335,361，**不等同**运行时下一次请求预测值。清理后重取证据是放大因素，不能证明是唯一原因。

### 4.3 最新公开实现对照（2026-12-27 联网核对）

| 产品与来源 | 一手证据 | 对 lx 的约束 |
| --- | --- | --- |
| [Codex CLI 0.180.0，12-23](https://github.com/openai/codex/releases/tag/rust-v0.180.0) | 固定版本 [turn.rs:815–957](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/session/turn.rs#L815-L957) 以 `model_needs_follow_up`、`has_pending_input`、`resume_prompt` 决定是否继续，另处理 token 压力与停止钩子；[采样前压缩](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/session/turn.rs#L1716-L1755) 独立处理。 | 从核对的主循环未证实通用的同文件重读硬阈值。[历史 issue #27759](https://github.com/openai/codex/issues/27759) 是旧版复现，不能当作当前版本保证。 |
| [Claude Code 2.1.358，12-24](https://github.com/anthropics/claude-code/releases/tag/v2.1.358) | [2.1.317 更新记录](https://github.com/anthropics/claude-code/blob/v2.1.358/CHANGELOG.md#L4369) 移除未变文件的占位返回，重读可拿到正文。[工作原理](https://code.claude.com/docs/en/how-claude-code-works) 和 [故障排查](https://code.claude.com/docs/en/troubleshooting#auto-compaction-stops-with-a-thrashing-error) 说明压缩后反复立即填满时停止自动压缩并报错。 | [2.1.212 专项上限](https://github.com/anthropics/claude-code/blob/v2.1.358/CHANGELOG.md#L9136-L9137) 针对 WebSearch 与子代理创建。[SDK 预算](https://code.claude.com/docs/en/agent-sdk/agent-loop) 也不是交互端通用重读限制。公开材料不够推断其内部私有算法。 |

以下阈值是用户确认的 **lx 自有规则**，不归因给上述产品。保留重读正文能力，不为避免重复而把读请求替换成“文件未变”。

*实施口径（上游上下文联动优化）*：在保持冷缓存清理（`idle_expired`）与强压兜底（`force_pressure_check`，`10_000` tokens）不变的前提下，`micro_compact.rs` 对**热缓存软压力路径**额外保护当前真实用户轮内的 `read` 结果不被清掉，并将热路径最小净回收门槛提至 `30_000` tokens，打断“清理 → 失忆 → 重读”正反馈；同时 `doom_loop.rs` 将已证实只读的 MCP 调用与 `mcp_search` 纳入 6 步单发探测计数，第 1 阶段重复读警告从最近 12 条内按 `(path, version)` 与 `is_repeat == true` 点名重复最多的前 2 个文件名（同名冲突补父目录名消歧）；失败的写/编辑调用不重置重复读窗口，`ReadObservation.path` 做纯词法规范化。

### 4.4 拟议：从工具实测结果识别反复覆盖

**作用域**：普通交互式 Build 主会话，`predicted_next_tokens() >= 50_000`。使用当前模式及角色/请求来源识别，不能仅靠 `!is_subagent()` 把 BTW、无头任务也算进去。只处理已成功提交、可确定版本和实际行范围的文本文件读取。目录、图片、越界空读、参数失败、文件版本未知、行内容被截断或只送模型预览的读取不计样本。分页本身不排除：以实际返回 `start_line..=end_line` 为准，不拿 `limit` 代替。

**采集**：`src/chat/agent_loop/tool_batch.rs:268–329` 的 `commit_result_with_notes` 在 `ToolOutcome::Executed(result)` 移走结果前提取小型元数据，仅在 `host.finish_tool(...).await?` 成功后交给当前步。串行与并行批次共用此处、按 ordinal 观察。`ModelContext` 只需维护当步暂存或通过已有结算返回值传递；检测器持有跨步窗口。禁止解析渲染文本、重新读盘、扫描 DB 或复制正文。

| 状态 | 判定与动作 |
| --- | --- |
| 收集 | 保留最多 32 次有效读的 `(resolved_path, file_version, start, end)`。先在此前窗口中求**同路径、同版本**区间与本次交集的并集长度，去重后除以本次实际长度，再推入本次。新版本不继承旧版本覆盖。 |
| 重读 | 覆盖至少 80% 记 1，否则 0。最近 12 次有效读满且有至少 6 次重读，当前步结算后向下一次采样提示收敛；同一步多条读合并决策，不因一个批次触发两阶段。 |
| 已提示 | 从提示真正放入上下文后的下一步起，另计 **8 次**有效读；至少 5 次仍重读且没有改变工作状态的操作时，当前步结算后暂停。少于 5 次则解除，重新积累新窗口，避免同批再次触发。 |
| 暂停 | `src/chat/agent_loop/mod.rs:1435–1457` 现有畸形参数、预算、精确循环决策之后、下一次采样前，走 `interrupted_turn_with_reason("repeated_read_no_progress", usage, billing, throughput)`。不发额外总结请求；不把它记成模型失败或用户手动取消。 |
| 重置 | 用户 steer、新轮、工作目录/模式变化、脱离高上下文、实际编辑/写入、执行验证等非探测操作清窗口。`search`、`glob`、已确认只读的图检索穿插不增不清。未知 MCP 按可能改变状态处理；不按工具名猜其只读性。微清理只移除正文，不清计数。 |

拟议判定核心（伪代码；与精确循环检测分开保存 `warned`）：

```rust
let prior = recent.same_file_and_version(&read);
let covered = union_len_of_intersections(prior, read.range);
let repeat = u128::from(covered) * 5 >= u128::from(read.line_count()) * 4;
recent.push_bounded(read, 32);
match phase_at_step_start {
    Collecting => last_twelve.push(repeat),
    Warned => next_eight.push_until_full(repeat),
}
// 批次全部完成后才决策；优先已有取消、预算和精确循环保护。
```

提醒示例：`6 of your last 12 reads substantially overlap earlier reads of the same file versions. Use the evidence already gathered, take the next concrete action, or explain the blocker. Continued overlap may pause this turn.` 实际数字动态生成。与旧 6 步提醒同一步命中只发更具体的一条；旧精确规则优先且不能被新提醒提前置为“已警告”。用户可见消息：`Paused after repeated reads without progress. Send a message to continue.` 用消息级通知持久展示并在重载恢复，使用项目统一文字标记和英文文案，不占全局 toast。保留未消费输入、工具结果、计价和当前文件，取消与保护竞态只结算一次。

### 4.5 离线回放，不是线上收益承诺

按 `turn_index, position` 排序，用记录中的实际路径、版本和返回行范围回放；新段重置，在非 `read/search/glob/mcp_call` 处重置。该样本第 19 段三次 MCP 均为代码图只读查询，第一次预警前最后一次是 position 43。回放未重建每次采样的完整模型上下文、批次或用户对提示的反应。

| 范围 | 结果 |
| --- | --- |
| 第 0–18 段 | 没有命中新增预警；未模拟所有其他仓库的正常大型调研 |
| 第 19 段 | 49 次读中 48 次有有效范围。第 28 个有效读 position 81（23:26:29）命中 6/12；下一组第 8 个 position 105（23:29:03）为 6/8，达到暂停条件 |
| 第 20 段 | steer 后独立回放 15 个有效读，未命中新阈值；不能声称两段都会自动停止 |
| 暂停点之后 | 仅第 19 段剩余 16 笔为 $2.6553825。$13.61 是两段实耗，不是必然可省金额；新提示可能改变后续行为 |

误判风险：跨文件审查、清理后确有必要重读。用同版本范围、两阶段、作用域与明确恢复方式限制影响。上线前用脱敏区间夹具和负例评估；不能靠扩大阈值让回放“看起来通过”。

## 5. C：为什么手动停止才看到费用

### 5.1 账本已经有金额

| 来源 | 总请求 | 已定价 | 已知金额 USD |
| --- | ---: | ---: | ---: |
| Main 成功 | 392 | 392 | 29.02113360 |
| Main 取消 | 1 | 1 | 0.09286440 |
| Subagents，3 个会话 | 21 + 18 + 21 | 0 | 未定价，`NULL` |
| BTW | 0 | 0 | 无记录 |
| **合计** | **453** | **393** | **29.11399800** |

主线金额还可独立核对：输入 14.764941、输出 3.815340、缓存读 10.533717、缓存写 0。该拆法只作审计，界面按来源展示。`aborted` 已有实价仍计入；已知总额不是含未定价子任务的最终账单。不能将 `NULL` 用主模型价格补算。

开发日志 `role=daemon`：23:19:28 开始，23:20:03、23:23:11、23:25:50 的 `lx::cache` 观测分别带有约 $0.050489、$0.053215、$0.054064 的 `step_cost_usd`，23:38:23 才取消。日志只在部分观测点出现，笔数与总金额看账本。这些证据排除了“停止才第一次计算费用”。

### 5.2 同一轮有两个状态持有者

模型响应结束 -> `record_stream_finish` -> 本地 `StepCost`\
  ├─> daemon 无头窗格 -> `on_stream_delta` -> 金额已变\
  └─> `mirror_deltas_after_state_update` -> 未镜像金额 -> TUI 沿用旧值

正常结束或取消 -> `SessionExecutionSettled` -> `LoadChatSession`\
  └─> `session_family_cost_coverage` -> TUI 从账本恢复

| 位置 | 代码证据与影响 |
| --- | --- |
| `src/chat/usage_recorder.rs:330–417`、`src/chat/client/mod.rs:392–403` | 生产路径在独立线程写账本，立刻返回 `total_cost`，只对正的有限费用发 `StepCost`。收到 `StepCost` 时 DB 可能还没写完，零价和未知价也不会触发。测试路径同步写库，直接单测可能掩盖竞态。 |
| `src/event/chat/stream_start.rs:857–890` | 普通模型响应回投 `ChatNetEvent::Delta`，主线 `CompactSummary` 直接 `return`；若只靠内容回调转发成本，隐藏采样也可能漏掉。 |
| `src/daemon/coordinator/engine.rs:787–791,898–902` | 主线先调用 `on_stream_delta` 更新无头窗格，再镜像；单独的 `SessionCost` 分支也只累加到本地状态。 |
| `src/daemon/coordinator/engine/background.rs:323–394` | 镜像正文、思考结束、工具输入、`Usage`；其中 `Usage` 只发布上下文数量和输出阶段，`StepCost` 走 `_ => {}`。这是该样本运行中不刷新的关键断点。 |
| `src/daemon/protocol.rs:502–506,538–553`、`src/app/update/chat/daemon.rs:877–894` | `ContextUsageUpdated` 只传 `context_tokens`。`SessionExecutionSettled` 虽有 `cost_usd`，但 `engine.rs:849–860` 传 `None`，客户端也不据此算钱。 |
| `src/app/update/chat/daemon.rs:1049–1122`、`src/db/service/chat_load.rs:175–192` | 结算后未升格新轮时调度完整加载；接受加载才读会话族金额。取消正好走到这里，故出现跳变。正常结束同样可能补齐。 |
| `src/app/state/lx/chat/usage.rs:20–75`、`src/app/update/chat/mod.rs:737–888` | 简单增量不能表示未定价，旧总请求为 0 时计数不增加，多笔合并后也不能靠一次 `+1` 得出请求数。直接转播旧增量还会遇到断线重放、重载已计入的行再加一次。 |
| `src/ui/main_content/lx/status.rs:125–158,394–397,532–544` | 现有 `partial · … priced` 增加宽度，空间不足优先丢整个费用字段。这能导致看不见，但没有现场终端宽度证据证明它是本次延迟的原因。 |

```rust
// engine.rs:788–790，更新的是 daemon 进程自己的 AppState。
ChatNetEvent::Delta { key, deltas } => {
    update::on_stream_delta(state, &key, &deltas);
    mirror_deltas_after_state_update(state, &key, &deltas, coordinator);
}
// background.rs:379–391，Usage 分支发送 context_tokens 和 phase，结尾是：
_ => {}
```

**为什么不只补一个 `StepCost` match？** 它是写库前的一个正数，不包含零价、未定价、请求身份和来源。将其再加到已重载的账本上会重复计费。也不能对每个 token、鼠标移动或每帧渲染查库。

### 5.3 拟议：提交后通知，费用专用快照覆盖

目标时点是**每次模型请求的 usage 记录成功写入后**，不等整轮结束，不对还没收到 usage 的流逐 token 估价。选择发送轻量的“账本已变”事件，TUI 复用打开会话所用的同一开发库/隔离库做费用专项查询。事件不携带金额增量，重放只会要求重新取值。

`record_usage_log` 成功 -> 提交通知 -> 按归属发布 `SessionCostChanged`\
  ├─> daemon 客户端 -> 仅刷新已绑定的会话族\
  └─> 本地交互入口 -> 走同一费用刷新逻辑

`RefreshSessionCost` -> 后台读取绝对快照 -> 校验绑定与序号 -> 替换

#### A. 写端与同步边界

1. 沿用 `src/db/usage/mod.rs:552–610` 的 `record_usage_log`，沿用计价、请求标识、一次插入和 `INSERT OR IGNORE`。在 `src/chat/usage_recorder.rs` 现有写线程**成功返回后**发轻量通知。重复插入无变化时可以省略通知，发送冗余失效通知也不能增加金额。持久化失败只走已有错误日志，保留上一份已知快照，不自动重试模型。测试和生产共用提交后通知逻辑。
2. 将按运行实例注入的可选通知发送端随请求记录上下文交给写线程；载荷只需已入账会话 ID 及其影响的会话 ID。由 `event` 边界接到现有事件投递机制，`chat` 不依赖 `app`、`event` 或 `daemon`，不把发送端序列化到请求或日志，不建立全局静态回调。写线程独立于流的内容回调，末笔取消时即使 run 已收尾也可通知。纯无头、无订阅入口仍可单独记账。
3. 在 `db` 用既有会话关系按账本 `session_id` 求影响范围：自己、按子代理关系向上可达的父会话；若本行是直接 BTW 子会话，加其直接父会话。去重、防环，并与正向查询的深度限制一致。不要靠 `purpose`、当前焦点窗格、昵称或“所有可见会话”推断。通知到达时子任务可能已退出内存。无 session 的全局账目不投给任何窗格。
4. daemon 从现有引擎事件通道收到提交通知，`SessionCoordinator` 按受影响 ID 发布 `DaemonEvent::SessionCostChanged { session_id }`。这是会话级失效，不依赖 run 仍在 `active` 中，不修改 generation、聊天 revision、消息历史或加载状态。全局 SSE 序号继续用于事件流去重；**不拿聊天 revision 当账本版本**。
5. `src/daemon/protocol.rs:11` 当前版本 2；新增枚举变体需按现有发现/兼容机制递增协议（基线候选 3，实施前核对最新值），更新 `src/daemon/discovery.rs:349–386` 对应测试。遇到旧 daemon 走现有兼容协商，不能在活动轮次强杀服务，也不能给旧解码器直接发未知变体。协议升级与 DB `user_version` 无关。
6. 审计主流、子代理、BTW、自动/手动压缩、标题和回顾的计价上下文是否都传递通知发送端。`src/event/chat/{compact,recap,title}.rs` 的独立 `SessionCost`、`subagent/launch.rs`、`btw/run.rs` 的隐藏采样过滤与普通流 `StepCost` 必须统一口径。已接入已提交快照的 TUI 不再拿旧浮点增量更新同一份状态。移除无消费者的增量分支前核对非交互调用方；保留 `observe_response_usage` 的计价观测和整轮 `billing` 统计。不得新增第二次账本写入。

#### B. 查询、并发和失败恢复

- `src/db/chat/usage_card.rs:198–266,684–748` 的 `session_family_cost_coverage` 已返回总额、总请求、已定价请求，复用 `load_subagent_tree`、`load_btw_summary`、ID 去重和分批占位符。按 `session_id` 聚合后归类，保持来源优先级 Main、Subagents、BTW；同一行只进一组。用同一个读视图生成三个桶和总计。不要为了 tooltip 读取完整聊天记录、工具结果、进程尾部或整张 `/usage` 卡。
- 拟议值对象沿用 `SessionFamilyCostCoverage` 作为单桶统计，外层只放三桶，总数通过同一聚合规则派生。`COUNT(total_cost_usd)` 计入零价但跳过 `NULL`；`COALESCE(SUM(...),0)` 仅用于求和，不能据此判断“免费”。金额先按原精度求和，最后再转显示精度；不把三组舍入后的字符串相加。

```sql
-- 沿用现有 ID 分块与绑定参数；每组结果按真实会话归类。
SELECT session_id, COALESCE(SUM(total_cost_usd), 0.0),
       COUNT(*), COUNT(total_cost_usd)
FROM usage_log WHERE session_id IN (/* bound session IDs */)
GROUP BY session_id;
```

```rust
// 拟议数据形状，名称以实施时的现有类型为准。
struct SessionCostBreakdown {
    main: SessionFamilyCostCoverage,
    subagents: SessionFamilyCostCoverage,
    btw: SessionFamilyCostCoverage,
}
// 不传 delta，不传模型正文；token 是客户端单调分配的查询代号。
SessionCostChanged { session_id: String }
RefreshSessionCost { session_id: String, token: u64 }
```

- `app/update/chat/daemon.rs` 收到 `SessionCostChanged` 或重连 `Connected` 时按会话去重排入 `Effect::RefreshSessionCost { session_id }`；与 `lx-tui` 既有 `LoadChatSession` 等数据库效应一致，`RefreshSessionCost` 由 `Persistence::pump` 同步读取当前打开的同一 SQLite 连接并覆写所有仍绑定该会话的窗格（无异步乱序竞争）。查询失败保留旧快照；旧 `StepCost`/`SessionCost` 路径不再对 `LxChat` 累加浮点增量，确保底栏与悬停明细恒定同源。
- 首次加载、重连附着、SSE 缺口恢复、正常结束/手动停止、`/usage`、`/rewind`、价格回填后走同一快照赋值/失效规则。`src/db/service/chat_load.rs` 只有在会话加载被接受且 DB 查询成功时才写入新值（瞬时查询失败保留原快照）；切换会话或费用归零隐藏时同步清空该窗格的 `LxSessionCost` hover tooltip。
- 结算先于末笔写库时，结算查询可以暂时只有前 N 笔；随后提交事件必须仍能落到已空闲窗格，最终覆盖为 N+1。反向顺序同样只计一次。重连复用账本，无需保存事件增量历史。只在金额、任一桶或覆盖率变化时请求重绘，即使显示总额的两位小数没有变化，悬浮内容也可更新。
- 订阅建立、事件回投和后台查询必须不阻塞 UI；首次集成先验证单步提交通知能到达真实 daemon 客户端，再删除旧路径。禁止用固定延时赌写线程已完成。若现有入口不能携带实例级通知端，先在对应任务记录具体阻塞，再调整设计，不用共享全局单例绕开。

## 6. 右下角与 tooltip

| Before | After | Why |
| --- | --- | --- |
| `$29.11 (partial · 393/453 priced)` 或覆盖文案 | `$29.11`，右对齐、`style::muted()` | 不占用模型、上下文和运行指标空间 |
| 覆盖率挤入底栏，来源不可见 | 仅金额实际字符悬停 400 ms 后展示明细 | 与现有按钮 tooltip 延迟一致，不增加固定行高 |
| 旧 `Unpriced` 可占用底栏 | 无正金额隐藏整段；可通过 `/usage` 查详情 | 避免把未知写成 `$0.00`，遵守只显示金额的边界 |

现场 C 悬停示例，英文文案集中管理：

```text
Session cost                 $29.11
Main            $29.11   393/393 priced
Subagents     Unpriced      0/60 priced
BTW                  —      No requests
Total                    393/453 priced
```

1. `src/ui/main_content/lx/status.rs:125–158,217–220,394–397,534–544` 的布局与绘制统一调用 `src/ui/text/chat.rs:250` 的 `session_cost_label`。正数不足一美分显示 `<$0.01`，其余 `$n.mm`；沿用现有微美元精度。`session_cost_coverage_label` 不再参与底栏宽度；核对其他引用和测试后再决定是否保留。非 Automation、空间不足先舍弃费用，其他字段优先级不变。
2. 用 `StatusLayout.cost` 作为唯一矩形；在 `src/ui/main_content/lx.rs:97–104` 现有底栏命中封装旁暴露纯费用锚点函数。与绘制共用同一可见窗格、内容区和底栏几何。空白、分隔、相邻运行指标、被面板覆盖、不可见/非 lx 状态均不命中。不增加点击行为。
3. `src/app/tooltip.rs` 复用 `TOOLTIP_DELAY=400ms` 和现有 reveal 生命周期，增加能定位具体窗格的 `TooltipTarget::LxSessionCost(PaneId)`。`src/ui/tooltip.rs:19–98` 共用 `targets`、层级和遮挡判断；悬停时从当前窗格的只读快照格式化。切换绑定、移出、打开模态、尺寸变化导致锚点消失即隐藏；金额位数变化重新定位，不在渲染时修改状态。
4. `src/ui/text/tooltip.rs:21` 的旧 `tooltip_hint` 返回静态字符串。动态多行费用在独立目标分支生成，复用既有绘制样式和清底方式；保留其他目标的静态路径。优先在金额正上方贴右边缘，在可用区域夹取，窄屏先简化列名、再逐行折叠成 `Main $29.11 (393/393)` 等；放不下完整必要信息则隐藏，不截断成错误金额。不能改变输入框、历史区高度或影响鼠标点击。
5. 组内有请求但全未知显示 `Unpriced`；部分有价时显示已知金额和 `n/m priced`；有明确零价时可在 tooltip 显示 `$0.00`，没有请求显示 `No requests`。全局和分组金额一次取自同一快照。卡片里的三组不再叠加一个“其他”兜底，避免口径扩张。
6. 同步修订 `docs/standards/tui-design-requirements.md:157` 的费用与 hover 规则。UI 只读，IO 和事件接收不下沉渲染；不加依赖、动画或全局 toast。交互外观由用户在审核实施后运行 `cargo run` 确认。

## 7. 评审重点、风险与回退

| 风险 | 合并前必须证明 | 回退边界 |
| --- | --- | --- |
| 模式提示引发权限变化 | 有效参数行为不变，策略拒绝仍先于执行 | 仅回退提示与分类，保留运行时拒绝 |
| Shell 新旧报告不兼容 | 旧 JSON 可读，非零、取消、未知退出互不混淆，后台只投一次 | 回退汇报投影；不修历史行、不重跑命令 |
| 重读误停或孤立工具调用 | 正常分页、跨版本、只读角色不误停；暂停前批次完整结算；可继续 | 独立移除新增重读窗口，保留既有精确循环与预算保护 |
| 费用重复、跨会话或迟到 | 同根多窗格一致，异根隔离，零/空/取消/重连可对账，UI 不轮询 | daemon 与客户端协议成对回退；账本及数据库版本不变 |
| tooltip 遮挡或错位 | 精准边界、避让模态、宽度变化、极小窗格和动态更新均有覆盖 | 可独立回退 tooltip 目标，保留金额与后台同步 |

详细测试顺序、验收数据和交付门槛见 [task.md](task.md)。本设计没有修改目标会话、执行历史项目测试或验证真实交互外观。

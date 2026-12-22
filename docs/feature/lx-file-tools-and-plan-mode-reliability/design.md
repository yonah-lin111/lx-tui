# `lx` 文件读写工具可靠性与 Plan 模式能力/配置升级技术设计文档

> **状态**：已完成实现与三轮审查修复（详见 `verification.md` 与 `review.md`）
> **归属目录**：`docs/feature/lx-file-tools-and-plan-mode-reliability/`
> **分析来源**：本地开发库会话 `sess-18f34af2e1a0dd88-b`（`deepseek-v4.1-flash` + `gemini-4-neon`，工作区 `.worktrees/lx-ask-async`）全链路取证 + 2026 主流编码 Agent（Claude Code / OpenAI Codex / OpenCode）调研 + 7 轮 Grill 确认决策
> **遵循规范**：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/html-assets.md`

---

## 1. 背景与会话 `sess-18f34af2e1a0dd88-b` 取证分析

### 1.1 会话总体画像

| 维度 | 实测数据 |
|---|---|
| 会话 ID | `sess-18f34af2e1a0dd88-b`（位于 `~/.lx-t-dev/db/lx.db`） |
| 主模型轨迹 | `m01`–`m21`：`opencode-go / deepseek-v4.1-flash`；`m23` 切换为 `google / gemini-4-neon` |
| 工作模式切换 | `m00`–`m05.p04` 全程处于 `Build`；`m05.p05`（seq 6）切入 `Plan`；`m05.p07` 调 `request_build`；`m09`（seq 8）审批切回 `Build` |
| 关键工具统计 | `read`: 350 成功 / **6 失败**；`edit`: 201 成功 / **35 失败（14.8%）**；`write`: 5 成功 / 0 失败；`exec_command`: 115 成功 / 1 失败；`search`: 156 成功 / 1 失败；MCP 工具：11 成功 / 0 失败 |
| 子代理统计 | 5 个只读 `explorer`（Turing/Curie/Euler/Noether/Gauss），全部成功、无工具失败 |

### 1.2 四大核心问题与代码根因

#### 问题 1：写工具每次只改几行、同文件反复零碎调用（多厂商模型输出格式适配不足）

- **会话实证**：
  - `deepseek-v4.1-flash` 按 `src/chat/tools/schema.rs:191` 的 `uses_patch_edit_surface()` 路由规则（仅对 OpenAI `gpt-5`/`codex` 暴露 `apply_patch`），被分配到单点替换 `edit(path, old_string, new_string)`。
  - 237 次 `edit` 参数中，`old_string` 中位数仅 **4 行**（63% ≤ 5 行，78% ≤ 10 行）；出现 **33 次对同一文件连续 3–8 次单点 `edit`**（如 `ask.rs` 连续 8 次、`schema.rs` 连续 6 次、`render.rs` 连续 5 次）。
- **代码根因**：
  1. `edit` 工具 schema（`src/chat/tools/schema.rs:750-778`）只接受单个 `(old_string, new_string)`，不支持同文件批量替换；
  2. `src/chat/prompt.rs:81`（`Prefer a minimal exact edit / apply_patch change over full write`）与 `src/chat/agent/prompts.rs:264`（`Prefer the smallest exact edit / apply_patch`）过度诱导非 Codex 模型拆成 2–4 行碎片调用；
  3. 跨模型路由 `uses_patch_edit_surface()` 未覆盖 OpenAI 后续主版本（如 `gpt-6*` / `o3`/`o4` 不走但 `gpt-5*`/`gpt-6*`/`codex` 走）。
- **2026 主流 Agent 参照**：
  - **OpenAI Codex**：原生训练于 V4A patch 语法，统一用 `apply_patch`（`*** Begin Patch ... *** End Patch`）一次提交多文件多 hunk；
  - **Claude Code**：2.0 移除 `MultiEdit` 后仅留单点 `Edit` + `Write`，实测产生严重退化（`anthropics/claude-code#102742`：30 天 2254 次 `Edit` 全为孤立调用，426 次同文件连续修改多消耗 876 个回合），印证“按厂商路由 + 为 `edit` 提供同文件原子批量 `edits[]`”是兼顾 OpenAI 与 Claude/Gemini/DeepSeek 等厂商的最优解。

#### 问题 2：写工具高频报错（本会话 35/236 次失败，全库多类历史失败）

会话 35 次 `edit` 失败精确归因：

| 失败类型 | 本会话次数 | 全库次数 | 根因定位 |
|---|---:|---:|---|
| `new_string is identical to old_string` | 18 | 18 | 长回合（`m13` 506 次工具调用）中模型重复发出已生效或漏改的编辑；单处空操作应保持明确报错，但批量编辑时单个空项会拖垮整批 |
| `old_string not found` | 9 | 11 | `edit/replace.rs` 仅 3 级匹配（无块级缩进容错），且失配诊断未提示“误带 `read` 行号前缀”或“`new_string` 已存在于文件中”；另 `apply_patch` 缺 Codex 的末尾多余空行重试 |
| `failed to persist file snapshot: stale read` | **4** | **5** | **严重代码契约脑裂 Bug**：`replace.rs:142`（`require_read_version_if_tracked`）、`edit.rs:527`、`write.rs:111`（`require_write_eligibility`）对未读/已知/空文件刻意返回 `Ok(None)` 放行，但 `src/db/chat/rewind.rs:416-420` 事务内硬拦截 `!matches!(op, "create" \| "move_dst") && expected_version.is_none()` → 返回 `DbError::StaleRead`！典型复现：`m10.p10` `change_directory` 进新 worktree 后，`m10.p48` 编辑 `docs/standards/tui-design-requirements.md`（未在新 worktree 重读）被事务层神秘拒写 |
| `old_string matches N places` | 4 | 4 | 锚点过短导致重复命中（已有行号预览，结合批量 `edits[]` 与缩进容错后显著减少碎片编辑引发的级联失配） |

#### 问题 3：读工具高频报错与实现缺陷（本会话 6 次失败，全库 76 次失败）

全库 `read` 失败分布：**41 次 `does not exist`**、**33 次 `offset out of range`**、1 次 OS `No such file`、1 次非多模态模型读图。结合源码 `src/chat/tools/read.rs` 核查，暴露出 6 处具体缺陷：

1. **越界硬报错且语义不一致**（`read.rs:212, 230, 369, 387`）：`offset > total_lines` 返回 `ToolExecutionResult::Failed`（`OffsetOutOfRange`），导致模型触发无效纠错循环；目录越界也误报 `"file has N lines"`；且文本文件在越界报错前已提前向 `ReadRegistry` 写入版本 token。对比最新 **Claude Code**：`offset` 越界不作为工具失败，而是返回带总行数的正常提示。
2. **`offset == 0` 硬报错**（`read.rs:55` + `args.rs:111`）：不少模型习惯 0-based `offset: 0`；直接归一化为 `1`（并严格保持 1-based 输出行号，规避 `anthropics/claude-code#112298` 的 0 基编号 bug）可避免无谓失败。
3. **`not_found` 无相近路径提示**（`read.rs:60-63`）：如 `m27.p005` 猜读 `src/daemon/server/mod.rs`（实际是 `src/daemon/server.rs`）、`m27.p019` 猜读 `src/ui/main_content/lx/ask/draw.rs`（实际是 `render.rs`），目前只回裸错 `does not exist`。对比 **OpenCode**：返回父目录近邻文件建议（`Did you mean: ...`）。
4. **超 16 MiB 文件切片自相矛盾 Bug**（`read.rs:181-192`）：超 16 MiB 直接拒读，但报错文案却写 `"use offset/limit on a smaller range"`——模型照做传了 `offset`/`limit` 仍然被 `len > caps.file_bytes` 拦死！
5. **文本文件单次 `read` 重复读盘 3 次**（`read.rs:193-201`）：先 `std::fs::read`，再 `read_raw(target, true)`，再 `read_raw(target, false)`。
6. **目录列表把“指向目录的符号链接”误标 `[file]`**（`read.rs:362`）：`entry.file_type()` 不跟随符号链接。

#### 问题 4：Plan 模式进入时机过晚 + 能力短板 + 缺少可视化配置入口

- **会话实证**：用户在 `m00` 明确要求“先 grill me 确认边界、在 `docs/feature/` 新建目录写 `design.md` 与 `task.md`、审核确认后才能执行”。然而模型在 `m01`–`m05.p04` 全程停留在 `Build` 模式完成了 79 次工具调用（含 25+ 次 `exec_command` 只读查询、`codegraph`/`codebase-memory-mcp` 检索、3 路 `explorer`、`ask`、以及 `write` 写完两份文档），直到 `m05.p05` 提交审批前一秒才调用 `enter_plan` 只为了解锁 `request_build`！
- **三重根因**：
  1. **提示词顺序误导**：`src/chat/prompt.rs:80` 把 `enter_plan(bound_docs=...)` 与 `Verify requested documents were written, submit via request_build` 写在同一句，未强制要求“第 1 个工具调用立刻 `enter_plan`（可先不带 `bound_docs`）→ Plan 内完成全部探索 → 定名后二次 `enter_plan(bound_docs)` 绑定写入 → `request_build`”。
  2. **Plan 模式工具能力有真实缺口**：
     - Plan **已支持** `codegraph` / `codebase-memory-mcp` 只读图工具 / `context7` / `readOnlyHint=true` MCP，但 `mcp_policy.rs:16` 硬禁了 `index_repository`（导致未索引仓库/新 worktree 无法按规则在 Plan 下初始化索引），且无法对未标 `readOnlyHint` 的第三方 MCP 工具做人工放行；
     - `exec_command` 在 Plan 下完全隐藏，替代品 `inspect_command` 仅支持 `rg` / `git (status|diff|log)` / `wc`，导致 `ls`/`stat`/`file`/`diff`/`find`/`git show`/`git branch`/`git worktree list` 等常规只读探索命令全部不可用；
     - `render_plan_mode_context` 未把当前实际可用的 MCP 工具与 `inspect_command` 程序清单透出给模型，模型误以为进入 Plan 会丧失探索工具。
  3. **缺少 Web 控制台配置入口**：用户无法在 `assets/web.html` 的 Settings 页直观查看与配置 Plan 模式开放的内置工具、`inspect_command` 程序白名单及 MCP Server/Tool 级权限覆写。

---

## 2. 已确认的 7 项架构决策（Grill 收口）

| # | 决策主题 | 已确认方案 | 核心不变量 |
|---|---|---|---|
| D1 | 多厂商写工具粒度 | 保持按厂商路由（OpenAI `gpt-5*`/`gpt-6*`/`codex` → `apply_patch`；其余 → `edit`）；扩展 `edit` 支持同文件原子批量 `edits[]`（兼容顶层 `old_string`/`new_string`）；修正提示词消除过度碎片化偏置 | 不膨胀工具面数量；同文件批量编辑全成功或零写入 |
| D2 | `stale read` 脑裂修复与外部变更分级 | 锁内对通过准入的未读/已知文件用真实 `before_image` 计算 CAS token 传给 `prepare_mutations()`；已读文件被外部修改时：`write` 仍硬拒 `StaleRead`，`edit`/`apply_patch` 若上下文唯一匹配则放行并附带外部变更警告 | DB rewind 快照 CAS 不变式零降级；`write` 绝不静默覆盖外部改动 |
| D3 | `edit` 匹配容错与空操作语义 | `edit` 升级 4 级唯一匹配（新增块级公共前导缩进容错 + 按目标缩进重排）；失配诊断新增“行号前缀检测”与“`new_string` 已存在检测”；`apply_patch` 补 Codex 末尾多余空行重试；空操作单点/全空硬报错、批量部分空项跳过并标注 | 仅唯一命中才替换，绝不做模糊编辑距离误改；无变更不谎报成功 |
| D4 | `read` 容错、路径建议与大文件切片 | `offset > total_lines` 降级为正常提示（带 `total_lines` + 文件 `file_version`，目录用 `entries` 措辞）；`offset == 0` 归一为 `1`（严格 1-based 输出）；`not_found` 附最多 5 条 `Did you mean` 建议；超 16 MiB 显式传 `offset`/`limit` 时改 `BufReader` 流式读取；修复 3 次读盘与目录软链误标 | 不静默改读未请求行范围；超 16 MiB 无分页参数仍拒整文件读入 |
| D5 | Plan 模式只读能力扩展 | 有条件放行 `codebase-memory-mcp:index_repository`（`persistence != true`）；扩展 `inspect_command` 支持只读 `git`（`show`/`rev-parse`/`ls-files`/`blame`/`branch` 只读/`worktree list`）与安全无 shell 查看程序（`ls`/`stat`/`file`/`diff`/`find` 禁写执行项）；上下文动态透出可用 MCP 与命令 | Plan 模式保持零仓库副作用与无 shell 注入面 |
| D6 | Web 控制台新增 `Plan Mode` 左侧 Tab | 在 `assets/web.html` Settings 侧栏新增独立 `Plan Mode` tab，持久化 `config/plan_mode.json` + `/api/plan-mode`：可配置可选内置工具、`inspect_command` 程序白名单与 MCP（Server 级 + Tool 级）三态覆写（`default` / `allow` / `deny`，优先级 `Deny > Allow > Default`）；硬锁 `exec_command`/`write_stdin`/`hybrid_agent`/非绑定写工具 | 遵守 `docs/standards/html-assets.md` 零构建、分离静态资源与脏状态保存条；不可误配退化为 Build |
| D7 | Plan 模式首步进入时机 | 重写 `LX_SYSTEM_PROMPT`（递增 `PROMPT_VERSION`）与 `enter_plan` 描述，强制要求需要评审/方案/设计文档确认时将 `enter_plan` 作为第 1 个工具调用（可先省略 `bound_docs`，定名后再二次调用绑定写入），并在 `render_plan_mode_context` 动态透出开放工具清单；不做用户文本关键词正则劫持 | 零 Build 态误杀；Plan 进入与审批完全走结构化工具契约 |

---

## 3. 模块一设计：写工具（`edit` 批量编辑 + `stale read` 修复 + 4 级匹配 + `apply_patch` 补齐）

### 3.1 多厂商模型编辑面路由（`src/chat/tools/schema.rs`）

更新 `uses_patch_edit_surface(provider, model_id)`：
- 保留 OpenAI 家族识别逻辑，新增识别 `gpt-6`（以及未来 `gpt-5*`/`gpt-6*`/`codex`）：

```rust
pub fn uses_patch_edit_surface(provider: Option<&str>, model_id: Option<&str>) -> bool {
    let Some(model) = model_id.map(str::trim).filter(|m| !m.is_empty()) else {
        return false;
    };
    let lower = model.to_ascii_lowercase();
    let is_openai_family = provider
        .map(str::to_ascii_lowercase)
        .is_some_and(|p| p.contains("openai") || p.contains("codex"))
        || lower.starts_with("gpt-")
        || lower.contains("/gpt-")
        || lower.contains("codex");
    if !is_openai_family {
        return false;
    }
    lower.contains("codex") || lower.contains("gpt-5") || lower.contains("gpt-6")
}
```

### 3.2 `edit` 工具 Schema 扩展：同文件原子批量替换（`src/chat/tools/schema.rs`）

在 `edit_replace_parameters()` 中保留顶层 `old_string` / `new_string` / `replace_all`（向后完全兼容），新增可选 `edits` 数组，降低 `required` 为 `["path"]`（运行时由 `edit/replace.rs` 严格校验二选一互斥）：

```json
{
  "type": "object",
  "properties": {
    "path": { "type": "string", "description": "Target file path; relative paths resolve against the current session working directory." },
    "old_string": { "type": "string", "description": "Exact text to find and replace (single-edit mode; omit when using `edits`). Preserve indentation and omit line-number prefixes such as `1: `." },
    "new_string": { "type": "string", "description": "Replacement text (single-edit mode; must differ from `old_string`)." },
    "replace_all": { "type": "boolean", "description": "Replace every occurrence of `old_string` when true (default false)." },
    "edits": {
      "type": "array",
      "minItems": 1,
      "maxItems": 64,
      "description": "Batch multiple sequential replacements in this single file atomically in one tool call (mutually exclusive with top-level `old_string`/`new_string`). Each item is applied in order onto the result of the previous item; if any item fails to match uniquely, zero changes are written.",
      "items": {
        "type": "object",
        "properties": {
          "old_string": { "type": "string" },
          "new_string": { "type": "string" },
          "replace_all": { "type": "boolean" }
        },
        "required": ["old_string", "new_string"],
        "additionalProperties": false
      }
    },
    "read_version": { "type": "string", "description": "Optional `file_version` token from `read`." }
  },
  "required": ["path"],
  "additionalProperties": false
}
```

**批量参数解析与执行契约**（`src/chat/tools/edit/replace.rs`）：
- `ALLOWED = ["path", "old_string", "new_string", "replace_all", "edits", "read_version"]`。
- 互斥校验：
  - 同时传了 `edits` 与顶层 `old_string`/`new_string`/`replace_all` → `InvalidArguments("specify either top-level old_string/new_string or edits[], not both")`；
  - 两者都未传 → `InvalidArguments("missing edit operation: provide old_string+new_string or edits[]")`；
  - `edits` 非数组、空数组或超过 `MAX_BATCH_EDITS = 64` → `InvalidArguments`；
  - 单条 item 内未知字段、`old_string` 为空、缺少 `new_string` → `InvalidArguments`（带 1-based `edits[#i]` 索引）。
- **原子顺序执行与部分空项跳过（对齐 Claude Code & Codex #37438）**：
  - 所有操作均在内存副本 `lf_working` 上顺序执行，全部校验通过后才构造 `PathMutation` 并一次性 `mutation::capture` 落盘；任一项失配/多命中立即返回 `PatchContextMismatch`（附 `edits[#i]` 编号与精准诊断），磁盘零写入。
  - 若单个操作中 `lf_old == lf_new`：
    - **单点模式**（共 1 项）：立即返回 `ToolErrorCode::NoChanges`（`"new_string is identical to old_string; no changes made"`）；
    - **批量模式**（`edits.len() >= 2`）：记录 `skipped_noop_indices.push(idx + 1)` 并跳过该项继续执行后续项；全部执行完毕后若最终文件内容与原文相同（全部为 no-op 或互相抵消），返回 `ToolErrorCode::NoChanges`；若有实质修改，正常落盘并在模型输出中附带说明（如 `Note: skipped no-op edit item(s): #3`）。

### 3.3 彻底修复 `stale read` 契约脑裂与外部变更分级放行

#### 根因回顾
```text
现状（脑裂）：
  replace.rs / edit.rs / write.rs
    ├─ 未读文件 (edit/apply_patch) 或 is_known/空文件 (write) ──> token = Ok(None)
    └─ PathMutation { expected_version: None }
         │
         ▼
  db/chat/rewind.rs:416
    └─ !matches!(op, "create" | "move_dst") && expected_version.is_none() ──> Err(DbError::StaleRead) !!
```

#### 修复方案（`src/chat/tools/read_version.rs` + `replace.rs` + `edit.rs` + `write.rs`）

1. **新增结构化判定结果 `EditVersionCheck`**（`src/chat/tools/read_version.rs`）：

```rust
/// `edit` / `apply_patch` 持锁期间的版本核验结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditVersionCheck {
    /// 始终为 `Some(actual_locked_token)`，供 `db.prepare_mutations` 做事务内 CAS 复核。
    pub expected_version: String,
    /// 若本会话曾读过该文件，但磁盘内容在读后发生了外部变更，为 `true`（供输出层附告警）。
    pub modified_externally: bool,
}

pub fn check_edit_version(
    registry: &ReadRegistry,
    canonical_key: &str,
    current: &RawImage,
) -> EditVersionCheck {
    let actual = version_token_of(current);
    let modified_externally = match registry.views_for(canonical_key) {
        Some((followed, entry)) => actual != followed && actual != entry,
        None => false,
    };
    EditVersionCheck {
        expected_version: actual,
        modified_externally,
    }
}
```

2. **三条写路径的统一分级策略**：
   - **`write`（全量覆盖）**（`src/chat/tools/write.rs`）：
     - 若文件已被 `ReadRegistry` 登记且磁盘 token 与 `followed`/`entry` 均不符 → **保持硬拒绝 `StaleRead`**（绝不静默覆盖外部改动）；
     - 若通过准入放行（0 字节空文件或 `is_known`）且 `token == None` → 在持文件锁内用 `before` 计算 `Some(version_token_of(&before))` 作为 `PathMutation.expected_version` 传给 `prepare_mutations()`；
     - 新建文件（`MutationOperation::Create`）维持 `expected_version: None`。
   - **`edit`（单点 & 批量）**（`src/chat/tools/edit/replace.rs`）：
     - 若模型显式传入了 `read_version` → 仍执行 `require_declared`（拒绝伪造 token）；
     - 调用 `check_edit_version(registry, &key, &before_image)`：
       - 若 `modified_externally == true` 且后续 `old_string` **匹配失败** → 优先返回 `ToolErrorCode::StaleRead`（`"file changed on disk since it was read and old_string no longer matches; read it again before editing"`），并附带 closest match；
       - 若 `modified_externally == true` 且所有 `old_string` **仍唯一清晰匹配** → 允许落盘（`expected_version: Some(check.expected_version)`，保证锁内与 rewind DB 快照字节完全一致），并在 `FileChange` 中记录 `external_change_warning: bool`，`output::format_for_model()` 输出显眼提示：
         `Warning: <path> was modified externally since your last read; the edit still matched unambiguously and was applied. Re-read the file if surrounding code matters.`
       - 若 `ctx.reads` 为 `None`（单测/无登记表）→ 同样以 `Some(version_token_of(&before_image))` 兜底。
   - **`apply_patch`（`src/chat/tools/edit.rs`）**：
     - `Update`：与 `edit` 同口径——锁内用 `check_edit_version` 取 `expected_version`；若外部修改且 hunk 匹配失败 → 报 `StaleRead`；若仍唯一匹配 → 落盘并标 `external_change_warning: true`。
     - `Delete`：破坏性操作与 `write` 同级别——已登记文件若外部修改过一律硬拒 `StaleRead`；未登记文件在持锁内填 `Some(version_token_of(&before_entry))` 传给 `prepare_mutations()`，不再因 `None` 触发误报。
     - `precheck_versions()`（`edit.rs:282-330`）：同步移除 `Update` 阶段因外部修改直接硬拦截的早退，改在锁内结合 hunk 是否仍匹配判定（`Delete` 仍保留早退硬拦截）。
   - **`src/db/chat/rewind.rs:416-431`**：**保持事务内 CAS 硬断言零改动**！因为现在所有非 `create`/`move_dst` 变更都必然携带持锁读出的真实 `before` token，既根治脑裂，又完全保留 rewind 的持久化不变量。

### 3.4 `edit` 4 级递进匹配与精准自救诊断

#### 第 4 级：块级公共前导缩进容错（`src/chat/tools/edit/replace.rs`）

在现有 3 级（`Exact` → `Unicode 1:1` → `trim_end + Unicode`）均返回空命中时，增加第 4 级 `find_indented_block_matches()`：
1. **前提**：仅在 `lf_old` 包含至少一行非空文本时尝试；按行切分，保留行边界与末尾换行标记。
2. **剥离公共前导缩进**：将每个非空行的前导空白（`\t` 按 4 空格等价宽度或统一剥离全部前导空白后的相对层级）计算最小公共前导空白前缀，或者更稳妥地按**相对缩进列差**匹配：
   - 定义每行 `(indent_cols, trimmed_norm)`，其中 `indent_cols` 把 `\t` 算 4 列、空格算 1 列，`trimmed_norm = normalize_unicode(line.trim())`；
   - 计算 `old` 中所有非空行的 `min_old_indent`；每个非空行的相对缩进为 `rel_old[k] = indent_cols(old[k]) - min_old_indent`；
   - 在文件的滑动窗口 `i..i+m` 中，计算窗口内所有非空行的 `min_file_indent`；要求每行同时满足：
     - 空行对空行；
     - 非空行 `trimmed_norm` 相等，且 `indent_cols(file[i+k]) - min_file_indent == rel_old[k]`（**严格保留块内相对缩进结构，绝不把嵌套层级拍平**）。
3. **安全唯一性门槛**：
   - 若命中数为 0 → 进入失败诊断；
   - 若命中数 > 1（即使 `replace_all == true` 也不在第 4 级盲目批量改，防止跨缩进层级误替换）→ 返回 `PatchContextMismatch` 并提示多处命中行号，要求模型提供更精确缩进；
   - **仅当命中数 == 1**：提取目标文件命中首非空行的前导缩进样式（检测目标文件该块是 `\t` 还是空格，以及 `delta_cols = min_file_indent - min_old_indent`），对 `lf_new` 的每个非空行按目标文件的实际基础缩进 + `lf_new` 内部相对缩进重排后写回！
4. **验证效果**：直接根治 Claude Code 社区 `#11447`/`#26996`/`#28831` 的 tab/空格混用与缩进差一档痛点，同时因为强约束“块内相对缩进一致 + 全局唯一命中”，对 Python/YAML/Rust 嵌套代码块零误伤。

#### 失配精准自救诊断（`src/chat/tools/edit/diagnostics.rs`）

在 `old_string not found` 错误消息构造时新增两类自动探测：
1. **行号前缀污染检测 `detect_line_number_prefix(old_string: &str)`**：
   - 检查 `old_string` 的非空行中是否有 ≥ 50%（且至少 1 行）匹配 `^\s*\d+(: |\t|→)`（`read` 输出格式 `123: code` 或 Claude/grep 风格 `123\tcode`）；
   - 若命中，附加明确指引：
     `Hint: old_string appears to include line-number prefixes (e.g. "12: ") from read output. Strip the line-number prefixes and pass only verbatim file text.`
2. **已生效检测 `detect_already_applied(lf_content: &str, lf_new: &str)`**：
   - 当 `old_string` 找不到、但 `lf_new` 非空（且至少含 1 个非空白字符）并在当前 `lf_content` 中**已经精确存在**（返回首个 1-based 行号）时，附加提示：
     `Hint: new_string is already present in <path> (around line <N>); this edit may already have been applied by an earlier call.`
   - 这直接解决长回合连续编辑中“模型忘记前一次 edit 已经生效而反复重试失败”的问题。

#### `apply_patch` 补齐 Codex 末尾多余空行重试（`src/chat/tools/edit/locate.rs`）

对齐 `openai/codex` `file_update.rs`：当 `block.old_lines` 匹配失败且 `block.old_lines.last().is_some_and(String::is_empty)` 时，自动剥离末尾单个空行（同时若 `new_lines` 末尾也为空行则同步剥离）重试 4 级定位一次，消除 EOF 末尾换行差异导致的 `PatchContextMismatch`。

### 3.5 模型可见输出与类型扩展（`src/chat/tools/types.rs`、`src/chat/tools/output.rs`）

- `FileChange` 增加 `pub external_change_warning: bool`（默认 `false`，`#[serde(default, skip_serializing_if = "std::ops::Not::not")]`）；
- `ToolExecutionResult::Edit` 增加 `pub skipped_noops: Vec<usize>`（1-based 跳过的批量无变更项序号，默认空）；
- `format_for_model()` 对 `Edit` 追加：
  - 若 `!skipped_noops.is_empty()`：输出 `Note: skipped no-op edit item(s): #3, #5\n`；
  - 对每个 `change.external_change_warning == true`：输出 `Warning: <path> was modified externally since your last read; the edit still matched unambiguously and was applied. Re-read if surrounding code matters.\n`。

---

## 4. 模块二设计：读工具（`read` 软越界 + 路径建议 + 流式大文件切片 + 卫生修复）

全部改动聚焦于 `src/chat/tools/read.rs`、`src/chat/tools/args.rs`、`src/chat/tools/types.rs`、`src/chat/tools/output.rs`、`src/chat/tools/schema.rs`。

### 4.1 `offset == 0` 归一化（1-based 严格保真）

- 在 `src/chat/tools/args.rs` 新增 `optional_non_negative_or_one`（或 `read.rs` 专用解析 `parse_read_offset(&args)`）：
  - `None` / `null` → `(1, false)`（默认从第 1 行起，非显式分页）
  - `Some(0)` → `(1, true)`（**宽容归一化为 1**，输出行号仍严格为 `1: ...`，绝不复现 Claude Code `#112298` 的 0 基编号 bug）
  - `Some(n >= 1)` → `(n, true)`
  - 负数 / 浮点 / 非整数 → 维持 `InvalidArguments`
  - 超 `usize::MAX` → 维持 `TooLarge`
- 同时记录 `explicit_slice: bool = raw_offset.is_some() || raw_limit.is_some()`，供大文件流式分支判断。

### 4.2 `offset > total_lines` 降级为正常提示（对齐 Claude Code）

- `ToolExecutionResult::Read` 增加 `pub offset_past_eof: Option<usize>`（当请求的 `offset > total_lines` 且非空文件、或空文件且 `offset > 1` 时设为 `Some(offset)`，否则 `None`）。
- **行为**：
  - **文本文件**：返回 `Ok(ToolExecutionResult::Read { content: String::new(), start_line: 0, end_line: 0, next_offset: None, truncated: false, total_lines, version, offset_past_eof: Some(offset), ... })`；
  - **目录**：同样返回 `Ok(ToolExecutionResult::Read { kind: ReadKind::Directory, content: String::new(), start_line: 0, end_line: 0, total_lines, version: None, offset_past_eof: Some(offset), ... })`；
  - **`output::format_for_model()` 渲染**：
    - 文件（`total_lines == 0`）：`Read <path> (empty file; requested offset <N> exceeds 0 lines)\nfile_version: <ver>\n`
    - 文件（`total_lines > 0`）：`Read <path>: requested offset <N> exceeds end of file (<M> total lines). Call read with offset <= <M> (or omit offset) to read from the file.\nfile_version: <ver> ...\n`
    - 目录：`Listed directory <path>: requested offset <N> exceeds directory size (<M> total entries). Call read with offset <= <M> (or omit offset).\n`
  - **UI 摘要**（`output::to_summary()` & `file_summary.rs`）：仍显示为成功态卡片（非红色 Failed），如 `<path> (offset 632 > 530 lines)` 或 `<path> (empty)`，不再在历史里刷红错。

### 4.3 `not_found` 近邻路径建议（借鉴 OpenCode）

新增 `suggest_similar_paths(ctx: &ToolContext, raw_path: &str, target: &Path) -> Vec<String>`（纯本地元数据查询，最多返回 5 条，受单目录最多扫描 512 项限制以防大目录卡顿）：

1. **行选择器误用检测**：若 `raw_path` 匹配 `<prefix>:<digits>` 或 `<prefix>:<digits>-<digits>`（复用 `looks_like_read_line_selector` 逻辑）且 `<prefix>` 对应的文件存在 → 首条提示直接给出 `<prefix>` 并说明 `"Use offset/limit parameters instead of :line suffix"`；
2. **Rust / 常见模块双形映射**：
   - 若请求 `<dir>/mod.rs` 且 `<dir>.rs` 存在 → 优先推荐 `<dir>.rs`（精准命中 `m27.p005` `src/daemon/server/mod.rs` → `src/daemon/server.rs`）；
   - 若请求 `<name>.rs` 且 `<name>/mod.rs` 存在 → 优先推荐 `<name>/mod.rs`；
   - 若请求 `<dir>/index.{ts,tsx,js}` 且 `<dir>.{ts,tsx,js}` 存在 → 推荐对应文件。
3. **父目录近邻匹配**：扫描 `target.parent()`（最多 512 条），按小写文件名子串包含 + 公共前缀 + Levenshtein 编辑距离（阈值 ≤ `max(2, len / 3)`）或同目录同类扩展名排序，取前 5 条（精准命中 `m27.p019` `src/ui/main_content/lx/ask/draw.rs` → 列出 `ask/` 下 `render.rs`、`tests.rs` 等同级文件）。
4. 拼入 `NotFound` 错误文案：`"{path} does not exist. Did you mean: a, b, c?"`（若父目录本身不存在则不强行猜测）。

### 4.4 修复超 16 MiB 大文件显式 `offset`/`limit` 切片读取

在 `read_file()`（`src/chat/tools/read.rs:181`）：
- **未传 `offset`/`limit` 且 `len > caps.file_bytes`（16 MiB）**：维持 `TooLarge` 报错（保护内存与上下文，提示使用 `offset`/`limit` 或 `search`）；
- **显式传了 `offset` 或 `limit` 且 `len > caps.file_bytes`**：进入新函数 `read_large_file_slice(target, offset, limit)`：
  1. 以 `std::io::BufReader::new(File::open(target)?)` 流式按行读取（使用 `read_until(b'\n', &mut buf)`，单行原始缓冲设硬上限 `MAX_STREAM_RAW_LINE_BYTES = 1 MiB` 防止无换行 100 MiB 压缩文件爆内存）；
  2. 首块 8 KiB 检测 NUL 字节（含 `\0` → `Binary`）与可选 UTF-8 BOM；每行剥离 `\r\n`/`\n` 并做 `std::str::from_utf8` 校验（非法 → `NotUtf8`）；
  3. 仅缓存 `offset..offset+limit` 区间且受 50 KiB `content_budget` 约束的行，达到 `limit` 或字节预算后停止继续缓存（再探测是否存在下一行以置 `next_offset = Some(end_line + 1)` 与 `truncated = true`；不扫描全文件，故 `total_lines` 设为 `0` 并置 `large_file_slice: true`，在 `format_for_model()` 中明确写 `Read <path> lines <start>-<end> (streaming slice of large file <size>; total line count omitted)`）；
  4. 大文件流式切片不计算全文件 `file_version`（`version: None`，避免读入 16+ MiB 到内存算哈希）。

### 4.5 消除重复读盘 3 次 & 修复目录软链分类

1. **单次读盘构造 `RawImage`**：
   - 在 `src/platform/raw_image.rs` 新增/复用 `read_raw_with_known_bytes(target, bytes, &meta)` 或仅在 `target` 为符号链接时额外调用一次 `read_raw(target, false)` 读取链接自身元数据，常规非软链文件直接用已读出的 `bytes` + 已取得的 `metadata` 构造 `followed` 与 `entry`（`entry == followed`），**常规文件读盘从 3 次降为 1 次**！
2. **目录软链准确分类**（`read.rs:362`）：
   ```rust
   let is_dir = match entry.file_type() {
       Ok(ft) if ft.is_dir() => true,
       Ok(ft) if ft.is_symlink() => std::fs::metadata(entry.path())
           .map(|m| m.is_dir())
           .unwrap_or(false),
       _ => false,
   };
   ```

---

## 5. 模块三设计：Plan 模式配置模型、工具能力扩展与进入时机修复

### 5.1 持久化配置模型：`src/config/plan_mode.rs`（`config/plan_mode.json`）

遵循 `src/config/web.rs`、`src/config/sandbox.rs` 与 `docs/standards/project-directory-structure.md` 依赖方向（`config` 仅依赖 `std`/`serde`/`serde_json`/`platform`）：

```rust
//! Plan 模式工具与 MCP 开放策略配置（`~/.lx-t[-dev]/config/plan_mode.json`）。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use serde::{Deserialize, Serialize};

/// 进程内文件读写锁（与 `ai_web_config_io_lock` 同模式）。
pub fn plan_mode_config_io_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Plan 模式内置必需工具（不可关闭，保证 Plan 基本运转与审批闭环）。
pub const PLAN_REQUIRED_BUILTIN_TOOLS: &[&str] = &[
    "read",
    "search",
    "enter_plan",
    "request_build",
];

/// Plan 模式可由用户开关的非写类内置工具（默认全开，除 `change_directory` 默认关闭）。
pub const PLAN_CONFIGURABLE_BUILTIN_TOOLS: &[(&str, bool)] = &[
    ("web_search", true),
    ("inspect_command", true),
    ("ask", true),
    ("curr_time", true),
    ("spawn_agent", true),      // 含伴随控制工具 interrupt_agent/close_agent/list_agents/cancel_agent_input；仅允许 explorer
    ("mcp_resources", true),    // list_resources / list_resource_templates / read_resource
    ("change_directory", false),// 允许在 Plan 阶段切到目标 worktree/子目录进行只读调研
];

/// Plan 模式硬禁止的高危/写代码工具（页面以只读锁定区展示，服务端与准入闸门双层强制拒绝）。
pub const PLAN_LOCKED_FORBIDDEN_TOOLS: &[&str] = &[
    "exec_command",
    "write_stdin",
    "update_plan",
    "hybrid_agent",
    "send_input",
    "resume_agent",
    // edit / write / apply_patch 仅对 bound_docs 放行，永不开放任意源码写入
];

/// `inspect_command` 支持的全部只读程序及其默认开放状态。
pub const INSPECT_PROGRAMS_CATALOG: &[(&str, bool)] = &[
    ("rg", true),
    ("git", true),
    ("wc", true),
    ("ls", true),
    ("stat", true),
    ("file", true),
    ("diff", true),
    ("find", true),
];

/// MCP 在 Plan 模式下的三态覆写策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanMcpRule {
    /// 跟随内置只读安全策略（readOnlyHint + 审计白名单 + index_repository 条件放行）
    #[default]
    Default,
    /// 在 Plan 模式强制放行（仍需遵守 MCP 自身启用状态；参数级安全核验如 Cypher 写保护仍生效）
    Allow,
    /// 在 Plan 模式强制禁止（最高优先级）
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanModeConfig {
    /// 启用的可选内置工具集合（规范化去重，只允许 `PLAN_CONFIGURABLE_BUILTIN_TOOLS` 中的项）。
    #[serde(default = "default_enabled_builtin_tools")]
    pub enabled_builtin_tools: BTreeSet<String>,
    /// `inspect_command` 允许的只读程序集合（仅限 `INSPECT_PROGRAMS_CATALOG` 子集）。
    #[serde(default = "default_inspect_programs")]
    pub inspect_programs: BTreeSet<String>,
    /// 按 MCP Server 名称的三态覆写（key = server name，Default 不序列化以保持文件干净）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mcp_server_rules: BTreeMap<String, PlanMcpRule>,
    /// 按 MCP 完整工具名（`mcp__<server>__<tool>` 或 `<server>:<raw_name>` 规范为 `server/raw_name`）的三态覆写。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mcp_tool_rules: BTreeMap<String, PlanMcpRule>,
}
```

**优先级与裁决规则**（`PlanModeConfig::is_mcp_tool_allowed_in_plan(entry, default_ro: bool) -> bool`）：
1. 工具级规则（`mcp_tool_rules.get(&format!("{}/{}", entry.server, entry.raw_name))`）：
   - `Deny` → 立即 `false`
   - `Allow` → 立即 `true`（仅当 `entry.destructive_hint == false` 或用户显式 `Allow`——因用户主动在工具级选 `Allow`，允许绕过 `readOnlyHint` 缺失与 `DENIED_READ_ONLY_TOOLS`，但**若用户只配了 Server 级 `Allow`，仍保护性地拒绝 `destructive_hint == true` 与硬写词根工具，除非单工具显式 `Allow`**！）
2. Server 级规则（`mcp_server_rules.get(&entry.server)`）：
   - `Deny` → `false`
   - `Allow` → 允许该 server 下所有非 `destructive_hint` 工具（解决第三方只读 MCP Server 未标 `readOnlyHint` 的痛点，一键全开整个只读 MCP Server！）
3. 默认策略（`Default`）→ 回落 `is_mcp_tool_read_only(entry)`。

**数据路径与热加载**：
- 默认路径：`~/.lx-t[-dev]/config/plan_mode.json`（文件缺失返回 `PlanModeConfig::default()`）；
- 校验规则：`normalize()` 移除 `PlanMcpRule::Default` 冗余项；`validate()` 拒绝未知内置工具名、未知 `inspect_programs`、空 server/tool key、拒绝任何试图把 `PLAN_LOCKED_FORBIDDEN_TOOLS` 写入 `enabled_builtin_tools` 的请求（返回 `ConfigError::Invalid` → HTTP 400）；
- 原子保存：`crate::platform::write_file_atomic` + `0600` 权限；
- 运行时热更新：`SettingsEvent::PlanModeConfigChanged(Box<PlanModeConfig>)` 投递回 `event/` 循环更新 `AppState.plan_mode_config`（并在 `event/config_reload/` 支持跨进程 `mtime+len` 增量重读），新 turn 及轮中 `enter_plan` 立即生效！

### 5.2 MCP 只读策略升级（`src/chat/tools/mcp_policy.rs`）

1. **有条件放行 `codebase-memory-mcp:index_repository`**：
   - 将 `"index_repository"` 从 `DENIED_READ_ONLY_TOOLS` 移出，加入 `AUDITED_READ_ONLY_PAIRS` 作为 `("codebase-memory-mcp", "index_repository")`；
   - 在 `is_read_only_mcp_arguments()` 新增针对 `codebase-memory-mcp:index_repository` 的参数核验：
     ```rust
     if server.eq_ignore_ascii_case("codebase-memory-mcp")
         && raw_name.eq_ignore_ascii_case("index_repository")
     {
         let Ok(val) = serde_json::from_str::<Value>(arguments_json) else {
             return Err("invalid JSON arguments for index_repository".to_string());
         };
         if val.get("persistence").and_then(Value::as_bool) == Some(true) {
             return Err(
                 "index_repository with persistence=true writes into the repository and is not permitted in read-only/Plan mode; omit persistence or set persistence=false".to_string()
             );
         }
     }
     ```
   - 效果：未索引仓库/新 worktree 进入 Plan 模式后，模型可直接初始化/刷新本地 `~/.codebase-memory/` 索引而绝不污染 git 工作树！
2. **新增 `is_mcp_tool_allowed_in_plan(tool: &McpToolEntry, policy: &PlanModeConfig) -> bool`**：统一供 `schema::filter_tools_for_work_mode`、`agent_loop::admission::check_tool_admission` 与 `render_plan_mode_context` 三处共用，保证声明面与执行面 100% 同源！

### 5.3 扩展 `inspect_command` 只读程序与 Git 子命令（`src/chat/tools/inspect_command.rs`）

1. **扩展 `InspectProgram` 枚举**：
   `Rg | Git | Wc | Ls | Stat | File | Diff | Find`
2. **新增安全正向参数校验器**（沿用现有无 shell `execve` + OS 只读沙箱 + 清理危险环境变量 + 路径逃逸/软链校验 + 15s 超时 + 64 KiB 截断）：
   - **`git` 扩展只读子命令**：
     - 既有：`status`、`diff`、`log`
     - 新增：
       - `show`（允许 `--stat`/`--numstat`/`--shortstat`/`--name-only`/`--name-status`/`--oneline`/`--no-patch`/`-s`/`--format`/`--pretty`/`-U`/`--unified`，自动注入 `--no-ext-diff --no-textconv`）
       - `rev-parse`（允许 `--abbrev-ref`/`--short`/`--show-toplevel`/`--git-dir`/`--git-common-dir`/`--is-inside-work-tree`/`--verify`，拒绝写选项）
       - `ls-files`（允许 `-c`/`--cached`/`-o`/`--others`/`-m`/`--modified`/`-d`/`--deleted`/`--exclude-standard`/`-s`/`--stage`/`-u`）
       - `blame`（允许 `-L`、`--porcelain`、`--line-porcelain`、`-n`、`-e`、`-s`、`-w`）
       - `branch`（**严格只读形态**：仅允许无位置修改参数的 `--list`/`-l`/`-a`/`--all`/`-r`/`--remotes`/`-v`/`-vv`/`--show-current`/`--contains`/`--merged`/`--no-merged`/`--format`，**硬拒绝** `-d`/`-D`/`-m`/`-M`/`-c`/`-C`/`-f`/`--delete`/`--move`/`--copy`/`--set-upstream-to` 或新建分支位置参数！）
       - `worktree`（**严格只读形态**：第 2 参数必须为 `"list"`，仅允许可选 `--porcelain`/`-v`；硬拒绝 `add`/`remove`/`prune`/`move`/`lock`/`unlock`/`repair`！）
   - **`ls`**：允许 `-l`/`-a`/`-A`/`-1`/`-h`/`-R`/`-d`/`-t`/`-S`/`-r`/`-F`/`--color=never` + 工作区内相对路径；
   - **`stat`**：允许 `-L`/`-c`/`-f`/`-x`/`-s` + 至少一个工作区内相对路径；
   - **`file`**：允许 `-b`/`--brief`/`-i`/`--mime`/`--mime-type`/`--mime-encoding`/`-L` + 至少一个工作区内相对路径；
   - **`diff`**：允许 `-u`/`-U`/`-r`/`-q`/`--brief`/`-w`/`-b`/`-B`/`-i`/`--stat` + 工作区内相对路径（硬拒绝任何输出写文件选项）；
   - **`find`**：允许 `-maxdepth`/`-mindepth`/`-type`/`-name`/`-iname`/`-path`/`-ipath`/`-size`/`-empty`/`-not`/`!`/`-o`/`-a`/`-print` + 工作区内相对路径；**硬黑名单并正向白名单双重禁止** `-exec`/`-execdir`/`-ok`/`-okdir`/`-delete`/`-fls`/`-fprint`/`-fprint0`/`-fprintf`。
3. **联动 `PlanModeConfig.inspect_programs`**：
   - `parse_inspect_args_with_allowed(raw, allowed_programs: Option<&BTreeSet<String>>)`：在 Plan 模式下，若 `program` 未在 `PlanModeConfig.inspect_programs` 中启用，返回清晰错误：`"Program '<prog>' is disabled in Plan mode settings; enable it in Settings -> Plan Mode or use built-in read/search tools."`；
   - `schema::inspect_command_parameters_for(allowed: Option<&BTreeSet<String>>)`：在 Plan 模式下，工具 JSON Schema 的 `program.enum` 动态收缩为当前已启用的程序集合！

### 5.4 声明面与准入面统一接入 `PlanModeConfig`

- **`src/chat/tools/schema.rs`**：
  - `filter_tools_for_work_mode(decls, mode, has_bound_docs, mcp, plan_config: &PlanModeConfig)`：
    - `read`/`search`/`enter_plan`/`request_build` 恒保留；
    - `web_search`/`inspect_command`/`ask`/`curr_time`/`change_directory` 按 `plan_config.is_builtin_enabled(name)` 决定；
    - `spawn_agent`/`interrupt_agent`/`close_agent`/`list_agents`/`cancel_agent_input` 按 `plan_config.is_builtin_enabled("spawn_agent")` 决定；
    - `list_resources`/`list_resource_templates`/`read_resource` 按 `plan_config.is_builtin_enabled("mcp_resources")` 决定；
    - `inspect_command` 的 schema 参数枚举同步收窄为 `plan_config.inspect_programs`；
    - `mcp__*` 按 `is_mcp_tool_allowed_in_plan(t, plan_config)` 决定；
    - `edit`/`write`/`apply_patch` 仍仅在 `has_bound_docs == true` 时保留；
    - `PLAN_LOCKED_FORBIDDEN_TOOLS` 永远过滤掉。
- **`src/chat/agent_loop/context.rs` & `admission.rs`**：
  - `ModelContext` 新增 `pub plan_mode_config: Arc<PlanModeConfig>`（由 `stream_start.rs` 从 `AppState.plan_mode_config` 注入，默认 `PlanModeConfig::default()`）；
  - `check_tool_admission()`：
    - Plan 模式下 `mcp__*` 校验改为 `is_mcp_tool_allowed_in_plan(entry, &context.plan_mode_config)` + `is_read_only_mcp_arguments()`；
    - Plan 模式下 `change_directory` 若 `plan_mode_config.is_builtin_enabled("change_directory")` 则放行（否则维持拒绝）；
    - Plan 模式下 `inspect_command` 校验其 `program` 在 `plan_mode_config.inspect_programs` 内；
    - `PLAN_LOCKED_FORBIDDEN_TOOLS` 永远硬拒绝；
    - `write`/`edit`/`apply_patch` 仍严格校对 `is_path_allowed_in_plan`（绝不开放源码写入）；
    - `spawn_agent` 仍仅允许 `AgentRole::Explorer`。
- **`src/chat/agent_loop/mod.rs:1090`（轮中 `enter_plan` 切入 Plan）**：
  - 传入 `&context.plan_mode_config` 调用 `filter_tools_for_work_mode` 和 `render_plan_mode_context`！

### 5.5 Plan 模式进入时机修复（提示词 + 工具描述 + 动态运行时能力透出）

1. **`src/chat/prompt.rs`（递增 `PROMPT_VERSION`: `"lx-26"` → `"lx-27"`）**：
   - 修改 `## Task execution` 第 2 条（第 80 行），拆清**进入时机**与**两阶段绑定**：
     ```text
     - Plan-first workflow: whenever the user asks to design, plan, write design/task docs, or review/approve before implementation, call `enter_plan` as your VERY FIRST tool call (alone in its own step) BEFORE reading files, running MCP/subagent exploration, asking clarifying questions, or writing plan documents. If document paths are not decided yet, omit `bound_docs` on the initial `enter_plan` call, complete all read-only exploration and `ask` clarification inside Plan mode (read-only MCP tools, `inspect_command`, and `explorer` subagents are available in Plan mode), then call `enter_plan(bound_docs=[...])` once you know the exact workspace-relative `.md`/`.txt` paths to unlock writing them. A scope answer is not approval. Verify requested documents were written, submit via `request_build` (never ask for plan approval in plain text or `ask`), and end the turn. Only host Build state permits implementation; background reports, checklists, and summaries never grant permission.
     ```
   - 同步修改 `## Task execution` 第 3 条（第 81 行）消除过度碎片化偏置：
     ```text
     - Read before you change anything (`edit`/`apply_patch`/`write` verify files; `search` has no version token). When making multiple edits to the same file with `edit`, batch them in a single call using `edits: [...]` rather than issuing many tiny sequential calls; use `write` for new files or large contiguous rewrites; never reformat unrelated code.
     ```
   - 严守 `docs/standards/code-writing-standards.md` 预算约束（系统提示 ≤ 12 KiB、首段 ≤ 2000 UTF-16 码元、不提第三方品牌名）。
2. **`src/chat/tools/schema.rs`（`enter_plan` 描述）**：
   - 明确写明：当用户要求先设计/评审再执行时，必须在探索或写文档**之前**首步调用 `enter_plan`；可先不传 `bound_docs` 立刻进入 Plan，探索完确定路径后再调用一次 `enter_plan(bound_docs=[...])` 绑定计划文档。
3. **`src/chat/work_mode.rs`（`render_plan_mode_context`）**：
   - 新增扩展函数 `render_plan_mode_context_with_tools(bound_docs, plan_config, mcp_snapshot)`（保留 `render_plan_mode_context(bound_docs)` 作为默认配置包装以兼容既有单测）：
   - 在 `<plan_mode>` 块内明确列出当前生效的：
     - 可用 `inspect_command` 程序列表（如 `rg, git, wc, ls, stat, file, diff, find`）；
     - 当前已连接且在 Plan 下开放的 MCP 工具名列表（最多展示 24 项 + 超出计数，或标明 `none currently connected`）；
     - 明确提醒 `codebase-memory-mcp:index_repository`（不带 `persistence: true`）在 Plan 下可直接用于初始化/刷新索引。

---

## 6. 模块四设计：Web 控制台新增 `Plan Mode` 左侧 Tab

严格遵守 `docs/standards/html-assets.md`（原生 HTML/CSS/JS、零构建、分文件 `include_str!` 注册、EN 默认 + `i18n_dict.js` 简体中文映射、Default/Glass 双主题兼容、全局统一 `createActionBar` 脏状态与批量保存）。

### 6.1 后端 API：`src/settings/service/plan_mode.rs`

挂载路由（`src/settings/service/handlers.rs`）：
- `GET /api/plan-mode` → 读取 `config/plan_mode.json`（缺失回默认）+ 汇总工具目录与当前可用 MCP Server/Tool 目录（复用 `hooks.rs` 中的项目可信度与 `global_manager().cached_snapshot` 安全发现逻辑，绝不泄露未信任仓库的 MCP 工具）：

```json
{
  "config": {
    "enabledBuiltinTools": ["ask", "curr_time", "inspect_command", "mcp_resources", "spawn_agent", "web_search"],
    "inspectPrograms": ["diff", "file", "find", "git", "ls", "rg", "stat", "wc"],
    "mcpServerRules": {},
    "mcpToolRules": {}
  },
  "catalog": {
    "requiredBuiltin": ["read", "search", "enter_plan", "request_build"],
    "configurableBuiltin": [
      { "name": "web_search", "defaultEnabled": true, "description": "Search the web during planning" },
      { "name": "inspect_command", "defaultEnabled": true, "description": "Run structured read-only commands without a shell" },
      { "name": "ask", "defaultEnabled": true, "description": "Ask clarifying questions during planning" },
      { "name": "curr_time", "defaultEnabled": true, "description": "Query current date and time" },
      { "name": "spawn_agent", "defaultEnabled": true, "description": "Spawn read-only explorer subagents" },
      { "name": "mcp_resources", "defaultEnabled": true, "description": "List and read MCP resources" },
      { "name": "change_directory", "defaultEnabled": false, "description": "Switch session cwd to inspect another worktree/directory" }
    ],
    "lockedForbidden": [
      { "name": "exec_command", "reason": "Arbitrary shell execution is always blocked in Plan mode" },
      { "name": "write_stdin", "reason": "Interactive shell input is always blocked in Plan mode" },
      { "name": "edit / write / apply_patch (non-plan files)", "reason": "Only explicitly bound .md/.txt plan documents may be edited in Plan mode" },
      { "name": "hybrid_agent", "reason": "External writable agent delegation is always blocked in Plan mode" },
      { "name": "update_plan / send_input / resume_agent", "reason": "Build execution controls are disabled in Plan mode" }
    ],
    "inspectPrograms": ["rg", "git", "wc", "ls", "stat", "file", "diff", "find"],
    "mcpServers": [
      {
        "name": "codebase-memory-mcp",
        "enabled": true,
        "tools": [
          { "rawName": "search_graph", "qualified": "mcp__codebase-memory-mcp__search_graph", "defaultAllowed": true, "readOnlyHint": false, "destructiveHint": false },
          { "rawName": "index_repository", "qualified": "mcp__codebase-memory-mcp__index_repository", "defaultAllowed": true, "readOnlyHint": false, "destructiveHint": false }
        ]
      }
    ]
  },
  "warning": null
}
```

- `PUT /api/plan-mode`（受 `state.config_write_lock()` + `plan_mode_config_io_lock()` + token + 同源校验保护）：
  - 解析请求体，执行 `normalize()` + `validate()`（非法项返回 400）；
  - 原子写入 `config/plan_mode.json`；
  - 广播 `SettingsEvent::PlanModeConfigChanged(Box::new(cfg.clone()))` 热更新 TUI/Daemon 运行时；
  - 返回最新 JSON。

### 6.2 前端页面结构与脚本（`assets/web.html` + `assets/settings_plan.js` + `assets/settings.js` + `assets/i18n_dict.js`）

1. **侧栏新增 Tab**（`assets/web.html` `nav.side` 中紧跟 `Sandbox` 之后）：
   ```html
   <button id="tab-sandbox" onclick="showTab('sandbox')" data-i18n>Sandbox</button>
   <button id="tab-plan" onclick="showTab('plan')" data-i18n>Plan Mode</button>
   ```
2. **主视图 `<section id="view-plan" class="view hidden">`**（英文原文 + `data-i18n*`，零内联 style/script）：
   - 顶部 `.view-head`：`<h2>Plan Mode</h2>` + `<div id="actions-plan" class="view-actions"></div>`（接入统一 `createActionBar('actions-plan', ...)`，支持脏点、Reset 与全局 Save）+ Toolbar（Reload + Reset Defaults + 状态行）。
   - **Fieldset 1 — Built-in Tools**：
     - 必需只读芯片区（`read`, `search`, `enter_plan`, `request_build`，禁用勾选项并标注 `Required`）；
     - 可配置勾选网格（`#plan-builtin-list`）：复选框 + 工具名 + 简短说明。
   - **Fieldset 2 — Read-only Inspect Commands (`inspect_command`)**：
     - 程序芯片勾选区（`#plan-inspect-programs`）：`rg`, `git`, `wc`, `ls`, `stat`, `file`, `diff`, `find`（当 `inspect_command` 未勾选时自动置灰提示）。
   - **Fieldset 3 — MCP Tools Policy in Plan Mode**：
     - 过滤搜索框（`#plan-mcp-filter`）+ 说明提示（`Priority: Tool Deny > Tool Allow > Server Deny > Server Allow > Default Read-only Policy`）；
     - 按 MCP Server 分组渲染卡片（`#plan-mcp-list`）：
       - 每个 Server 头部带名称 + Server 级三态分段按钮（`Default` / `Allow` / `Deny`）；
       - 展开/列出该 Server 已探测到的工具，每个工具显示 `rawName` + 默认态徽章（`RO` / `Blocked`）+ 工具级三态切换（`Default` / `Allow` / `Deny`）；
       - 支持手动添加“尚未连接/离线 Server 或 `server/tool` 自定义覆写规则”输入行（防止当前未启动的 MCP Server 无法提前配置）。
   - **Fieldset 4 — Always Blocked in Plan Mode (Safety Boundary)**：
     - 只读展示 `#plan-locked-list`（`exec_command`、`write_stdin`、非绑定 `edit`/`write`/`apply_patch`、`hybrid_agent` 等及锁定原因），确保用户清楚安全边界不可绕过。
3. **资源登记与加载顺序**：
   - `assets/web.html` 在 `settings_sandbox.js` 后引入 `<script src="/settings_plan.js"></script>`；
   - `src/settings/service/page.rs` 的 `asset()` 表新增 `"/settings_plan.js"`；
   - `assets/settings.js`：`TAB_KEYS` 加入 `'plan'`、`showTab('plan')` 懒加载 `loadPlanMode()`；
   - `assets/settings.css` 补充 `.plan-*` 最小布局样式（仅使用 CSS 变量，不写死颜色，不破坏 Glass 主题）；
   - `assets/i18n_dict.js` 补充 `Plan Mode` 视图全部英文键的简体中文翻译；
   - `docs/standards/html-assets.md` 同步登记 `settings_plan.js`；
   - `tests/web_assets.rs` 与 `src/settings/service/tests.rs` 自动校验脚本语法、加载顺序、静态 `getElementById` 与 `/api/plan-mode` 接口契约。

---

## 7. 关键风险与兼容性核查

| 风险点 | 缓解措施 |
|---|---|
| 外部测试/旧调用仍只传 `edit(path, old_string, new_string)` | `edits` 为可选字段，顶层 `old_string`/`new_string` 行为完全向后兼容，现有单测零破坏 |
| 外部测试/单测用无 `ReadRegistry` 构造 `ToolContext` | `replace.rs`/`edit.rs`/`write.rs` 在 `ctx.reads == None` 时同样按锁内 `before_image` 填充 `expected_version` |
| 第 4 级块缩进匹配误伤多处或破坏 Python/YAML 相对缩进 | 严格校验“块内相对缩进完全一致 + 文件中全局唯一命中”，>1 命中一律拒绝 |
| `read` 越界降级为 `Ok` 影响既有期望 `OffsetOutOfRange` 的旧单元测试 | 明确更新 `src/chat/tools/read/tests.rs` 与 `output/tests.rs` 契约断言，并在 `design.md`/`task.md` 记录变更 |
| `PROMPT_VERSION` 变更与提示词长度预算超限（12 KiB / 首段 2000 UTF-16） | 同步递增 `PROMPT_VERSION` 至 `lx-27`，精准更新 `src/chat/prompt/tests.rs` 并验证长度预算断言全绿 |
| `inspect_command` 扩展 `find`/`git branch`/`git worktree` 引入写/执行逃逸 | 全程正向白名单解析（`find` 禁用 `-exec`/`-delete`/`-ok`/`-fprint*`，`git branch` 仅允许只读查询旗标、`git worktree` 仅允许 `list`），叠加 OS 只读沙箱与路径逃逸校验 |
| `PlanModeConfig` 保存后未同步到当前打开的 TUI 会话或后台 Daemon | 同时接入 `SettingsEvent::PlanModeConfigChanged`（立即刷新 `AppState.plan_mode_config`）与 `event/config_reload` 磁盘热重读；Daemon 引擎每次开轮读取最新 `plan_mode.json` |
| `assets/web.html` 新 JS 出现全局符号重名或静态 DOM id 缺失 | 执行 `cargo test --test web_assets`（含 `node --check` 逐文件与拼接语法校验 + 静态 `getElementById` 校验） |

---

## 8. 验证策略

1. **单元测试（外部测试文件规范，严禁内联 `#[test]`）**：
   - `src/chat/tools/edit/tests.rs`：批量 `edits[]` 原子性/顺序依赖/部分空项跳过/全空报错；`stale read` 脑裂复现与修复（含真实 `db::Database::prepare_mutations` 联调）；外部修改后 `edit` 唯一匹配放行+警告 vs `write` 硬拒；第 4 级公共缩进唯一匹配（含 tab↔space 与相对缩进保真）与多命中拒绝；行号前缀检测与 `new_string` 已生效检测；`apply_patch` 末尾多余空行重试；
   - `src/chat/tools/read/tests.rs`：`offset > total_lines` 软提示（文件与目录）；`offset == 0` 归一 1-based；`not_found` 近邻建议与 `mod.rs`↔`.rs` 映射及 `:line` 检测；超阈值流式大文件 `offset`/`limit` 切片与整文件拒读；目录软链指向目录正确标 `[dir]`；
   - `src/chat/tools/inspect_command/tests.rs`：新增 `ls`/`stat`/`file`/`diff`/`find` 及 `git show`/`rev-parse`/`ls-files`/`blame`/`branch`/`worktree list` 正向放行与高危参数（`find -exec`/`-delete`、`git branch -D`、`git worktree add`、`..` 逃逸）拒绝测试；
   - `src/chat/tools/mcp_policy/tests.rs`：`index_repository` 无 `persistence` 放行、`persistence=true` 拒绝；`PlanModeConfig` 三态优先级（Tool Deny > Tool Allow > Server Deny > Server Allow > Default）；
   - `src/config/plan_mode/tests.rs`：默认值、序列化/反序列化、非法工具与硬禁工具拦截；
   - `src/settings/service/tests.rs`：`GET /api/plan-mode`、`PUT /api/plan-mode` 读写/校验/400/事件广播；
   - `src/chat/agent_loop/tests/` & `src/chat/tools/schema/tests.rs` & `src/chat/prompt/tests.rs`：Plan 模式工具声明与运行期准入与 `PlanModeConfig` 一致性、`PROMPT_VERSION` 与预算校验。
2. **集成与规范校验**：
   - `cargo test --test web_assets`
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - 受影响模块 `cargo test --lib ...` 与提交前全量 `cargo test`
   - TUI/Web 浏览器交互由用户运行 `cargo run` 验证。

---

## 9. 实机复盘演进修订记录（相对初版设计增量）

基于真实会话 `sess-18f38a0711e8ced0-0`、`sess-18f38f471734cc50-c7`、`sess-18f3932e4b738b10-0` 复盘及 Grill-Me 确认，以下 5 项决策在实现阶段演进并已同步落盘：

1. **`inspect_command` 升级为“OS 只读沙箱 + 危险旗标黑名单 + 放开可读绝对路径”**：保留无 shell 执行与强制 OS 只读沙箱（`writable_roots = []`、禁网），取消脆性旗标白名单改为仅拦截写/执行/配置覆写旗标（含捆绑短旗标识别）；路径范围与 `read`/`search`/`glob` 对齐允许任意可读绝对路径与 `cwd`；兼容 macOS BSD `find` 前置选项与默认 `"."`。
2. **新增一等内置只读工具 `glob(pattern, path?, limit?)`**：全模式常驻（归入 `PLAN_REQUIRED_BUILTIN_TOOLS` 与 `PARALLEL_SAFE_TOOL_NAMES`），尊重 `.gitignore`/`.ignore` 且始终排除 `.git`/`.jj`，仅返回常规文件/指向文件的软链，按 mtime 降序返回；TUI 独立渲染为 `■ Glob`（不显示 `:0: ` 伪行号），并完整接入 DB 重载与 `/resume` 已知路径。
3. **Plan 模式默认启用 `change_directory`**：`PLAN_CONFIGURABLE_BUILTIN_TOOLS` 中 `change_directory` 默认值由 `false` 改为 `true`（仍受用户审批弹窗保护），切目录时自动清空旧工作区的 `plan_bound_docs`，并在 `enter_plan` 外部路径报错中直接引导先调 `change_directory`。
4. **跨工具高频误报收口**：`exec_command` 在默认沙箱下静默忽略无害 `justification` 字段；`close_agent` 对无存活后代的已结束子代理幂等返回 `Closed`（且不再对已完成代理输出 `"It produced no report."`）。
5. **提示词版本递进至 `lx-28`**：`PROMPT_VERSION` 最终为 `"lx-28"`，引导优先使用 `glob` + `read` 替代 `inspect_command(find/ls)`；同时在 `assets/settings.css` 为 `#view-plan` 补齐 `overflow-y: auto` 滚动支持。

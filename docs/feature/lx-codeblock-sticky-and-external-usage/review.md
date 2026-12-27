# Code Review：`lx` 代码块粗边框与 3 行透明吸顶 + Web 多 Agent 用量统计

> 评审范围：`dev..HEAD`（分支 `feat/lx-codeblock-sticky-and-external-usage`，工作区 `.worktrees/lx-codeblock-sticky-and-external-usage`）
> 评审方式：3 路并行只读 `explorer` 分模块审查（Pillar A `lx` TUI / Pillar B 数据库与外部用量后端 / Web 前端与 Feature 文档）
> 日期：2026-12-27
> 状态：**全部 P0–P2 问题已修复并验证，已合并至 `dev`**

---

## P0（数据丢失 / 游标损坏，必须立即修复）

### P0-1：`opencode.rs` 水位线在完成态校验前推进且使用严格 `>`，会永久漏扫未完成消息
- **位置**：`src/usage_external/opencode.rs:178-193, 224-256`
- **关键点**：增量水位过滤逻辑
- **错误原因**：
  1. `scan_table_pair` 在校验 `completed`（`time.completed` / `compaction.status`）之前就将 `*max_watermark = row_updated` 推进；
  2. SQL 使用严格大于 `COALESCE(m.time_updated, 0) > since_watermark`。若某条进行中消息（`time_updated = 5000`）本次被跳过，而水位被推到 `5000` 或后续完成消息的 `6000`，则该消息完成时若 `time_updated <= max_watermark` 将被永久跳过。
- **修复方案**：
  - 记录本轮遇到的最小未完成消息时间戳 `min_incomplete: Option<i64>`，仅在消息通过 `completed` 校验后更新 `max_completed`；最终新水位取 `min_incomplete.map_or(max_completed, |inc| max_completed.min(inc.saturating_sub(1)))`；
  - 查询条件改为 `COALESCE(m.time_updated, 0) >= ?1`（使用绑定参数，且幂等 `ON CONFLICT(external_id)` 兜底同毫秒边界）。

### P0-2：`claude.rs` `seek` 失败回退到 0 时未重置 `last_complete_offset`
- **位置**：`src/usage_external/claude.rs:218-231`
- **关键点**：字节偏移增量续读游标维护
- **错误原因**：`if start_offset > 0 && file.seek(SeekFrom::Start(start_offset)).is_err()` 回退到文件头 `SeekFrom::Start(0)`，但随后 `last_complete_offset` 仍以旧 `start_offset` 初始化。最终写回游标的偏移量被虚增 `start_offset` 字节（超过实际 EOF），导致后续追加内容被永久跳过。
- **修复方案**：引入 `let mut effective_start = start_offset;`，在 `seek` 失败回退分支中置 `effective_start = 0;`，以 `effective_start` 初始化 `last_complete_offset`。

---

## P1（静默数据偏差 / 交互与界面缺陷，必须修复）

### P1-1：`claude.rs` 半截 JSON 行恰以 `}` 结尾时会提前推进字节游标并丢弃记录
- **位置**：`src/usage_external/claude.rs:240-244`
- **关键点**：无换行尾部行（流式写入中）的边界判断
- **错误原因**：`!line.ends_with('\n') && !line.trim().ends_with('}')` 将任何以嵌套对象 `}` 截断的半截行误判为完整行，推进 `last_complete_offset` 后 JSON 解析失败并永久跳过该行。
- **修复方案**：对无 `\n` 结尾的末行，仅当 `serde_json::from_str::<Value>(trimmed)` 解析成功时才推进 `last_complete_offset`，否则 `break` 留待下次续读。

### P1-2：`db/usage/mod.rs` 冲突更新无防回退保护，且 `created_at_ms == 0` 被改写为 `now_ms()`
- **位置**：`src/db/usage/mod.rs:793-826`
- **关键点**：外部记录幂等 Upsert 与时间戳归档口径
- **错误原因**：
  1. `ON CONFLICT(external_id) DO UPDATE` 无条件覆盖已有记录，若 Claude 流式增量后续出现更小 `output_tokens` 的乱序块会造成数据回退；
  2. 当外部日志缺少时间戳（`created_at_ms == 0`）时，写入逻辑强制改写为 `now_ms()`，将无日期历史记录错误归入「今天」，污染热力图与 Today 统计。
- **修复方案**：
  - 各扫描器在单条记录缺时间戳时回退到源文件 `mtime_ms`（仍为 0 则保留 0，绝不强行写为 `now_ms()`）；
  - `ON CONFLICT(external_id) DO UPDATE` 增加防回退条件 `WHERE usage_log.agent != 'claude_code' OR excluded.output_tokens >= usage_log.output_tokens`，且时间列保留 `CASE WHEN excluded.created_at_ms > 0 THEN excluded.created_at_ms ELSE usage_log.created_at_ms END`。

### P1-3：`opencode.rs` `seen_msg_ids.insert` 早于完成态校验，混合库中未完成 V2 会遮蔽已完成 V1
- **位置**：`src/usage_external/opencode.rs:227-256`
- **关键点**：V1/V2 混合库去重顺序
- **错误原因**：读到 V2 记录时立即将 `msg_id` 插入 `seen_msg_ids`，若该 V2 记录尚未完成被跳过，后续扫描 V1 时即使存在同 ID 已完成记录也会被误跳过。
- **修复方案**：先做 `seen_msg_ids.contains(&msg_id)` 快速跳过，待 JSON 解析、角色与 `completed` 校验全部通过后再 `seen_msg_ids.insert(msg_id)`。

### P1-4：`codex.rs` `TokenSnapshot::signature()` 遗漏 `cache_write_input`
- **位置**：`src/usage_external/codex.rs:81-89`
- **关键点**：重复 `total_token_usage` 快照签名去重
- **错误原因**：签名 5 元组缺少 `self.cache_write_input`，若两次快照仅 `cache_write_input` 不同会被误判为重复快照而丢弃。
- **修复方案**：将 `signature()` 扩展为包含 `self.cache_write_input` 的 6 元组。

### P1-5：`history_hit.rs` 点击代码块吸顶栏跳转时 `max_top` 使用了被压缩后的 `view.body.height`
- **位置**：`src/ui/main_content/lx/history_hit.rs:390-396`
- **关键点**：3 行代码块吸顶取消后的视口高度与最大滚动行计算
- **错误原因**：代码块吸顶激活时，`view.body.height = view.area.height - prompt_reserved - 3`。用它计算的 `max_top` 比跳转后（代码块吸顶消失）的真实 `max_top` 偏大 3 行，在历史底部附近跳转会写入过大的 `history_scroll`。
- **修复方案**：按跳转后视口高度 `post_jump_height = view.area.height.saturating_sub(u16::from(view.sticky.is_some()))` 计算 `max_top = view.total_rows.saturating_sub(usize::from(post_jump_height))`。

### P1-6：`assets/usage.js` & `assets/home.js` 的 `"Syncing external agents…"` 状态文案永不显示
- **位置**：`assets/usage.js:133, 238`、`assets/home.js:49, 418`
- **关键点**：后台同步态与普通加载态的状态栏区分
- **错误原因**：渲染完数据后调用 `setStatusIndicator('loading', t('Syncing external agents…'))` / `homeSetStatus('loading', ...)`，但函数首行 `if (kind === 'loading' && hasData) { return; }` 直接早退，导致同步中提示被吞掉。
- **修复方案**：新增显式 `'syncing'` 状态分支（带加载点但不被 `hasData` 早退），并在 `usageRefreshLanguage` / `homeRefreshLanguage` 中支持同步中文案即时重译。

### P1-7：`syncPollTimer` 切页未清理且切回 `#/usage` 后未补刷
- **位置**：`assets/web.js:876-899`、`assets/usage.js:4-28, 234-245`、`assets/home.js:8-18, 413-421`
- **关键点**：SPA 视图切换生命周期与定时器清理
- **错误原因**：
  1. `homeState` / `usageState` 未声明 `syncPollTimer: null`；`catch` 分支与 `web.js` 切出视图时未清理定时器；
  2. 用户停留他页期间后台同步完成后，切回 `#/usage` 仅跑 `initOnce('usage', ...)`，不会重拉数据，页面停留在旧快照。
- **修复方案**：在 `homeState`/`usageState` 初始化 `syncPollTimer: null`，导出 `stopHomeSyncPoll()` / `stopUsageSyncPoll()` 供 `web.js` `showView` 切换时清理，`catch` 分支同步清理；切回已初始化的 `usage` 视图时若上次处于 `syncing` 则自动调用 `loadUsageDashboard()`。

### P1-8：`.agent-badge` 类名与 Settings 页样式冲突
- **位置**：`assets/usage.css:573-591`、`assets/settings.css:471-473`、`assets/theme.css:602, 701`
- **关键点**：全局 CSS 命名空间隔离
- **错误原因**：Usage 日志表与 Settings Agents 页共用 `.agent-badge`，`theme.css` 对同一选择器重复定义。
- **修复方案**：Usage 侧统一改名为 `.usage-agent-badge`（同步更新 `assets/usage.js`、`assets/usage.css`、`assets/theme.css`）。

---

## P2（健壮性、体验细节与文档同步）

### P2-1：`antigravity.rs` 伴生原生库 `busy_timeout(0)` 且未纳入游标变更判定
- **位置**：`src/usage_external/antigravity.rs:89-98, 329`
- **错误原因**：原生库瞬时被占用时 `busy_timeout(0)` 直接放弃模型恢复，且游标只看 `transcript_full.jsonl`，后续无法自动重试。
- **修复方案**：将只读打开 `busy_timeout` 调整为 `200ms`，并将伴生 `conversations/<id>.db` 的 `(mtime_ms, file_size)` 合并计入游标判定。

### P2-2：`opencode.rs` 水位过滤使用 `format!` 字符串拼接而非 SQL 绑定参数
- **位置**：`src/usage_external/opencode.rs:178-193`
- **修复方案**：改为 `rusqlite::params![since_watermark]` 绑定参数（与 P0-1 的 `>= ?1` 一并修复）。

### P2-3：`usage_external/mod.rs` 同步进行中丢弃 `force = true` 且 `Database::open` 失败未更新冷却时间
- **位置**：`src/usage_external/mod.rs:126-153`
- **错误原因**：手动 Refresh 在后台扫描进行中时被静默丢弃；DB 打开失败时未记录 `LAST_SYNC` 可能在每次请求都重起线程。
- **修复方案**：新增 `RESYNC_REQUESTED: AtomicBool`，若 `force && SYNC_IN_PROGRESS` 则置位，当前扫描完成后自动补跑一轮；无论 `Database::open` 成功与否均更新 `LAST_SYNC`。

### P2-4：`assets/usage.css` 未定义 `--surface-2`、`.agent-group` 窄屏横向溢出与 `Agent Stats` 选中态缺失
- **位置**：`assets/usage.css:199-204, 593`、`assets/usage.js:787-814`
- **修复方案**：`var(--surface-2, ...)` 改为 `var(--hover)`；`.agent-group` 增加 `max-width: 100%; overflow-x: auto;`；`renderAgentsTable` 高亮当前选中 Agent 行并支持再次点击切回 `All`。

### P2-5：Feature 文档（`design.md` / `task.md`）与最新实现存在漂移
- **位置**：`docs/feature/lx-codeblock-sticky-and-external-usage/{design.md,task.md}`
- **漂移内容**：文档仍记载旧版细框 `┌─┐`/`├─┤`、1 行带底色代码块吸顶、以及同步 HTTP 扫盘；已随本次修复一并更新至粗外框+细内分割线、3 行透明无底色吸顶、仅 `PartKind::Text` 守卫、非阻塞并行后台同步与字节偏移/水位增量游标。

---

## 已核实合规项

- 生产代码零 `unwrap()` / `expect()`，测试全部在外部 `tests.rs` 文件中。
- 4 个聊天视图（`MainChat` / `TaskAgents` / `TaskBtw` / `TaskExternal`）均已正确接入 `collect_code_block_ranges` 与 `render_sticky_overlay`，且 `PartKind::Reasoning` 与工具卡片绝不触发代码块吸顶。
- `backfill_usage_costs` 已严格限定 `AND agent = 'lx'`，`SCHEMA_V58` 幂等可重入。
- Web 前端零 `innerHTML`、零外部 URL、默认英文且具备 `i18n_dict.js` 映射。

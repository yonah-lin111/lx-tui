# lx 消息列表四视图置顶（用户消息 + 展开大折叠）与主流内置供应商计费体系：设计文档

> 状态：**已合并至 `dev` 分支**（2026-12-05，含 Phase 1–7 实施与 `review.md` P0–P3 审查修订）。
> 目标模块（注：实现顺序与 `task.md` Phase 1–7 对齐，此处按主题分为 Part 1–3）：
> - **Part 1（四视图统一置顶）**：`src/ui/main_content/lx/history/`、`src/ui/main_content/lx/history_hit.rs`、`src/ui/main_content/lx/selection.rs`、`src/ui/main_content/lx/task/`、`src/ui/main_content/lx.rs`、`src/app/state/lx/chat*`、`src/app/update/chat/`、`src/event/mouse/`；
> - **Part 2（内置供应商精简）**：`src/config/ai/presets_catalog.json`、`src/config/ai/presets.rs`、`src/config/ai/catalog_refresh.rs`、`src/config/ai/connect.rs`、`src/config/ai/oauth/`、`src/settings/service/models/connect.rs`；
> - **Part 3（对标 `opencode-v2` 计费体系与状态栏 `$n.mm`）**：`src/config/ai/pricing.rs`、`src/config/ai/presets.rs`、`src/config/ai/catalog_refresh.rs`、`src/chat/transport/`、`src/chat/usage_recorder.rs`、`src/db/usage/mod.rs`、`src/db/chat/usage_card.rs`、`src/app/state/lx/chat*`、`src/ui/main_content/lx/status.rs`、`src/ui/text/`、`assets/settings_models_card.js`、`assets/settings_connect.js`。
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/lx-message-block-display.md`、`docs/standards/html-assets.md`。
> 数据库变更：**无**（`usage_log` 已具备 `input_cost_usd` / `output_cost_usd` / `cache_read_cost_usd` / `cache_write_cost_usd` / `total_cost_usd` 五列，不修改 schema，不递增 `SCHEMA_VERSION`）。

---

## 1. 背景、问题诊断与已确认决策（Grill Me 收口）

### 1.1 现状痛点与源码核实结论

1. **展开大折叠滚屏后丢失收起入口，且子视图缺少置顶上下文**：
   - 当前仅主聊天（`allow_sticky = true`）在 `src/ui/main_content/lx/history/sticky.rs` 实现了用户消息置顶；Subagent / BTW / External 详情页使用 `view_source_plain`（`allow_sticky = false`），无任何置顶行。
   - 展开工具大折叠（`ToolSummary`，`« Ran N shell commands ...`）后，展开体可能长达数十上百行；向下滚动阅读时原 `« ...` 摘要头被卷出视口顶部，用户必须滚回顶部才能点击收起。
   - `HistorySnapshot::summary_expanded_ranges` 当前仅为 `Vec<(usize, usize)>`，只记录 `(body_start, body_end)`，未携带组头定位与渲染元数据，无法 O(log N) 派生置顶大折叠头。

2. **内置供应商目录过于臃肿（223 家）**：
   - `src/config/ai/presets_catalog.json` 直接导入了 223 家 `models.dev` 供应商，其中近 200 家是冷门聚合网关、地区重复项或无人使用的服务，导致 `/connect` 与 Web Quick Connect 搜索信噪比极低；同时 `oauth/` 与 `presets.rs` 中残留多条仅为冷门厂商编写的特殊分支。

3. **内置供应商计费链路存在四处断层（对照 `/Users/yonah/projects/agent/opencode-v2`）**：
   - **断层 1（内嵌目录零单价）**：`presets_catalog.json` 仅含 `["d","i","l","m","n","t","v"]`，`presets.rs:542` 构造 `ModelConfig` 时硬编码 `pricing: None`，离线或首次启动的内置供应商全部无单价。
   - **断层 2（v2 云端单价解析失效）**：`catalog_refresh.rs:23` 主拉取源是 `models.opencode.ai/experimental/v2.0/api.json`，但 `parse_pricing`（`catalog_refresh.rs:168`）仅调用 `ModelPricing::from_json_value` 匹配 v1 扁平字段，**v2 嵌套 `cost.text.{input,output,cache}` 全部解析为 `None` 被静默丢弃**。
   - **断层 3（缺少分档与实报费用优先）**：`opencode-v2/packages/core/src/session/usage.ts` 支持 `>200k` 等长上下文分档单价（`tier: { type: "context", size }`）以及服务端实报费用优先（OpenRouter / OpenCode Zen `usage.cost`、GitHub Copilot `copilot_usage.total_nano_aiu / 1e11`，含实报 `0` 权威覆盖）；`lx-tui` 当前两项皆无。
   - **断层 4（缺少订阅/本地/免费零计费护栏）**：`resolve_model_pricing`（`pricing.rs:90-127`）在当前供应商未配价格时会跨供应商兜底到 `PRIMARY_PRICING_PROVIDERS`，导致 OpenAI ChatGPT OAuth、本地 `lmstudio` 或显式免费模型被误套用付费 API 单价。
   - **展示缺口**：`lx` 输入框下一行的底部状态行（`src/ui/main_content/lx/status.rs`）最右侧尚未展示当前会话累计费用 `$n.mm`。

### 1.2 已确认的产品与技术边界（Q1–Q8）

| # | 决策项 | 已确认结论 |
| --- | --- | --- |
| Q1 | 点击置顶大折叠头的动作 | **直接收起**该大折叠组，并将视口精准定位回折叠后的 `» ...` 摘要行（不回弹到整条消息顶部）。 |
| Q2 | 置顶大折叠头的显示形态 | **强制单行**（超宽尾部补 `…` 省略，且优先保留 `· N failed` / `· N interrupted` / `· N cancelled` 异常后缀）+ **透明底色**（与流内 `« ...` 组头一致，自然分隔上方 `Indexed 236` 用户消息底色与下方 `Indexed 235` 展开体底色）。 |
| Q3 | 置顶适用视图范围 | **主聊天、Subagent 详情页、BTW 面板、External 详情页四处全部统一启用「用户消息置顶 + 展开大折叠置顶」**；无用户消息置顶时，置顶大折叠头自动占据第 0 行。 |
| Q4 | 内置供应商保留白名单 | **30 家实用主流档**（国际原厂 5 + 聚合与平台 8 + 国内原厂与常用 Coding Plan 16 + 本地 1，清单见 §3.1）。 |
| Q5 | 移除非主流厂商的存量兼容与清理 | `config/connect.json` 中指向已移除预设的旧记录加载时**优雅跳过并打 `tracing::warn`**（不崩溃、不篡改磁盘原文件）；云端目录同步 `catalog_refresh` 仅缓存 30 家白名单；**同步清理**已移除厂商的专用 OAuth/URL 模板死代码及旧测试。 |
| Q6 | 内置供应商计费规则完整度 | **完整对齐 `opencode-v2` 四层计费体系**：① 从 `opencode-v2/packages/core/src/models-dev/snapshot.txt` 同步 30 家内嵌单价（含分档）并修复 `catalog_refresh` v2/v1 解析；② 支持 `>200k` 等上下文分档计费；③ 传输层提取服务端实报 `usage.cost` / `copilot_usage.total_nano_aiu`（实报含 `0` 具权威性）；④ OpenAI ChatGPT OAuth / `lmstudio` / 显式 0 价免费模型强制 `$0`，严禁跨供应商串价。 |
| Q7 | 计费在 Web/TUI 的展示范围 | 复用 `/usage` 卡片、退出摘要、Web Home/Usage 看板（自动回填历史 `NULL` 费用）；Web Settings 模型卡展示只读分档 badge（如 `>200k tier`）；**额外在 TUI `lx` 输入框下一行最右侧（与模型名同行）显示当前会话累计费用**。 |
| Q8 | 状态栏右侧 `$n.mm` 口径与零值规则 | 统计口径 = **当前主会话 + 递归 Subagent + BTW 累计总费用**（对齐 `/usage` 卡片与 `opencode-v2` 根会话口径）；`cost <= 0` 隐藏，`0 < cost < 0.01` 显示 `<$0.01`，`>= 0.01` 显示 `$n.mm`（两位小数，`style::muted()`）；宽度不足时优先于上下文占用先隐藏，绝不挤掉模型名。 |

---

## 2. Part 1：四视图统一置顶（用户消息 + 展开大折叠）

### 2.1 数据模型演进

#### 2.1.1 升级 `ExpandedSummaryRange`（`src/ui/main_content/lx/history/snapshot.rs`）

将当前 `HistorySnapshot::summary_expanded_ranges: Vec<(usize, usize)>` 升级为结构化元数据，按 `body_start` 严格递增且互不重叠：

```rust
/// 一段已展开的工具折叠摘要组（大折叠）在快照中的完整行范围与渲染元数据。
///
/// 按 `body_start` 严格递增且互不重叠，供两处 O(log N) 查询共用：
/// 1. `render::tint_expanded_summary_rows` 对 `[body_start, body_end)` 铺 `Indexed 235` 底色；
/// 2. `history::view_source_inner` 判定顶行 `scroll` 是否落入展开体内部以派生置顶大折叠头。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExpandedSummaryRange {
    /// 所属消息在 `messages` 中的索引。
    pub(crate) message_index: usize,
    /// 所属消息稳定 ID（用于构造 `CardTarget::ToolSummary`）。
    pub(crate) message_id: String,
    /// 组内首个步骤下标（`message.steps[first_step..first_step + count]`）。
    pub(crate) first_step: usize,
    /// 组内首个可折叠工具下标（稳定锚点身份）。
    pub(crate) anchor_step: usize,
    /// 组内步骤数。
    pub(crate) count: usize,
    /// 组稳定锚点键（非空 `call_id` 或 `pos:<position>`）。
    pub(crate) anchor_call_id: String,
    /// 流内 `« ...` 摘要头在快照中的起始行（用于收起时精准锚定视口）。
    pub(crate) header_start: usize,
    /// 展开内容体起始行（紧接摘要头之后）。
    pub(crate) body_start: usize,
    /// 展开内容体结束行（不含）。
    pub(crate) body_end: usize,
}
```

在 `src/ui/main_content/lx/history/snapshot/steps.rs` 的 `Builder::steps` 中，构造完摘要头与 `emit_step_range` 后记录完整 `ExpandedSummaryRange`（要求 `body_end > body_start`）。同时 `render.rs::tint_expanded_summary_rows` 改为读取 `range.body_start..range.body_end`，行为与原先 100% 等价。

#### 2.1.2 双层置顶几何类型（`src/ui/main_content/lx/history/sticky.rs` & `history.rs`）

```rust
/// 置顶大折叠摘要头绘制与命中描述符（固定单行，位于置顶用户消息正下方或第 0 行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickySummaryRow {
    /// 屏幕矩形（高度恒为 1，整区宽度，绘制时扣除右侧滚动条列）。
    pub rect: Rect,
    /// 所属消息索引。
    pub message_index: usize,
    /// 所属消息 ID（点击收起用）。
    pub message_id: String,
    /// 组起始步骤下标。
    pub first_step: usize,
    /// 组锚点步骤下标。
    pub anchor_step: usize,
    /// 组步骤数。
    pub count: usize,
    /// 组稳定锚点键（点击收起用）。
    pub anchor_call_id: String,
    /// 流内原摘要头起始行（收起前将视口定位到该行，借 `same_anchor_source` 精准落回折叠行）。
    pub header_start: usize,
}

/// 置顶覆盖层集合（表现层：不进 Grid，blit 之后直写 Buffer，不参与选区与复制）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct StickyHeaders {
    pub(crate) prompt: Option<StickyRow>,
    pub(crate) summary: Option<StickySummaryRow>,
}
```

在 `HistoryView`（`src/ui/main_content/lx/history.rs`）中新增字段：

```rust
pub struct HistoryView {
    pub area: Rect,
    /// 内容区：让位 0 / 1 / 2 行后的可见滚动视口。
    pub body: Rect,
    pub scroll: usize,
    pub total_rows: usize,
    pub messages: std::sync::Arc<Vec<MessageRows>>,
    /// 要钉的用户消息索引（None = 不画置顶用户消息）。
    pub sticky: Option<usize>,
    /// 要钉的已展开大折叠元数据（None = 不画置顶大折叠头）。
    pub sticky_summary: Option<StickySummaryRow>,
    /// 本帧需写回状态的置顶抑制记忆（同时覆盖用户消息与大折叠两层）。
    pub suppressed: Option<crate::app::state::lx::chat::StickySuppression>,
}
```

> **设计关键点**：
> - `StickyRow`（用户消息）与 `StickySummaryRow`（展开大折叠）均从同一个 `HistoryView` 派生，**保证渲染、滚动条、滚轮钳制、选区几何 `content_geom`、命中测试五处共享唯一真相**。
> - 当 `sticky` 为 `Some` 且 `sticky_summary` 为 `Some`：`sticky` 在 `area.y`，`sticky_summary` 在 `area.y + 1`，`body` 从 `area.y + 2` 开始（高度 `area.height - 2`）。
> - 当 `sticky` 为 `None` 且 `sticky_summary` 为 `Some`（例如 Subagent/External 对话首条即为 assistant 工具调用，或用户消息全空白被跳过）：`sticky_summary` 自动占 `area.y`，`body` 从 `area.y + 1` 开始（高度 `area.height - 1`）。
> - 当仅 `sticky` 为 `Some`：`sticky` 在 `area.y`，`body` 从 `area.y + 1` 开始（与现行完全一致）。

### 2.2 触发判定与两趟防振荡算法

#### 2.2.1 高度与宽度阈值

- `MIN_WIDTH = 16`（保持不变）。
- **单层置顶最低高度**：`MIN_HEIGHT = 4`（至少留 3 行给 `body`）。
- **双层置顶最低高度**：`MIN_HEIGHT_DOUBLE = 5`（2 行置顶 + 至少留 3 行给 `body`）。当 `area.height == 4` 时，优先保留用户消息置顶（若有），或仅允许单层置顶，绝不把 `body.height` 压到 `< 3`。

#### 2.2.2 展开大折叠候选查找（O(log N)）

```rust
/// 查找 `scroll` 是否严格落在某个已展开大折叠的正文体 `[body_start, body_end)` 内。
///
/// - `scroll < body_start`（原 `« ...` 摘要头仍在视口内可见）：返回 `None`，避免同时出现两个 `« ...` 标题；
/// - `scroll >= body_end`（已滚出展开体）：返回 `None`。
pub(super) fn summary_at<'a>(
    ranges: &'a [ExpandedSummaryRange],
    scroll: usize,
) -> Option<&'a ExpandedSummaryRange> {
    let idx = ranges
        .partition_point(|range| range.body_start <= scroll)
        .checked_sub(1)?;
    let range = ranges.get(idx)?;
    (scroll < range.body_end).then_some(range)
}
```

#### 2.2.3 统一分层两趟重判与防振荡（`view_source_inner`）

核心问题：让位 `k` 行（`k ∈ {1, 2}`）后，`body.height = full_height - k`，在贴底或接近 `max_top` 时 `scroll_for(body.height)` 会下移最多 `k` 行，可能导致顶行越过 `body_end` 或跨入下一条用户消息，从而触发「让位 → 取消让位 → 再次让位」逐帧抖动。

解法（按顺序逐层试探，统一写入 `StickySuppression`）：

```rust
// 1. 准备基础 view（未让位）与当前 top 位置记忆键。
let top = sticky::message_at(&view.messages, view.scroll);
let position = top.map(|(message, row)| StickySuppression {
    viewport: area,
    message,
    row,
});

// 2. 阅读态且位置与已记忆的抑制位一致：本帧跳过两层置顶重判。
if !follow_bottom
    && source
        .chat
        .suppressed_prompt_header
        .is_some_and(|remembered| Some(remembered) == position)
{
    view.suppressed = source.chat.suppressed_prompt_header;
    return view;
}

// 3. 第一层：判定用户消息置顶（需要 full_height >= MIN_HEIGHT）。
let mut reserved: u16 = 0;
let mut chosen_prompt: Option<usize> = None;
if let Some(candidate) = sticky_candidate(source.messages, &view.messages, view.scroll) {
    let body_after_1 = Rect {
        y: area.y.saturating_add(1),
        height: full_height - 1,
        ..area
    };
    let scroll_1 = scroll_for(body_after_1.height);
    if sticky_candidate(source.messages, &view.messages, scroll_1).is_some() {
        reserved = 1;
        chosen_prompt = Some(candidate);
        view.body = body_after_1;
        view.scroll = scroll_1;
        view.sticky = Some(candidate);
    } else {
        // 让位 1 行即掉出当前消息：整帧抑制并维持 body == area。
        view.suppressed = position;
        return view;
    }
}

// 4. 第二层：判定展开大折叠置顶（基于当前已确定的 view.scroll 与剩余高度门槛）。
let can_add_summary = if reserved == 0 {
    full_height >= sticky::MIN_HEIGHT
} else {
    full_height >= sticky::MIN_HEIGHT_DOUBLE
};
if can_add_summary
    && let Some(first_summary) = sticky::summary_at(&snapshot.summary_expanded_ranges, view.scroll)
{
    let next_reserved = reserved + 1;
    let body_after_2 = Rect {
        y: area.y.saturating_add(next_reserved),
        height: full_height - next_reserved,
        ..area
    };
    let scroll_2 = scroll_for(body_after_2.height);
    // 重判：让位后用户消息（若有）仍有效，且顶行仍落在同一个展开大折叠内。
    let prompt_still_valid = chosen_prompt.is_none()
        || sticky_candidate(source.messages, &view.messages, scroll_2).is_some();
    let summary_still_valid = sticky::summary_at(&snapshot.summary_expanded_ranges, scroll_2)
        .is_some_and(|second| {
            second.message_index == first_summary.message_index
                && second.anchor_step == first_summary.anchor_step
        });
    if prompt_still_valid && summary_still_valid {
        let summary_y = area.y.saturating_add(reserved);
        view.body = body_after_2;
        view.scroll = scroll_2;
        view.sticky_summary = Some(StickySummaryRow::from_range(
            Rect::new(area.x, summary_y, area.width, 1),
            first_summary,
        ));
    } else if chosen_prompt.is_none() {
        // 仅单层大折叠让位失败时记录抑制，防止无用户消息视图在末尾抖动。
        view.suppressed = position;
    }
    // 注：若 chosen_prompt 为 Some 但第二层大折叠让位失败，保留第一层用户消息置顶、
    // 仅撤回第二层大折叠置顶（此时 view.scroll == scroll_1 已稳定，不会来回振荡）。
}
```

> **稳定性证明**：
> - 当 `chosen_prompt == Some` 且仅第二层让位撤销时，`view.body` 保持 `height = full_height - 1`、`view.scroll = scroll_1`，下一帧输入完全不变，直接得出相同结果，零抖动！
> - 当 `scroll` 离开第一个展开大折叠（进入 `edit` 块或正文）时，`summary_at` 返回 `None`，置顶大折叠自然消失、置顶用户消息保持；滚入同条消息的第二个展开大折叠时，`summary_at` 自动无缝切换到第二段。
> - 当 `scroll` 滚动到下一轮用户消息或其前空行时，`sticky_candidate` 与 `summary_at` 同时返回 `None`，双层置顶同步撤除。

### 2.3 四视图统一启用置顶（Main / Subagent / BTW / External）

#### 2.3.1 统一 `view_source` / 废除 `allow_sticky = false` 差异

当前 `history.rs` 中的 `view_source_plain` / `view_source_plain_ready` 仅因历史原因把 `allow_sticky` 设为 `false`。全部四视图统一启用置顶后：
1. `view_source` / `view_source_ready` 成为四视图统一入口（均开启 `allow_sticky = true`）；保留 `view_source_plain` 仅在确实不需要置顶的单元测试中或直接迁移所有调用点（`task/detail.rs`、`history_hit.rs`、`selection.rs`）到 `view_source` / `view_source_ready`！
2. **关键修正（消除之前隐藏的 bug）**：在 `view_source_inner` 中第 449 行原来读的是 `source.chat.follow_bottom`，但 Subagent / BTW / External 是通过 `source.viewport` 传入各自的 `follow_bottom` / `scroll` 的！必须改为统一使用已解析的局部变量 `follow_bottom`（第 406 行），确保子视图的抑制判断也 100% 准确。
3. **四视图各自的 `suppressed_prompt_header` 写回**：
   - 主聊天：`LxChat::suppressed_prompt_header`（已在 `viewport.rs:213` 写回）；
   - Subagent：`SubagentRun.chat` 本身就是 `LxChat`，在 `resolve_task_agents_visible`（`app/update/chat/subagent_page.rs`）写回 `run.chat.suppressed_prompt_header = view.suppressed`（并同步把 `run.visible = usize::from(view.body.height)` 按让位后高度存储！）；
   - BTW：`BtwThread.chat` 本身就是 `LxChat`，在 `resolve_task_btw_visible`（`app/update/chat/btw/mod.rs`）写回 `thread.chat.suppressed_prompt_header = view.suppressed` 与 `thread.visible = usize::from(view.body.height)`；
   - External：`ExternalAgentRun.chat` 本身就是 `LxChat`，在 `resolve_task_external_visible`（`app/update/chat/external_page.rs` 或对应解析处）写回 `run.chat.suppressed_prompt_header = view.suppressed` 与 `page.external_visible`。
4. **选区几何同步（`src/ui/main_content/lx/selection.rs`）**：
   - `selection.rs:76-168` 中 BTW / Agents / External 之前走快路径时直接把 `rect = history::content_rect(output_rect)`（未扣置顶行高度！）。统一开启置顶后，**BTW / Agents / External 选区几何一律走 `history::view_source_ready(output_rect, source, cache)` 取 `view.body` 与 `view.scroll`**（复用现成同宽缓存快照，零重排开销），保证拖选坐标、高亮与滚动条 100% 避开顶部的 1~2 行置顶覆盖层！

#### 2.3.2 统一绘制管道（表现层直写 `Buffer`）

在 `src/ui/main_content/lx.rs`（注意当前 979 行，逼近 1000 行红线，因此新增绘制逻辑全部放在 `history/sticky.rs` 中）：

```rust
/// 置顶覆盖层来源视图（供 `render_with_context` 从只读 `&Lx` 取出对应 `HistorySource` 绘制）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StickyOverlay {
    pub(super) surface: StickySurface,
    pub(super) headers: history::StickyHeaders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StickySurface {
    MainChat,
    TaskAgents,
    TaskBtw,
    TaskExternal,
}
```

- `detail::draw`（`src/ui/main_content/lx/task/detail.rs`）返回 `DetailDrawResult { total_rows: usize, sticky: history::StickyHeaders }`；
- `task::agents::draw` / `task::btw::draw` / `task::external::draw` / `task::build` 将 `Option<StickyOverlay>` 冒泡到 `BuiltPage.sticky: Option<StickyOverlay>`；
- `render_with_context`（`lx.rs:287`）在 `grid` blit 与 `selection::paint_selection` 之后调用 `history::render_sticky_overlay(buf, lx, overlay)`：
  1. 若有 `headers.prompt`：根据 `surface` 取出对应 `messages` 与 `steered` 状态，调用 `render_sticky_prompt_with_steer`（`Indexed 236` / steer 底色 + `> ` 前缀 + 单行省略）；
  2. 若有 `headers.summary`：调用 `render_sticky_summary(buf, summary_row, source)`：
     - 不铺背景色（保持终端透明底，逐格 `cell.reset()` 清除底层字符确保宽字符无残留，参考 `widgets/clear.rs` 边界保护）；
     - 调用 `tool_summary::build_sticky_single_line_segments(source, summary_row, content.width)` 构造强制单行段序列：
       - 行首 2 列前缀复用 `tool_summary::summary_prefix(true, running, frame, animate)`（展开态 `« `，运行中带呼吸色，否则 `style::muted()`）；
       - 正文单行显示，超宽时复用 `tool_summary::fit_single_line_preserving_suffix` 优先保留末尾异常计数（` · N failed` 红 / ` · N interrupted` 黄 / ` · N cancelled` 灰），仅裁切主体句子并补 `…`；
     - 用 `put_buffer_line` 写入 `buf`，不越过 `content.right()`（避开右侧 `SCROLLBAR_COLUMNS = 1`）。

### 2.4 点击命中与四视图交互路由

#### 2.4.1 命中枚举扩展（`src/ui/main_content/lx/history_hit.rs`）

```rust
/// 置顶头点击归属视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StickyTargetSurface {
    MainChat,
    TaskAgents,
    TaskBtw,
    TaskExternal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LxChatHit {
    JumpBottom,
    /// 点击置顶用户消息行：跳回该用户消息开头。
    PromptHeader {
        surface: StickyTargetSurface,
        target_row: usize,
    },
    /// 点击置顶已展开大折叠头：收起该大折叠组并锚定回原摘要行。
    SummaryHeader {
        surface: StickyTargetSurface,
        message_id: String,
        anchor_call_id: String,
        header_start: usize,
    },
    CopyCode(String),
}
```

#### 2.4.2 命中判定优先级

在 `chat_hit`（`history_hit.rs:264`）中：
1. `chat_bar::jump_bottom_rect` → `LxChatHit::JumpBottom`；
2. **先判当前活跃视图的置顶覆盖层**（`MainChat` 或 `TaskAgents` / `TaskBtw` / `TaskExternal`）：
   - 若命中 `sticky_rect(&view)`（`row == sticky.rect.y && column in content_rect(sticky.rect)` 或整宽）→ 返回 `LxChatHit::PromptHeader { surface, target_row }`（`target_row = view.messages[msg].start.min(max_top)`）；
   - 若命中 `view.sticky_summary`（`row == summary.rect.y` 且 `column` 落在绘制出的**实际文字列宽**内，与流内大折叠头「仅点文字区命中、行尾空白不误触」规范一致！注：为了操作顺手，若希望整行宽可点还是仅文字列可点？流内规范明确为文字列 `0..rendered_cols`，置顶单行同样按 `content.x .. content.x + rendered_cols` 命中，且避免点击右侧空白或滚动条列误收起）→ 返回 `LxChatHit::SummaryHeader { surface, message_id, anchor_call_id, header_start }`；
   - **重要**：若坐标落在置顶行区域内（即使点击在 `SummaryHeader` 的行尾空白列），也必须**阻断穿透**，不得再落入下方 `task_detail_code_copy_at` 或 `card_target_at` 误触发被遮挡的代码复制按钮！
3. 之后再执行 `task_detail_code_copy_at` / 主历史 `code_copy_at_source` 与普通 `view.body` 卡片/选区命中。

#### 2.4.3 点击置顶大折叠头的收起与精准锚定（关键代码）

事件层 `src/event/mouse/hit.rs` 收到 `LxChatHit::SummaryHeader { surface, message_id, anchor_call_id, header_start }` 后，分派至 `app::update::collapse_sticky_summary`：

```rust
/// 点击置顶大折叠头：立即收起该组，并将视口精准定位到收起后的 `» ...` 摘要行。
///
/// 关键技巧：在调用 `toggle_summary_group` **之前**把 `scroll` / `viewport_top`
/// 设为 `header_start` 并退出 `follow_bottom`；下一帧 `resolve_*` 重建快照前
/// `anchor_at(&old_snapshot, header_start, width)` 会精准锁定
/// `BlockSource::ToolSummaryHeader { message_index, anchor_step }`（`offset = 0`），
/// 折叠后 `same_anchor_source` 1:1 匹配到新的折叠摘要行，像素级零跳动落位。
pub fn collapse_sticky_summary(
    state: &mut AppState,
    pane: PaneId,
    surface: StickyTargetSurface,
    message_id: &str,
    anchor_call_id: &str,
    header_start: usize,
) -> bool {
    let Some(target) = pane_mut(state, pane) else {
        return false;
    };
    let changed = match surface {
        StickyTargetSurface::MainChat => {
            if !target.lx.chat.has_summary_anchor(message_id, anchor_call_id) {
                return false;
            }
            target.lx.chat.follow_bottom = false;
            target.lx.chat.history_scroll = header_start;
            target.lx.chat.viewport_top = Some(header_start);
            target.lx.chat.suppressed_prompt_header = None;
            target.lx.chat.toggle_summary_group(message_id, anchor_call_id)
        }
        StickyTargetSurface::TaskAgents => {
            let Some(run) = active_agent_run_mut(&mut target.lx) else {
                return false;
            };
            if !run.chat.has_summary_anchor(message_id, anchor_call_id) {
                return false;
            }
            run.follow = false;
            run.scroll = header_start;
            run.chat.suppressed_prompt_header = None;
            let toggled = run.chat.toggle_summary_group(message_id, anchor_call_id);
            if toggled {
                run.rows_dirty = true;
            }
            toggled
        }
        StickyTargetSurface::TaskBtw => {
            let Some(thread) = target.lx.btw.active_thread_mut() else {
                return false;
            };
            if !thread.chat.has_summary_anchor(message_id, anchor_call_id) {
                return false;
            }
            thread.follow = false;
            thread.scroll = header_start;
            thread.chat.suppressed_prompt_header = None;
            let toggled = thread.chat.toggle_summary_group(message_id, anchor_call_id);
            if toggled {
                thread.rows_dirty = true;
            }
            toggled
        }
        StickyTargetSurface::TaskExternal => {
            let Some((page, run)) = active_external_run_mut(&mut target.lx) else {
                return false;
            };
            if !run.chat.has_summary_anchor(message_id, anchor_call_id) {
                return false;
            }
            page.external_follow = false;
            page.external_scroll = header_start;
            run.chat.suppressed_prompt_header = None;
            run.chat.toggle_summary_group(message_id, anchor_call_id)
        }
    };
    if changed {
        clear_lx_selection_for(state, pane);
    }
    changed
}
```

同理，`LxChatHit::PromptHeader { surface, target_row }` 经 `update::jump_sticky_prompt(state, pane, surface, target_row)` 统一支持 4 个视图跳回置顶用户消息首行（设置对应视图 `scroll = target_row`、`follow = false`、清 `suppressed_prompt_header`、清选区）。

---

## 3. Part 2：内置供应商精简（223 → 30 家实用主流白名单）

### 3.1 保留的 30 家内置供应商清单

在 `src/config/ai/presets.rs` 中定义权威白名单常量 `BUILTIN_PROVIDER_IDS: &[&str]`（长度 30），与 `src/config/ai/presets_catalog.json` 严格 1:1 对应（单元测试强制断言两者集合相等）：

| 分类 | Provider ID | 展示名 | Transport | 认证方式 | 备注 |
| --- | --- | --- | --- | --- | --- |
| 国际一线 (5) | `openai` | OpenAI | `openai`（模型默认 `openai-responses`） | OAuth (`chatgpt-browser`, `chatgpt-headless`) + API Key | OAuth 走零计费护栏 |
| | `anthropic` | Anthropic | `anthropic` | API Key | 含 `>200k` 长上下文分档 |
| | `google` | Google | `google` | API Key | Gemini 直连 |
| | `xai` | xAI | `openai` | OAuth (`device`) + API Key | Grok |
| | `mistral` | Mistral | `openai-compatible` | API Key | Mistral |
| 聚合与平台 (8) | `openrouter` | OpenRouter | `openai-compatible` | API Key | 优先采用实报 `usage.cost` |
| | `github-copilot` | GitHub Copilot | `openai` | OAuth (`device`, 含 enterprise URL) | 优先采用 `copilot_usage.total_nano_aiu` |
| | `opencode` | OpenCode Zen | `openai` | OAuth (`device`) + API Key | 优先采用实报 `usage.cost`，免费模型记 `$0` |
| | `opencode-go` | OpenCode Go | `openai-compatible` | OAuth (`device`) + API Key | 低价订阅/按量路由 |
| | `azure` | Azure | `openai-compatible` | API Key (form: `resourceName`, `baseUrl`) | Azure OpenAI |
| | `groq` | Groq | `openai` | API Key | 高速推理云 |
| | `fireworks-ai` | Fireworks AI | `anthropic` | API Key | 高速推理云 |
| | `togetherai` | Together AI | `openai-compatible` | API Key | 开源模型托管 |
| 国内原厂与套餐 (16) | `deepseek` | DeepSeek | `openai-compatible` | API Key | DeepSeek 原厂 |
| | `alibaba` | Alibaba | `openai-compatible` | API Key | 百炼国际 |
| | `alibaba-cn` | Alibaba (China) | `openai-compatible` | API Key | 百炼国内 |
| | `alibaba-coding-plan` | Alibaba Coding Plan | `openai-compatible` | API Key | 百炼国际编程套餐 |
| | `alibaba-coding-plan-cn` | Alibaba Coding Plan (China) | `openai-compatible` | API Key | 百炼国内编程套餐 |
| | `zhipuai` | Zhipu AI | `openai-compatible` | API Key | 智谱国内 |
| | `zhipuai-coding-plan` | Zhipu AI Coding Plan | `openai-compatible` | API Key | 智谱国内编程套餐 |
| | `zai` | Z.AI | `openai-compatible` | API Key | 智谱国际 |
| | `moonshotai` | Moonshot AI | `openai` | API Key | Kimi 国际 |
| | `moonshotai-cn` | Moonshot AI (China) | `openai` | API Key | Kimi 国内 |
| | `kimi-code-plan-cn` | Kimi For Coding (kimi.com) | `anthropic` | API Key | Kimi 编程套餐 |
| | `minimax` | MiniMax (minimax.io) | `openai` | API Key | MiniMax 国际 |
| | `minimax-cn` | MiniMax (minimax.cn) | `openai` | API Key | MiniMax 国内 |
| | `volcengine` | Volcengine Ark | `openai-compatible` | API Key | 火山方舟 |
| | `volcengine-coding-plan` | Volcengine Ark Coding Plan | `openai-compatible` | API Key | 火山方舟编程套餐 |
| | `siliconflow-cn` | SiliconFlow (China) | `openai-compatible` | API Key | 硅基流动国内 |
| 本地推理 (1) | `lmstudio` | LMStudio | `openai-compatible` | API Key | 本地推理，强制零计费 |

### 3.2 死代码清理与存量兼容规则

1. **同步清理已移除厂商的专用分支**：
   - `src/config/ai/presets.rs`：删除 `resolve_preset_base_url` 中 `"gitlab"` 特殊分支以及仅用于被移除厂商的模板变量与别名展开（`CLOUDFLARE_ACCOUNT_ID`、`CLOUDFLARE_GATEWAY_ID`、`INFOMANIAK_PRODUCT_ID`、`AZURE_COGNITIVE_SERVICES_RESOURCE_NAME`、`SNOWFLAKE_ACCOUNT`、`DATABRICKS_HOST`），仅保留 `AZURE_RESOURCE_NAME` 与 `github-copilot` enterprise 域名拼装；同步清理 `connect.rs`、`oauth/mod.rs`（`instanceUrl`）、`verify.rs`（`google-vertex`）与 `assets/i18n_dict.js` 残留词条；
   - `src/config/ai/oauth/browser.rs`：移除 `"gitlab"`、`"digitalocean"`（含隐式回调分支与仅为其服务的无引用代码）、`"poe"` 专用分支，保留 `"openai"`；确认 `assets/oauth_implicit.html` 仅由 `digitalocean` 使用后已一并删除并同步 `docs/standards/html-assets.md` 与 `tests/web_assets/main.rs`；
   - `src/settings/service/models/connect.rs`：清理 `"gitlab"` 特殊分支；
   - `src/config/ai/mod.rs`：`load_ai` / `parse_ai_with_connect` 加载存量 `ai.json` 时，若 `defaultModel` 指向已移除内置预设则降级为 `None` 并记 `tracing::warn`（与 `load_custom_for_runtime` 一致，防止 Web 设置页与模型刷新 500 报错）；
   - 更新 `presets_tests.rs`、`connect_tests.rs`、`oauth/tests.rs` 中对被移除厂商（`cloudflare-ai-gateway`、`gitlab`、`digitalocean`、`poe`）的断言，替换为保留的 30 家代表（如 `azure`、`openai`、`github-copilot`、`opencode`、`xai`）。

2. **存量 `connect.json` 优雅兼容**：
   - `connect.rs::merge_runtime_ai_settings_with_env` 与 `quick_connect_json` 遍历 `connect.providers` 时，若 `find_preset(&provider_id)` 返回 `None`：
     - 不报错、不 panic、不回写删除用户原 `connect.json` 中的记录；
     - 打印单次 `tracing::warn!(target: "lx::config", provider = %provider_id, "ignoring disconnected/removed builtin preset record")` 并跳过。

3. **云端刷新 `catalog_refresh.rs` 白名单过滤**：
   - `parse_models_dev_catalog` 在解析远端 JSON 时仅保留 `presets::is_builtin_provider(provider_id)` 为 `true` 的 30 家供应商（测试辅助函数可保留 `parse_models_dev_catalog_unfiltered` 或测试直接用白名单内 ID 如 `openai`/`anthropic`/`deepseek`）；
   - `cached_catalog_models()` 读盘旧缓存时同样过滤 `is_builtin_provider`，下次刷新自动把 `models_catalog_cache.json` 瘦身为 30 家。

---

## 4. Part 3：对标 `opencode-v2` 的内置供应商完整计费体系与状态栏 `$n.mm`

### 4.1 `ModelPricing` 与上下文分档数据模型（`src/config/ai/pricing.rs`）

100% 向后兼容 `ai.json` / `connect.json` 现有的 4 字段 JSON 格式，新增可选 `tiers` 数组（按 `contextGt` 升序存储，缺省时不序列化）：

```rust
/// 单个长上下文分档单价（USD / 1,000,000 tokens）。
///
/// 对齐 `opencode-v2` `Model.Cost` 的 `tier: { type: "context", size }`：
/// 当单次请求总输入上下文 `context > context_gt`（或 `context >= context_gte` 归一化为 `size - 1`）
/// 时命中该档；同时命中多档时取 `context_gt` 最大的那一档。
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricingTier {
    /// 上下文 token 阈值（严格大于该值触发本档，如 `200_000`）。
    #[serde(alias = "context_gt")]
    pub context_gt: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "cache_read")]
    pub cache_read: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "cache_write")]
    pub cache_write: Option<f64>,
}

/// 模型 Token 单价（单位：USD / 1,000,000 tokens），支持可选长上下文分档。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricing {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "cache_read")]
    pub cache_read: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "cache_write")]
    pub cache_write: Option<f64>,
    /// 可选上下文分档单价（如 `>200k`）；为空时不序列化，保持旧配置 JSON 整洁。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tiers: Vec<ModelPricingTier>,
}
```

核心方法（`src/config/ai/pricing.rs`）：

```rust
impl ModelPricing {
    /// 零单价常量（用于 OAuth 订阅 / 本地推理 / 显式免费模型，与 `None` 未知区分）。
    pub fn zero() -> Self {
        Self {
            input: Some(0.0),
            output: Some(0.0),
            cache_read: Some(0.0),
            cache_write: Some(0.0),
            tiers: Vec::new(),
        }
    }

    /// 是否显式声明为免费（至少有一项单价且全部基础与分档单价均为 0）。
    pub fn is_explicit_free(&self) -> bool {
        self.has_any() && !self.has_positive()
    }

    /// 按总上下文 token 数（`context_tokens = total_input`）解析生效的基础 4 项单价。
    ///
    /// 对齐 `opencode-v2/packages/core/src/session/usage.ts::calculateCost`：
    /// 选出满足 `context_tokens > tier.context_gt` 且 `tier.context_gt` 最大的分档，
    /// 未填字段逐项继承基础单价。
    pub fn effective_rates(&self, context_tokens: u64) -> (f64, f64, f64, f64) {
        let matched = self
            .tiers
            .iter()
            .filter(|tier| context_tokens > tier.context_gt)
            .max_by_key(|tier| tier.context_gt);
        let pick = |tier_val: Option<f64>, base_val: Option<f64>| -> f64 {
            tier_val
                .or(base_val)
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(0.0)
        };
        match matched {
            Some(tier) => (
                pick(tier.input, self.input),
                pick(tier.output, self.output),
                pick(tier.cache_read, self.cache_read),
                pick(tier.cache_write, self.cache_write),
            ),
            None => (
                pick(None, self.input),
                pick(None, self.output),
                pick(None, self.cache_read),
                pick(None, self.cache_write),
            ),
        }
    }
}
```

> **重要变更说明**：由于 `ModelPricing` 增加了 `Vec<ModelPricingTier>`，它由 `Copy` 变为 `Clone`；所有调用点（`resolve_model_pricing`、`catalog_model_pricing`、`UsageRates::compute`、`build_usage_log_insert`）改为传 `&ModelPricing` 或 `Option<&ModelPricing>`，避免无谓堆拷贝。

### 4.2 解析 `models.dev` v2 & v1 单价（对齐 `opencode-v2/packages/core/src/models-dev.ts`）

在 `src/config/ai/pricing.rs`（或拆分 `src/config/ai/pricing/catalog.rs`）中提供统一的 `ModelPricing::from_catalog_cost(value: &Value) -> Option<Self>`，完整覆盖三种来源格式：

1. **v2 嵌套 `SourceCost`（`models.opencode.ai/experimental/v2.0/api.json` & `opencode-v2/packages/core/src/models-dev/snapshot.txt`）**：
   - 检查 `value.get("text")`:
     - 若 `text.unit` 存在且不为 `"token"`（如 per-image/per-second 非 token 计费），返回 `Some(ModelPricing::zero())`（对齐 `opencode-v2/models-dev.ts:438-440`）；
     - 基础单价：
       - `input = text.input.price`
       - `output = text.output.price`
       - `cache_read = text.cache.read.price`
       - `cache_write`：对齐 `opencode-v2` `cacheWrite()`（`models-dev.ts:478-482`）——优先 `text.cache.write` 数组/对象中的首个有效 TTL 价（如 `5m` 先于 `1h`）或直属 `price`，再回退 `text.cache.explicit.write`；
     - 上下文分档 `tiers`：扫描 `text.input.overrides`、`text.output.overrides`、`text.cache.read.overrides`、`text.cache.write.overrides`：
       - 仅当 `when` 对象**只有 `context` 一个条件键**且 `context` 包含 `gt`（`size = gt`）或 `gte`（`size = gte.saturating_sub(1)`）时纳入；
       - 按 `context_gt` 聚合合并 `input` / `output` / `cache_read` / `cache_write`，未覆写字段设为 `None`（由 `effective_rates` 自动继承基础单价）；
       - 按 `context_gt` 升序排序；
     - **Service tier multipliers**：若 `model.cost.multipliers` 中存在匹配模式倍率的乘数（如 `catalog_refresh.rs` 未来拉取带 `mode` 变体模型时），保留纯函数 `apply_multiplier(&mut self, factor)` 以 `round(price * factor * 1e10) / 1e10` 缩放基础档、分档不缩放（对齐 `opencode-v2/models-dev.ts:506-518`）。
2. **v1 扁平 `cost`（`models.dev/api.json` 与旧版配置）**：
   - 读取 `input`、`output`、`cache_read`/`cacheRead`、`cache_write`/`cacheWrite`；
   - 兼容 `context_over_200k` 对象 → 生成 `ModelPricingTier { context_gt: 200_000, ... }`；
   - 兼容 `tiers` 数组（支持 `lx-tui` 自身 `{ contextGt, input, output, cacheRead, cacheWrite }` 与 `opencode-v2` v1 `{ tier: { size }, input, output, cache: { read, write } }`）。

### 4.3 内嵌 `presets_catalog.json` 同步单价

在 `src/config/ai/presets_catalog.json` 的每个模型对象中新增紧凑单价字段 `"p"`：

```json
{
  "i": "claude-sonnet-5-5",
  "n": "Claude Sonnet 5.5",
  "l": [1000000, 64000],
  "m": [["text", "image"], ["text"]],
  "v": ["low", "medium", "high"],
  "d": "high",
  "p": {
    "i": 3.0,
    "o": 15.0,
    "r": 0.3,
    "w": 3.75,
    "t": [
      { "g": 200000, "i": 6.0, "o": 22.5, "r": 0.6, "w": 7.5 }
    ]
  }
}
```

- 字段紧凑编码保持二进制体积最小：`i` = `input`, `o` = `output`, `r` = `cache_read`, `w` = `cache_write`, `t` = `tiers`（每项 `g` = `context_gt`, `i`/`o`/`r`/`w`）；
- `presets.rs::build_catalog()` 解析 `model.pricing` 并经 `ModelPricing::to_json_value()` 写入 `ModelConfig.pricing`（不再硬编码 `None`！）；
- 使用脚本 `scripts/sync_builtin_presets.py`（一次性/可复现维护脚本，从 `/Users/yonah/projects/agent/opencode-v2/packages/core/src/models-dev/snapshot.txt` 过滤 30 家白名单、提取基础与分档单价生成精简后的 `src/config/ai/presets_catalog.json`），精简后 `presets_catalog.json` 体积预计从数千行大幅缩减 80% 以上，同时 30 家内置供应商开箱即带完整离线单价！
- `catalog_refresh.rs` 云端刷新时：
  - `parse_pricing` 改为调用 `ModelPricing::from_catalog_cost(...)`；
  - `cached_catalog_models` 缓存文件兼容读取 `tiers`；
  - `ETag` 缓存校验逻辑同步检查：若旧缓存的已保留模型全部没有 `pricing`（说明是修复前拉取的损坏 v2 缓存），跳过 `If-None-Match` 强制拉取一次最新目录以自动修复线上旧缓存！

### 4.4 传输层实报费用提取与四层计费公式

#### 4.4.1 `Usage` 增加可选实报费用字段（`src/db/chat/usage.rs`）

```rust
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    pub input: Option<i64>,
    pub output: Option<i64>,
    pub cache_read: Option<i64>,
    pub cache_write: Option<i64>,
    pub reasoning: Option<i64>,
    /// 服务端实报的本次请求美元费用（如 OpenRouter / OpenCode Zen 的 `usage.cost`，
    /// 或 GitHub Copilot 的 `copilot_usage.total_nano_aiu / 1e11`）。
    ///
    /// 对齐 `opencode-v2/packages/core/src/session/usage.ts::record`：
    /// 只要服务端显式回报有限非负数（**含 `0.0`**），即具权威性，优先于目录单价。
    pub reported_cost_usd: Option<f64>,
}
```

> 注：检查 `Usage` 的 `derive`——若此前有 `Eq`，需确认哪些结构体嵌套了 `Usage` 并推导 `Eq`；若外部结构体依赖 `Eq`（如测试断言），可改为 `pub reported_cost_nano_usd: Option<u64>`（1 USD = `1_000_000_000` nano-USD，或 `reported_cost_micro_usd`）或者把实报费用做成 `Option<u64>` 纳美元（`total_nano_aiu / 100` 甚至无精度损失！）。**推荐使用 `pub reported_cost_usd: Option<f64>` 还是 `pub reported_cost_nano_usd: Option<u64>`？**
> 检查 `Usage` 定义：目前 `src/db/chat/usage.rs` 推导 `#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]`！使用 `reported_cost_nano_usd: Option<u64>`（`1 USD = 1_000_000_000 nano_usd`，即 `f64 * 1e9` 四舍五入，`copilot_usage.total_nano_aiu / 100`）可以**100% 保留 `Usage` 的 `Copy + Eq`**，零破坏全仓库 66 处调用点！
> （精度：`1 nano-USD = $0.000000001`，`u64::MAX` 可表示高达 184 亿美元，完全足够且完全无 `NaN`/`-0.0` 问题！）

#### 4.4.2 各传输层实报费用提取（对齐 `opencode-v2/packages/ai/src/protocols/shared.ts`）

在 `src/chat/transport/mod.rs` 新增共享辅助函数 `extract_reported_cost_nano_usd(root: &Value, usage: Option<&Value>) -> Option<u64>`：

```rust
/// 从响应帧中提取服务端实报费用（单位：nano-USD，1 USD = 1e9）。
///
/// 对齐 `opencode-v2/packages/ai/src/protocols/shared.ts::reportedBilling`：
/// 1. `usage.cost`（OpenRouter / LiteLLM / OpenCode Zen 等网关实报 USD，含 `0.0`）；
/// 2. `copilot_usage.total_nano_aiu`（GitHub Copilot 实报 nano-AIU；
///    `1 AIU = $0.01 = 1e7 nano-USD`，故 `1 nano-AIU = 1e-11 USD = 0.01 nano-USD`，
///    换算公式：`usd = total_nano_aiu / 100_000_000_000.0` → `nano_usd = (total_nano_aiu / 100.0).round()`）。
pub(crate) fn extract_reported_cost_nano_usd(
    root: &Value,
    usage: Option<&Value>,
) -> Option<u64> {
    if let Some(cost_usd) = usage
        .and_then(|u| u.get("cost"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        return Some((cost_usd * 1_000_000_000.0).round() as u64);
    }
    if let Some(nano_aiu) = root
        .get("copilot_usage")
        .and_then(|c| c.get("total_nano_aiu"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        return Some((nano_aiu / 100.0).round() as u64);
    }
    None
}
```

接入 4 个 transport 解码器：
- `src/chat/transport/mod.rs::openai_usage(value)`（OpenAI Chat / OpenAI-Compatible / OpenRouter / GitHub Copilot）；
- `src/chat/transport/responses/mod.rs`（OpenAI Responses `response.completed` 的 `response.usage` + 顶层 `copilot_usage`）；
- `src/chat/transport/anthropic/mod.rs`（`message_start` / `message_delta` 的 `usage.cost`）；
- `src/chat/transport/google/mod.rs`（`usageMetadata.cost`）；
- 同步在 `src/chat/usage_recorder.rs::extract_step_usage` 与 `src/chat/agent_loop/summary.rs::step_usage` 透传 `reported_cost_nano_usd`。

#### 4.4.3 零计费护栏（OAuth 订阅 / 本地推理 / 免费模型）

在 `src/config/ai/pricing.rs` 中新增权威计费策略判定 `resolve_billing_pricing`：

```rust
/// 零计费上下文判定（对齐 `opencode-v2` 订阅/本地/免费规则）：
///
/// 1. **本地推理供应商**：`provider_id` 为 `"lmstudio"`，或自定义供应商 `base_url` 指向
///    `127.0.0.1` / `localhost` / `::1` 且用户未显式配置正数单价 → 强制 `ModelPricing::zero()`；
/// 2. **OpenAI ChatGPT / Codex OAuth 订阅**：`provider_id == "openai"` 且当前有效连接来源为
///    `PresetConnectionSource::OAuth`（或请求 `base_url` 为 `chatgpt.com/backend-api/codex`）
///    → 强制 `ModelPricing::zero()`（对齐 `opencode-v2/packages/core/src/plugin/provider/openai.ts:289-316`）；
/// 3. **显式免费模型**：在当前供应商配置或同供应商内置目录中，该模型的 `ModelPricing::is_explicit_free()` 为 `true`
///    （如 OpenCode Zen 免费模型 `input == 0 && output == 0`）
///    → 直接返回 `Some(ModelPricing::zero())`，**严禁**继续跨供应商兜底到 `PRIMARY_PRICING_PROVIDERS` 误算成付费价！
pub fn resolve_billing_pricing(
    &self,
    provider_id: &str,
    model_id: &str,
    base_url: Option<&str>,
    is_oauth_subscription: bool,
) -> Option<ModelPricing>
```

> **防串价关键修正**：
> 检查 `src/config/ai/pricing.rs:90-127` 原有的 `resolve_model_pricing`：
> 1. 原代码第 107-114 行：若精确供应商找到了模型且 `parsed_pricing()` 返回 `Some(zero)`，原代码其实会直接返回 `Some(zero)`（这是对的）；
> 2. **但**如果用户通过 `connect.json` 连接了 `opencode` 或 `openai (OAuth)`，`connect.rs` 物化模型时没有显式写 `0` 单价，就会落到第 115-126 行跨供应商搜索 `has_positive()`，从而把免费/OAuth 模型串算成 Anthropic/OpenAI 付费单价！
> 3. 新版 `resolve_billing_pricing` 先判 OAuth 订阅与本地供应商直接返回 `Some(ModelPricing::zero())`；再查精确供应商（配置 → 同供应商内置目录），若命中 `is_explicit_free()` 立即返回 `Some(ModelPricing::zero())` 截断兜底；仅当精确供应商完全无单价记录时（例如自定义中转站未填单价），才按原逻辑跨供应商兜底查找正数参考价。

#### 4.4.4 精确成本计算公式（`src/db/usage/mod.rs::UsageRates::compute_with_reported`）

对照 `opencode-v2/packages/core/src/session/usage.ts` 与 `lx-tui` 的 token 语义，避免任何重复计费：

| 维度 | `opencode-v2` 语义 | `lx-tui` 语义（已源码核实） | 计费公式对齐结论 |
| --- | --- | --- | --- |
| `input` | `nonCachedInputTokens`（不含缓存） | **总输入 token**（已归一化为含 `cache_read + cache_write`） | `fresh_input = (input - cache_read - cache_write).max(0)`；上下文总量 `context = input.max(cache_read + cache_write)` |
| `output` + `reasoning` | `output` 是 `visibleOutputTokens = total - reasoning`，计算时 `(output + reasoning) * rate.output` | 各 transport 的 `output` **已包含** reasoning（OpenAI `completion_tokens`、Responses `output_tokens`、Anthropic `output_tokens`、Gemini `candidates + thoughts`） | 直接用 `output * rate.output`，**严禁再加一次 `reasoning` 造成重复计费** |
| `cache_read` / `cache_write` | 分别乘 `cache.read` / `cache.write` | 相同 | `cache_read * rate.cache_read`、`cache_write * rate.cache_write` |
| 上下文分档 | `context > tier.size` 取最大档 | 同左 | `pricing.effective_rates(context as u64)` |
| 服务端实报费用 | `usage.cost !== undefined`（含 `0`）优先 | `reported_cost_nano_usd: Option<u64>` | 实报 `Some(nano)` 时：`total_cost_usd = Some(nano as f64 / 1e9)`，四项细分保持 `None`（实报总额无细分项，不伪造拆分） |

核心实现代码（`src/db/usage/mod.rs`）：

```rust
impl UsageRates {
    /// 统一计费入口：服务端实报费用优先（含 0），否则按上下文分档单价计算。
    pub fn compute_with_reported(
        input_tokens: i64,
        output_tokens: i64,
        cache_read_tokens: i64,
        cache_write_tokens: i64,
        pricing: Option<&crate::config::ai::ModelPricing>,
        reported_cost_nano_usd: Option<u64>,
    ) -> Self {
        if let Some(nano) = reported_cost_nano_usd {
            return Self {
                input_cost_usd: None,
                output_cost_usd: None,
                cache_read_cost_usd: None,
                cache_write_cost_usd: None,
                total_cost_usd: Some(nano as f64 / 1_000_000_000.0),
            };
        }
        let Some(pricing) = pricing.filter(|p| p.has_any()) else {
            return Self::default();
        };
        let input = input_tokens.max(0) as u64;
        let output = output_tokens.max(0) as u64;
        let cache_read = cache_read_tokens.max(0) as u64;
        let cache_write = cache_write_tokens.max(0) as u64;
        // 总上下文输入（容错部分网关只报 cache 未累加到 input 的异常情况）。
        let context_tokens = input.max(cache_read.saturating_add(cache_write));
        let fresh_input = input.saturating_sub(cache_read.saturating_add(cache_write));

        let (r_in, r_out, r_read, r_write) = pricing.effective_rates(context_tokens);
        let per_million = |tokens: u64, rate: f64| -> f64 { (tokens as f64) * rate / 1_000_000.0 };

        let input_cost = per_million(fresh_input, r_in);
        let output_cost = per_million(output, r_out);
        let cache_read_cost = per_million(cache_read, r_read);
        let cache_write_cost = per_million(cache_write, r_write);
        let total_cost = input_cost + output_cost + cache_read_cost + cache_write_cost;

        Self {
            input_cost_usd: Some(input_cost),
            output_cost_usd: Some(output_cost),
            cache_read_cost_usd: Some(cache_read_cost),
            cache_write_cost_usd: Some(cache_write_cost),
            total_cost_usd: Some(total_cost),
        }
    }

    /// 兼容旧签名的便捷包装。
    pub fn compute(
        input_tokens: i64,
        output_tokens: i64,
        cache_read_tokens: i64,
        cache_write_tokens: i64,
        pricing: Option<&crate::config::ai::ModelPricing>,
    ) -> Self {
        Self::compute_with_reported(
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            pricing,
            None,
        )
    }
}
```

### 4.5 会话累计费用同步链路与状态栏右侧 `$n.mm` 展示

#### 4.5.1 DB 轻量聚合查询（`src/db/chat/usage_card.rs`）

复用已有的 `load_subagent_tree(conn, session_id)` 与 `load_btw_summary(conn, session_id)`，在 `Database` 上新增单一标量查询：

```rust
/// 查询当前会话（含递归 Subagent 与 BTW 线程）的累计总费用（USD）。
///
/// 复用 `/usage` 卡片的会话族收集逻辑，保持状态栏 `$n.mm` 与 `/usage` 卡片 100% 同口径。
pub fn session_family_cost_usd(&self, session_id: &str) -> Result<f64> {
    let conn = self.conn();
    let (_, sub_ids) = load_subagent_tree(&conn, session_id)?;
    let (_, btw_ids) = load_btw_summary(&conn, session_id)?;
    let mut all_ids: Vec<&str> = Vec::with_capacity(1 + sub_ids.len() + btw_ids.len());
    let mut seen: HashSet<&str> = HashSet::with_capacity(1 + sub_ids.len() + btw_ids.len());
    push_unique_session(&mut all_ids, &mut seen, session_id);
    for id in &sub_ids {
        push_unique_session(&mut all_ids, &mut seen, id.as_str());
    }
    for id in &btw_ids {
        push_unique_session(&mut all_ids, &mut seen, id.as_str());
    }
    let mut total = 0.0_f64;
    for chunk in all_ids.chunks(IN_CHUNK_SIZE) {
        let placeholders = sql_placeholders(chunk.len());
        let sql = format!(
            "SELECT COALESCE(SUM(total_cost_usd), 0.0) FROM usage_log WHERE session_id IN ({placeholders})"
        );
        let sum: f64 = conn.query_row(&sql, params_from_iter(chunk.iter().copied()), |row| {
            row.get(0)
        })?;
        if sum.is_finite() && sum > 0.0 {
            total += sum;
        }
    }
    Ok(total)
}
```

#### 4.5.2 实时同步策略（零延迟 + 无异步落库竞态）

1. **状态字段**（`src/app/state/lx/chat.rs`）：
   - `LxChat` 新增 `pub session_cost_usd: f64`（默认 `0.0`，在 `reset_session_view` / `/new` 时归零）；
   - `ChatStatus` 新增 `pub session_cost_micro_usd: u64`（保留 `ChatStatus` 的 `#[derive(PartialEq, Eq)]`！换算：`usd_to_micro_usd(usd)` = 有限且 `> 0.0` 时 `((usd * 1_000_000.0).round() as u64).max(1)`，避免极小正数如 `$0.0000004` 被截成 `0` 而隐藏 `<$0.01`；`<= 0.0` 时为 `0`）。
2. **冷加载与校准点**（精确 DB 真值）：
   - 打开/恢复会话（`/resume`、切换历史会话、`load_session`）→ 通过 `Database::session_family_cost_usd(session_id)` 加载历史累计费用并写入 `LxChat::session_cost_usd`；
   - `/rewind`、`/usage` 卡片生成、Web Settings 修改模型单价触发 `backfill_usage_costs` 后 → 重新查询 `session_family_cost_usd` 校准当前会话费用。
3. **热累加点（每步即时跳动，消除后台 `std::thread::spawn` 落库竞态）**：
   - `usage_recorder::record_stream_finish` 返回 `Option<f64>`（同步计算出的 `entry.rates.total_cost_usd`）；
   - `client::run_stream_with_log` 捕获该单步费用并回调/发出 `ChatDelta::StepCost(f64)`（或在 `ResponseFinished` / `TurnSummary` 中携带 `step_cost_usd: Option<f64>`），经事件循环路由到对应根窗格（无论该请求来自主对话、Subagent、BTW、Compact、Title 还是 Recap）：
     - 只要 `cost_usd > 0.0`，立即执行 `chat.session_cost_usd += cost_usd` 并调用 `chat.refresh_status(&models)`；
     - 底部右侧 `$n.mm` 在长工具循环的**每一步完成后立刻刷新**，且完全不阻塞事件循环！

#### 4.5.3 状态栏右侧 `$n.mm` 格式化与布局降级（`src/ui/main_content/lx/status.rs` & `src/ui/text/chat.rs`）

1. **格式化函数**（集中放在 `src/ui/text/chat.rs`，遵循「所有用户可见文案集中在 `ui/text`」规范）：

```rust
/// 格式化底部状态行右侧的当前会话累计费用。
///
/// - `micro_usd == 0`：返回 `None`（隐藏，零费用/未计费不产生视觉噪声）；
/// - `0 < micro_usd < 10_000`（即 `$0.00 < cost < $0.01`）：返回 `Some("<$0.01")`；
/// - `micro_usd >= 10_000`：按两位小数格式化为 `"$n.mm"`（如 `"$0.15"`、`"$12.34"`）。
pub fn session_cost_label(micro_usd: u64) -> Option<String> {
    if micro_usd == 0 {
        return None;
    }
    if micro_usd < 10_000 {
        return Some("<$0.01".to_string());
    }
    let usd = micro_usd as f64 / 1_000_000.0;
    Some(format!("${usd:.2}"))
}
```

2. **布局与降级链**（`src/ui/main_content/lx/status.rs`）：
   - `StatusLayout` 新增 `pub cost: Rect`（位于状态行最右侧 `x = bar.right() - cost_w`，高度 1；隐藏时宽 0）。
   - 降级优先级（严格遵守 Q8 决策：**宽度不足时优先于上下文占用先隐藏费用，绝不挤掉模型名**）：
     - 完整状态行左右分配：`[左段: 模型名 · 思考等级 · 上下文占用 · 运行指标]` + 至少 `GAP = 1` 列空白 + `[右段: $n.mm]`；
     - 在 `layout()` 的候选降级链中，仅当保留完整 `model_only + activity` 且满足最小间隔时考虑右段 `cost`：
       1. `(keep_cost = true, keep_variant = true, keep_ctx = true)`（全量显示，最宽）；
       2. `(keep_cost = false, keep_variant = true, keep_ctx = true)`（空间紧张时**先丢费用**，保上下文与思考等级）；
       3. `(keep_cost = false, keep_variant = true, keep_ctx = false)`（再丢上下文）；
       4. `(keep_cost = false, keep_variant = false, keep_ctx = true)`（再丢思考等级）；
       5. `(keep_cost = false, keep_variant = false, keep_ctx = false)`（仅保模型名与运行指标）。
   - 绘制样式：在 `render_with_openclaw` 中，非 Automation/OpenClaw 模式下若 `layout.cost.width > 0`，使用 `style::muted()` 绘制在 `layout.cost`（最右侧对齐）；Automation 模式右侧保留原有的 `openclaw_notice` + `openclaw_indicator`，不冲突。

#### 4.5.4 Web Settings 单价呈现（`assets/settings_models_card.js` & `assets/settings_connect.js`）

- **Models 视图**（`settings_models_card.js`）：
  - 保留既有 `Input / Output / Cache read / Cache write` 四个可编辑输入框；
  - 读取 `model.pricing.tiers` 时，在单价区标题旁渲染只读 badge（如 `>200k tier: $6 / $22.5`），使用 `textContent`（严禁 `innerHTML`）；
  - 编辑基础 4 项保存时，**透传保留未改动的 `tiers`**（避免用户在设置页微调基础价时意外抹掉上下文分档！）；
- **Quick Connect 视图**（`settings_connect.js` & `src/settings/service/models/connect.rs`）：
  - `/api/models/settings` 序列化 `quickConnect` 的默认模型时同步返回 `pricing`；
  - 前端在每个预设模型卡片/行旁用只读 muted badge 展示基础价（如 `$3 / $15`、`Free`，有分档追加 `· >200k`），并在 `assets/i18n_dict.js` 补齐必要词条，确保 `cargo test --test web_assets` 全绿。

---

## 5. 单文件行数红线与模块边界审查

| 文件 | 当前行数 | 预计改动后 | 控制措施 |
| --- | --- | --- | --- |
| `src/ui/main_content/lx.rs` | 979 | ~985 | 新增置顶绘制辅助全部放 `history/sticky.rs`，`lx.rs` 仅传递 `StickyOverlay` 并调用单行委托 |
| `src/ui/main_content/lx/history/sticky.rs` | 244 | ~420 | 承接 `StickySummaryRow`、`StickyHeaders`、`summary_at`、`render_sticky_summary`、`render_sticky_overlay` |
| `src/ui/main_content/lx/history_hit.rs` | 867 | ~930 | 抽取共享辅助 `sticky_hit_for_view`，若超过 950 行则拆 `history_hit/sticky.rs` |
| `src/ui/main_content/lx/history/tool_summary.rs` | 871 | ~910 | 仅导出单行段构造器 `sticky_single_line_segments`（复用内部 `build_parts` + 单行截断逻辑） |
| `src/app/state/lx/chat.rs` | 943 | ~955 | 仅增 `session_cost_usd` 与 `ChatStatus.session_cost_micro_usd`，辅助方法放 `chat/usage.rs` |
| `src/app/update/chat/viewport.rs` | 936 | ~955 | 新增 `collapse_sticky_summary` 与 `jump_sticky_prompt` 拆入 `src/app/update/chat/sticky.rs`（~120 行） |
| `src/config/ai/pricing.rs` | 175 | ~420 | 扩展 `ModelPricingTier`、`from_catalog_cost`（v2/v1）、`effective_rates`、`resolve_billing_pricing` |
| `src/config/ai/presets.rs` | 808 | ~890 | 清理移除厂商模板逻辑，增加 `BUILTIN_PROVIDER_IDS` 与内嵌 `"p"` 单价解析 |
| `src/config/ai/catalog_refresh.rs` | 545 | ~570 | 接入 `ModelPricing::from_catalog_cost` 与白名单过滤 |
| `src/ui/main_content/lx/status.rs` | 520 | ~590 | 增加 `StatusLayout.cost` 布局降级链与绘制 |

全部生产文件严格控制在 **<= 1000 行**，无任何 `app -> ui` 反向依赖，测试文件严格遵循同层/子模块镜像结构（单测文件 `<= 1500` 行）。

---

## 6. 风险、边界条件与回滚策略

1. **双层置顶振荡风险**：在窄高（`height == 4` / `5`）或接近列表底部（`follow_bottom = true`）滚动时，若第二层让位使 `scroll` 跨出 `body_end`，可能引发帧间抖动。
   - **对策**：§2.2.3 的逐层两趟重判 + `StickySuppression` 记忆 + 专项单元测试覆盖 `height = 3/4/5/10`、贴底跟随、阅读态边界、多段大折叠切换。
2. **存量用户 `connect.json` 含已移除冷门供应商**：
   - **对策**：加载期优雅跳过并 `tracing::warn`，绝不报错阻断启动，也不覆写删除用户的 `connect.json`（用户随时可按旧文件里的 Key 迁到 Custom Provider）。
3. **线上旧 `models_catalog_cache.json` 无 `pricing`**：
   - **对策**：`catalog_refresh.rs` 若检测到缓存模型缺少单价（或内嵌快照已有单价而缓存缺失），合并时保留内嵌单价且下次刷新跳过 `If-None-Match` 强制拉取新缓存。
4. **重复计费 / OAuth 误计费风险**：
   - **对策**：单元测试显式锁定：
     - OpenAI/Anthropic/Google 含 `reasoning` 时**不重复计费**；
     - `>200k` 精确边界（`200_000` 走基础档，`200_001` 走高档）；
     - 服务端实报 `cost: 0.0` 覆盖高价目录模型记 `$0.00`；
     - OpenAI ChatGPT OAuth、`lmstudio`、OpenCode Zen 免费模型恒记 `$0.00` 且不被 `PRIMARY_PRICING_PROVIDERS` 覆盖。
5. **回滚策略**：无 DB schema 变更、无不可逆磁盘配置迁移，任意阶段均可按 Git commit 干净回退。

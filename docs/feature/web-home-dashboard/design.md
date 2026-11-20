# Web 控制台首页极简重构与使用热力图 — 设计文档（v3 瑞士非对称 Bento 版）

> 状态：**已完成（v3 瑞士非对称 Bento 已在 `.worktrees/web-home-dashboard` 实现并通过定向校验，待用户浏览器确认与合并）**
> 关联目标：`assets/web.html`、`assets/home.css`、`assets/home_charts.js`、`assets/home.js`、`assets/theme.css`、`src/settings/service/tests.rs`
> 执行任务清单见 [task.md](task.md)。

---

## 0. 已确认设计决策汇总

| 编号 | 决策维度 | 确认结论 |
|---|---|---|
| **D1** | 视觉定位与图表克制 | 走 **Swiss / Apple Bento 极简工业画板**风格：**全页仅保留 1 张紧凑 52 周热力图**，删除首页的趋势大图、Top 5 模型条、Todo 环图、优先级条、MCP 分段条与覆盖率条；所有二级分析图表留在对应 Tab。 |
| **D2** | Editorial 叙事布局 | 采用 **Editorial 开发者控制台结构**（`max-width: 1480px`，与 `Usage` / `Todo` 对齐）：Default 主题严格沿用全站黑白灰直角工业风（`--bg`/`--panel`/`--border`、直角卡片、等宽字体、灰底黑字 `.range-btn.active`），Glass 主题覆盖集中在 `theme.css`（透出深色壁纸、SF Pro 混排、20px 圆角磨砂玻璃与胶囊控件）：<br>• **无框 Hero 顶栏**：大像素徽标框 + `lx-tui` + `Operational` 状态标识 + 更新时间与 `Refresh`<br>• **4 格 KPI 遥测条**：`Spend (7d/30d)`｜`Tokens`｜`365d Activity`（活跃天数与连续天数）｜`Todo Completion`（含 7d 进度条）<br>• **全宽 52 周热力图卡**：`cell=20, gap=5, rx=4` 大方块，含 `Tokens/Requests` 切换与悬停明细<br>• **下半 7:5 焦点区**：左 `Focus Todos` 清单（最多 6 条，空态居中虚线框）｜右 `Runtime & Settings` 2×2 状态小格 |
| **D3** | 去掉冗余顶部工具栏 | 彻底取消横跨全屏的 `Overview / Refresh` 独立灰条；今日日期、状态圆点、更新时间与轻量 `Refresh` 按钮优雅收入左上角 `Brand` 卡底部，保持整个画布纯粹完整。 |
| **D4** | 移除跳转卡，保留高频直达 | 彻底移除原 3 个跳转卡片与 `Open xxx →`；保留两项高价值下钻交互：<br>1. 点击热力图活跃格子 → 直达 `#/usage` 当天单日视图；<br>2. 点击 Todo 焦点列表条目 → 直达 `#/todo` 搜索定位。 |
| **D5** | 后端零返工 | 复用分支中已通过全部测试的只读脱敏聚合接口 `GET /api/home?usageRange=7d\|30d`（`src/settings/service/home.rs`），后端与数据库无需修改。 |

---

## 1. 首页布局草图（ASCII Wireframes）

### 1.1 桌面端全景草图（基准视口 `1440 × 900`，扣除 40px 顶栏后 `860px` 可用高度）

> 关键视觉特征：**左侧第 1 条竖向中缝（`332px` 处）将 Brand 卡与 Usage 卡垂直贯穿对齐**；右侧 `774px` 上半为完整 52 周热力图，下半按 `4.8 : 3.6` 切给 Todo 与 Settings，形成高度凝练的精密 Bento 矩形（总高仅 **~474px**，悬浮居中于屏幕中央）。

```text
┌────────────────────────────────────────────────────────────────────────────────────────────────┐
│ [LX]   Home    Settings    Usage    Todo                                           [Default ▾] │ ← 固定顶栏 40px
├────────────────────────────────────────────────────────────────────────────────────────────────┤
│                                                                                                │
│                                      (顶部自适应呼吸留白 ~22%)                                  │
│                                                                                                │
│     ┌─────────────────────────┐  ┌──────────────────────────────────────────────────────────┐  │
│     │                         │  │ Activity    142 active · 8d streak    [Tokens | Requests]│  │
│     │        ▄▄██████▄▄       │  │                                                          │  │
│     │       █  PIXEL   █      │  │     Dec  Jan  Feb  Mar  Apr  May  Jun  Jul  Aug  Sep  Nov│  │
│     │        ▀▀██████▀▀       │  │ Mon ░░▒▓▒░▒█▓▒░▒▓█▓▒░▒▓▒░▒█▓▒░▒▓█▓▒▓░░▒▓▒░▒█▓▒░▒▓█▓▒░▒▓█▓│  │
│     │          lx-tui         │  │     ░▒▓▒░▒▓▒░▒▓█▓▒░▒▓▒░▒▓▒░▒▓█▓▒░▒▓█░▒▓▒░▒▓▒░▒▓█▓▒░▒▓▒░▒█│  │
│     │                         │  │ Wed ▒▓█▓▒░▒▓▒░▒▓▒░▒▓█▓▒░▒▓▒░▒▓▒░▒▓█▓▒▓█▓▒░▒▓▒░▒▓▒░▒▓█▓▒░▓│  │
│     │  Thu, Nov 19 · ● 14:32  │  │     ░▒▓▒░▒▓▒░▒▓▒░▒▓▒░▒▓▒░▒▓▒░▒▓▒░▒▓▒░▒▓▒░▒▓▒░▒▓▒░▒▓▒░▒▓▒░│  │
│     │         [Refresh]       │  │ Fri ▒▓▒░▒▓█▓▒░▒▓▒░▒▓▒░▒▓█▓▒░▒▓▒░▒▓▒▓▒▓▒░▒▓█▓▒░▒▓▒░▒▓▒░▒▓█│  │
│     │                         │  │     ░░▒░░▒▓▒░░▒░░▒▓▒░░▒░░▒▓▒░░▒░░▒▓▒░░▒░░▒▓▒░░▒░░▒▓▒░░▒░░│  │
│     │   ← Brand Tile (332px)  │  │     ░░░░░░▒░░░░░░▒░░░░░░▒░░░░░░▒░░░░░░▒░░░░░░▒░░░░░░▒░░░░│  │
│     │   微妙顶部微光 + 大 Logo │  │                                                          │  │
│     │                         │  │ 48.2M tokens · $64.28 (365d)         Less ░ ▒ ▓ ▓ █ More │  │
│     └─────────────────────────┘  └──────────────────────────────────────────────────────────┘  │
│      ◄──────── 332px ────────► 14 ◄─────────────────────── 774px ──────────────────────────►   │
│                 (↕ 14px 咬合槽，左竖缝 332px 上下严格对齐)                                       │
│     ┌─────────────────────────┐  ┌────────────────────────────────┐  ┌──────────────────────┐  │
│     │ Usage           [7d|30d]│  │ Todo          4 today · 1 over │  │ Settings   ● Healthy │  │
│     │                         │  │                                │  │                      │  │
│     │ $9.42         3.4M      │  │ [P0] Fix tooltip clipping  ovd │  │ Model  claude-sonnet │  │
│     │ SPEND         TOKENS    │  │ ────────────────────────────── │  │ ──────────────────── │  │
│     │                         │  │ [P1] Sync cache hit rate   tdy │  │ Prov     3/5 · 19 md │  │
│     │ ─────────────────────── │  │ ────────────────────────────── │  │ ──────────────────── │  │
│     │ Requests     128 · 72%  │  │ [P1] Review home bento PR  tdy │  │ MCP   ● 3 rdy · 1!   │  │
│     │ Top model   claude-s…   │  │ ────────────────────────────── │  │ ──────────────────── │  │
│     │                         │  │ [P2] Clean unused css      tdy │  │ Sandbox  Write · 10s │  │
│     │                         │  │ 7d completion · 11 / 18 (61%)  │  │                      │  │
│     └─────────────────────────┘  └────────────────────────────────┘  └──────────────────────┘  │
│      ◄──────── 332px ────────► 14 ◄─────────── 442px ────────────► 14 ◄────── 318px ───────►   │
│                                                                                                │
│                                      (底部自适应呼吸留白 ~23%)                                  │
└────────────────────────────────────────────────────────────────────────────────────────────────┘
```

### 1.2 响应式退化草图

#### 平板 / 窄桌面（`721px ~ 1040px`）
- Bento 改为清晰的 **2 列对称网格**（`1fr 1fr`）：
  - Row 1 左 `Brand` + 右 `Usage`（高度齐平）；
  - Row 2 通栏 `Activity Heatmap`（跨 2 列，宽裕铺开 52 周）；
  - Row 3 左 `Todo` + 右 `Settings`（等高收尾）。

```text
┌─────────────────────┐  ┌─────────────────────┐
│    [Pixel Logo]     │  │ Usage       [7d|30d]│
│       lx-tui        │  │ $9.42        3.4M   │
│  Thu, Nov 19 · ●    │  │ 128 req · 72% cache │
└─────────────────────┘  └─────────────────────┘
┌──────────────────────────────────────────────┐
│ Activity (52w 跨全宽铺开)   [Tokens|Requests] │
│ ░░░░▒▒▓▓██▓▓▒▒░░░░▒▒▓▓██▓▓▒▒░░░░▒▒▓▓██▓▓▒▒░░ │
└──────────────────────────────────────────────┘
┌─────────────────────┐  ┌─────────────────────┐
│ Todo    4·2·1 over  │  │ Settings  ● Healthy │
│ [P0] Fix tooltip…   │  │ Model  claude-son…  │
│ [P1] Sync cache…    │  │ Prov   3/5 · 19 md  │
│ [P1] Review PR…     │  │ MCP   ● 3 rdy · 1!  │
└─────────────────────┘  └─────────────────────┘
```

#### 移动端 / 超窄窗口（`<= 720px`）
- 退化为单列 `1fr`，顺序为：`Brand`（横向紧凑版：左 Logo 右标题/日期）→ `Activity Heatmap`（卡片内横向平滑滚动）→ `Usage` → `Todo` → `Settings`。

---

## 2. 页面占比、尺寸与排版规范

### 2.1 空间占比预算（以 `1440 × 900` 视口、`860px` 可用高度为基准）

| 区域 | 宽度 / 栏位占比 | 目标高度 | 占可视区高度比 | 设计目的 |
|---|---|---|---|---|
| **左右画布留白** | 左右各 `(1440 - 1120) / 2 = 160px`（横宽留白 ~22%） | — | — | Bento 矩形居中悬浮，边界利落 |
| **上下自适应留白** | — | 顶部与底部各 ~163px（`margin: auto 0` 均分剩余空间） | ~38% | 极致克制的留白美学；矮屏（如 720px）自动收缩至 `24px` 边距，依然一屏完整 |
| **Row 1（共 `264px`）** | `Brand` `6/20`（326px · 30%）+ 槽 14px + `Heatmap` `14/20`（780px · 70%） | **264px** | ~31% | 左品牌雕塑锚点 + 右全年使用热力图，横向咬合消灭纵向浪费 |
| **行间咬合槽** | — | **14px** | ~1.6% | 与列间距严格相等（`14px × 14px` 正交网格） |
| **Row 2（共 `256px`）** | `Usage` `6/20`（326px · 30%）+ `Todo` `8/20`（440px · 40%）+ `Settings` `6/20`（326px · 30%） | **256px** | ~30% | `Usage` 左缝精准对齐 `Brand`；`Todo` 享有 440px 黄金宽度展示任务全文；`Settings` 紧凑收尾 |
| **Bento 总尺寸** | **`max-width: 1120px`** | **~534px** | **~62%** | **一屏居中、零滚动条、视觉密度恰到好处** |

### 2.2 热力图在 `780px` 右上 Bento 卡中的精确几何计算

- 卡片外宽 `780px`，左右内边距各 `20px` → 内部净宽 **`740px`**。
- SVG 参数：`leftPad = 26px`（放右对齐 `Mon / Wed / Fri`），`topPad = 16px`（放月份 `Jan..Dec`），单格 `cell = 10px`，间距 `gap = 3px`（步长 `step = 13px`），圆角 `rx = 2.5`。
- 53 列总宽：`26 + 53 × 13 + 3 = 718px <= 740px` —— **桌面端 53 周完整铺满无截断、零横向滚动条**。
- 7 行总高：`16 + 7 × 13 + 3 = 110px`；卡片实际总高 `264px` 由左侧 Brand 卡的 Logo + 标题 + 三行元信息决定，两侧等高齐平。

### 2.3 元素对齐方式明细

| 卡片 | 元素 | 水平对齐 | 垂直对齐 | 排版细节 |
|---|---|---|---|---|
| **Brand Tile** (`326px`) | Pixel Logo（`112×78px`）+ `lx-tui` | 卡片内严格水平居中 | 上半区居中浮悬（`margin: auto 0`） | 顶部叠加一层极微妙的径向环境光（仅 5% 透明度白/翠绿微光），赋予品牌主卡雕塑质感 |
| **Brand Tile** 底部 | 日期 + 状态点/时间 + 刷新 | 居中水平排列，点号 `·` 分隔 | 自然贴紧卡底，与右侧热力图底部图例对齐 | `Refresh` 为无边框文字按钮，平时 `var(--muted)`，hover 提亮至 `var(--text)` |
| **Activity Tile** (`780px`) | 头部 / SVG / 底部 | 头底两端对齐（`space-between`），SVG 宽度 `100%` | 头部居中基线，SVG 垂直居中，底部贴底 | 头部左：`Activity` + `142 active · 8d streak`；右：`Tokens \| Requests` 胶囊切换；底部左：365d 总计；右：`Less ░░░░░ More` |
| **Usage Tile** (`326px`) | 主指标区 + 2 行明细 | 主指标 2 列等分左对齐（Spend / Tokens）；明细行两端对齐 | 顶部标题行与 Todo/Settings 标题同一水平线；明细行用 `margin-top: auto` 沉底对齐 | `Spend` 与 `Tokens` 使用 `26px / 600 / tabular-nums` 强视觉对比；下方 1px 细线隔开 `Requests`（含缓存命中率）与 `Top model`（截断 + `title` 悬停全名） |
| **Todo Tile** (`440px`) | 头部 + 4 条清单 + 底部完成率 | 头部左标题右计数；每行 `grid: auto minmax(0, 1fr) auto`；完成率左对齐 | 行间 1px 极淡分隔线，底部完成率 `margin-top: auto` 贴底 | 最多展示 **4 条** 高优今日/逾期任务（得益于 440px 宽栏，单行可展示约 38 字符不局促），整行可点击直达 `#/todo` 搜索定位 |
| **Settings Tile** (`326px`) | 头部 + 4 行键值 | 头部左 `Settings` 右健康状态微标；4 行全部左键右值（`space-between`） | 4 行均匀垂直撑开（`flex: 1`）并由 1px 细线分隔 | `Model`、`Providers`、`MCP`（前缀 6px 语义状态点）、`Sandbox`（模式 + Skills 数）四行齐整，零多余进度条 |

### 2.4 字号与字重层级（Typography Scale）

| 角色 | 字号 | 字重 | 特性 | 使用元素 |
|---|---|---|---|---|
| **Primary Figure** | `26px` | `600` | `tabular-nums`, `letter-spacing: -.02em` | Usage 的 Spend（`$9.42`）、Tokens（`3.4M`） |
| **Brand Title** | `20px`（Glass `22px`） | `650` | `.06em`（Glass `-.01em`） | Brand 卡内的 `lx-tui` |
| **Card Title** | `13px` | `600` | `.01em` | `Activity` / `Usage` / `Todo` / `Settings` |
| **Body / KV Value** | `12px` | `500` / `400` | `tabular-nums` | Todo 文本、Settings 值、Usage 明细值 |
| **Meta / Axis** | `11px` | `400` | `tabular-nums` | 日期、热力图统计与图例、7d 完成率、分段按钮 |
| **Micro Tag** | `10px` | `600` | `.06em`, `uppercase` | `SPEND` / `TOKENS` 标签、`P0`/`P1` 徽章 |

---

## 3. 颜色搭配方案（黑曜石单色体系 + 单一翠绿视觉焦点）

全页严控色彩数量：**92% 黑白灰明度阶梯 + 唯一高识别度翠绿热力图 + 极小面积 6px 语义圆点**，杜绝“监控大屏式”五颜六色。

### 3.1 Default 主题（黑曜石暗黑极简 · `assets/home.css`）

| 视觉角色 | 色值 / 变量 | 应用位置 |
|---|---|---|
| **舞台背景** | `var(--bg)` `#111112` | `.home-shell` 底色 |
| **Bento 卡片表面** | `var(--panel)` `#161618` | 5 张 Bento 卡片统一表面 |
| **Brand 卡微光** | `radial-gradient(120% 80% at 50% 0%, rgba(255, 255, 255, .045), transparent 68%)` | 仅叠在 Brand 卡顶缘，突出主视觉雕塑感 |
| **卡片边框** | 默认 `var(--border)` `#232327` → hover `var(--border-strong)` `#323238` | 1px 锐利细边，清晰切割 Bento 网格 |
| **内部分隔线** | `rgba(255, 255, 255, .06)` | Usage / Todo / Settings 内部细分隔线 |
| **文字三级阶梯** | 主 `var(--text)` `#e8e8ea` · 次 `var(--muted)` `#94949c` · 弱 `var(--faint)` `#66666e` | 强层次数字与低调标签对比 |
| **热力图 5 级翠绿** | `lv-0: #1c1c20` → `lv-1: #0e4429` → `lv-2: #006d32` → `lv-3: #26a641` → `lv-4: #39d353` | 唯一大面积色彩焦点；格子描边 `rgba(255,255,255,.045)` |
| **克制语义微标** | 绿 `var(--ok)` `#4ade80` · 黄 `var(--warn)` `#facc15` · 红 `var(--err)` `#f87171` | 仅限 6px 状态点（Brand 更新点、Settings/MCP 健康点）、`P0/P1` 细框、`Overdue > 0` 文字 |

### 3.2 Glass 主题（液态玻璃 · `assets/theme.css`）

| 视觉角色 | `html[data-theme="glass"]` 覆盖策略 | 效果说明 |
|---|---|---|
| **5 张 Bento 卡片** | `border-radius: 20px` + `background: var(--panel)` + `backdrop-filter: blur(var(--glass-blur)) saturate(165%)` + `box-shadow: var(--glass-rim)` | 5 块同圆角通透磨砂玻璃砖拼合，极具 Apple 质感 |
| **Brand 卡微光** | `radial-gradient(120% 90% at 50% 0%, rgba(135, 215, 255, .10), rgba(255, 175, 215, .04) 45%, transparent 72%)` | 与像素 Logo 的冰蓝 `#87d7ff` / 粉 `#ffafd7` 呼应，高级但不浮夸 |
| **卡片悬停** | 边框柔亮至 `rgba(255, 255, 255, .20)` + 柔光阴影（无位移抖动） | 沉稳精密的玻璃砖交互反馈 |
| **热力图 5 级半透翠绿** | `lv-0: rgba(255,255,255,.06)` → `lv-1: rgba(52,211,153,.24)` → `lv-2: .46` → `lv-3: .72` → `lv-4: #34d399` | 透出玻璃底色，高档通透 |
| **分段胶囊** | 自动沿用 `web.js` 的 `.range-group` + `.seg-pill` 弹簧滑动高亮 | `Tokens/Requests` 与 `7d/30d` 丝滑过渡 |

---

## 4. 关键实现结构与代码瘦身清单

### 4.1 关键 CSS 网格骨架（`assets/home.css`）

```css
.home-shell {
  height: 100%;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  padding: 28px 24px;
}

/* 高屏垂直居中，矮屏自动贴顶滚动；严格 12 栏非对称咬合 Bento。 */
.home-bento {
  margin: auto 0;
  width: min(1120px, 100%);
  display: grid;
  grid-template-columns: repeat(20, minmax(0, 1fr));
  gap: 14px;
}

/* Row 1: Brand 6/20 (30%, ~332px) | Activity 14/20 (70%, ~774px) */
.home-tile-brand    { grid-column: span 6; }
.home-tile-activity { grid-column: span 14; }

/* Row 2: Usage 6/20 (左缝严格对齐 Brand!) | Todo 8/20 (40%, 黄金宽栏) | Settings 6/20 (30%) */
.home-tile-usage    { grid-column: span 6; }
.home-tile-todo     { grid-column: span 8; }
.home-tile-settings { grid-column: span 6; }

@media (max-width: 1040px) {
  .home-bento { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  .home-tile-brand    { grid-column: span 1; order: 1; }
  .home-tile-usage    { grid-column: span 1; order: 2; }
  .home-tile-activity { grid-column: span 2; order: 3; }
  .home-tile-todo     { grid-column: span 1; order: 4; }
  .home-tile-settings { grid-column: span 1; order: 5; }
}

@media (max-width: 720px) {
  .home-shell { padding: 16px 14px 28px; }
  .home-bento { grid-template-columns: 1fr; }
  .home-tile-brand,
  .home-tile-activity,
  .home-tile-usage,
  .home-tile-todo,
  .home-tile-settings { grid-column: span 1; order: initial; }
}
```

> **20 栏整数网格的巧思**：使用 `repeat(20, minmax(0, 1fr))` 可以用纯整数 `span 6 + span 14 = 20` 和 `span 6 + span 8 + span 6 = 20` 精确表达 `30% / 70%` 与 `30% / 40% / 30%`，让 Brand 卡右边缘与 Usage 卡右边缘达到**亚像素级严格垂直对齐**，零 `subgrid` 兼容隐患！

### 4.2 变更文件与代码瘦身预算

| 文件 | 变更说明 | 目标行数 |
|---|---|---|
| `assets/web.html` | 重构 `#view-home` 为 `.home-bento` 5 块 Bento 卡片（Brand / Activity / Usage / Todo / Settings），保留大像素 Logo、移除 v1 顶部栏与冗余图表容器 | 精简 ~50 行 |
| `assets/home.css` | 瘦身重写（763 行 → 532 行）：20 栏非对称 Bento 网格、Brand 微光卡、紧凑热力图令牌、大字指标与细线键值行、自包含 tooltip 与局部骨架 | 532 行 |
| `assets/home_charts.js` | 瘦身重写（501 行 → 204 行）：仅保留紧凑 52 周热力图 SVG（`cell=10, gap=3, viewBox="0 0 718 110"`）与分位数 5 级色阶、悬停 tooltip、点击跳 Usage | 204 行 |
| `assets/home.js` | 瘦身重写（423 行 → 343 行）：保留 `/api/home` 聚合拉取、`Tokens/Requests` & `7d/30d` 切换、首屏骨架与刷新态、点击热力图跳 Usage、点击 Todo（最多 4 条）跳 Todo | 343 行 |
| `assets/theme.css` | 更新 `html[data-theme="glass"]` Home 区块：5 块 20px 磨砂玻璃砖 + Brand 冰蓝粉微光 + 半透翠绿热力图 + `prefers-reduced-motion` | 精简 ~30 行 |
| `src/settings/service/tests.rs` | 同步更新 `#view-home`、`/home.css`、`/home_charts.js` 静态契约断言（验证 `home-bento`、`home-logo`、无跳转卡、无多余图表） | 局部更新 |

---

## 5. 验收标准

1. **视觉新颖且一屏完整**：桌面端呈现 `20` 栏瑞士非对称 Bento 矩形（上排 `6:14` Brand 大 Logo 卡 + 52 周热力图；下排 `6:8:6` Usage + Todo 宽卡 + Settings），左竖缝上下严格对齐，总高 ~474px 居中悬浮于视口中央，无顶部多余工具条、无跳转卡片。
2. **极简克制**：全页仅热力图 1 张图表；53 周在右上 774px 卡片内零滚动完整铺开；其余 3 卡用大号数字、细分隔线与 6px 语义点呈现核心信息。
3. **交互完整**：支持热力图 `Tokens / Requests` 切换、悬停明细、点击活跃日直达 `#/usage` 单日视图；支持 Usage `7d / 30d` 切换；支持 Todo 点击最多 4 条高优任务直达 `#/todo` 定位；Brand 卡底部支持一键 `Refresh`。
4. **双主题与全量检查通过**：Default 与 Glass 主题视觉高级克制，全英文文案，无 `.innerHTML`，`cargo test --test web_assets`、`cargo test --lib settings::service::`、`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check` 全部通过。

# Web 控制台首页极简重构与使用热力图 — 执行任务清单（v3 瑞士非对称 Bento 版）

> 状态：**已完成（工作区 `.worktrees/web-home-dashboard`，分支 `feature/web-home-dashboard`，待用户浏览器确认后合并）**
> 设计依据：[design.md](design.md)
> 阶段划分：P0（已保留后端基线）→ P1（`web.html` 与 `home.css` 20 栏瑞士非对称 Bento 布局）→ P2（`home_charts.js` 与 `home.js` 瘦身重构）→ P3（`theme.css` Glass 玻璃砖精修与测试更新）→ P4（精确校验并询问是否合并）。

---

## P0. 已保留基线（无需修改）

- [x] `GET /api/home?usageRange=7d|30d` 只读脱敏聚合接口（`src/settings/service/home.rs`）及 4 个子服务只读快照已完成并提交（`09d84fa8`）。
- [x] `src/settings/service/home/tests.rs` 与 `src/db/usage/tests.rs` 单元测试已通过并提交（`7acc232b`）。
- [x] `assets/usage.js` 的 `usageFocusDateFromHome(dateKey)` 与 `assets/web.js` 的视图样式隔离及切页 tooltip 清理逻辑已完成并保留。
- [x] 用户已确认 v3 草图、占比、对齐方式与配色方案，授权在 `.worktrees/web-home-dashboard` 执行 P1–P4。

---

## P1. 重构 `assets/web.html` 与 `assets/home.css`（20 栏非对称 Bento 网格）

- [x] **重写 `assets/web.html` 的 `#view-home`**：
  - 移除 v1 的全宽 `.home-topbar` 与冗余图表容器；
  - 采用 `.home-bento` 5 块咬合卡片结构：
    1. `.home-tile-brand`（`span 6`）：保留居中像素大 Logo（`#lx-logo-art`）+ `<h1>lx-tui</h1>` + 底部紧凑元信息（日期、状态点/更新时间/spinner、轻量 `Refresh` 按钮）；
    2. `.home-tile-activity`（`span 14`）：52 周热力图（标题 `Activity` + 活跃天数/连续天数 + `Tokens | Requests` 切换 + 底部 365d 总计 + 5 级图例）；
    3. `.home-tile-usage`（`span 6`）：标题 + `7d | 30d` 切换 + Spend / Tokens 双大数字 + 细线分隔 `Requests`（含缓存命中率）与 `Top model`；
    4. `.home-tile-todo`（`span 8`）：标题 + 紧凑计数（Today / Overdue）+ 最多 4 条高优待办列表 + 底部 7d 完成率；
    5. `.home-tile-settings`（`span 6`）：标题 + 健康状态微标 + `Model` / `Providers` / `MCP`（带 6px 状态圆点）/ `Sandbox` 4 行键值。
- [x] **瘦身重写 `assets/home.css`（532 行）**：
  - 实现 `repeat(20, minmax(0, 1fr))` 咬合网格（`max-width: 1120px`、`gap: 14px`、高屏 `margin: auto 0` 垂直居中）；
  - Brand 卡顶部微妙径向微光与像素 Logo 锐利渲染；
  - 翠绿 5 级热力图令牌 `--home-heat-0..4` 与紧凑格子样式；
  - 大号 `26px` 等宽主数字、细分隔线键值行、Todo 4 行焦点列表、自包含 `.chart-tooltip` / `.range-group` 与 5 块同尺寸局部骨架；
  - 响应式断点：`<= 1040px` 退化为 2 列（Brand+Usage → 通栏 Activity → Todo+Settings），`<= 720px` 退化为单列。
- [x] 完成 P1 后随本次前端重构一并提交。

---

## P2. 瘦身 `assets/home_charts.js` 与 `assets/home.js`

- [x] **精简 `assets/home_charts.js`（204 行）**：
  - 彻底移除 v1 冗余图表函数（趋势包装、Top 5 模型条、Todo 环图、优先级条、MCP 分段条与覆盖率条）；
  - 打磨 `homeRenderHeatmap(host, heatmap, metric, onSelectDay)`：`cell=10, gap=3, rx=2.5, leftPad=26, topPad=16`（`viewBox="0 0 718 110"`），在 774px 右上卡中零滚动完整展示 53 周；保留分位数 5 级分档、悬停 `#chart-tooltip`、点击与键盘 `Enter`/`Space` 跳 `#/usage` 单日视图。
- [x] **精简 `assets/home.js`（343 行）**：
  - 保留 `homeState`、`initHomeView`、`loadHomeDashboard`、`requestSeq` 竞态保护、热力图 + Todo 局部骨架与静默刷新 spinner；
  - 重写 `homeRenderUsage`、`homeRenderTodo`（最多 4 条高优任务，点击直达 `#/todo` 定位）、`homeRenderSettings`（健康徽章 + 4 行极简键值）；保留热力图 `Tokens/Requests` 纯前端切换与 `7d/30d` 切换。
- [x] 完成 P2 后随本次前端重构一并提交。

---

## P3. 适配 Glass 玻璃砖主题与更新自动化测试

- [x] **精修 `assets/theme.css` 的 `html[data-theme="glass"]` Home 区块**：
  - 为 5 块 Bento 卡片提供 `20px` 圆角磨砂玻璃质感、Brand 卡冰蓝/粉呼应微光、半透翠绿热力图令牌与无边框胶囊刷新按钮；
  - 清理 v1 已删除类名的残留规则，保留 `prefers-reduced-motion` 兜底。
- [x] **同步更新 `src/settings/service/tests.rs` 与 `docs/standards/html-assets.md`**：
  - 更新 Home 视图断言：确认存在 `home-bento`、`home-logo`、`home-heatmap-wrap`、`home-tile-usage`、`home-tile-todo`、`home-tile-settings`，确认不存在跳转卡片与已删除的冗余图表容器；
  - 更新 `docs/standards/html-assets.md` 中 `home.css` / `home_charts.js` / `home.js` 的描述。
- [x] 完成 P3 后随本次前端重构一并提交。

---

## P4. 精确校验与合并确认

- [x] 运行受影响范围精确校验（使用 `rtk`）：
  - `rtk cargo test --test web_assets`
  - `rtk cargo test --lib settings::service::`
  - `rtk cargo test --lib db::usage::`
  - `rtk cargo clippy --all-targets -- -D warnings`
  - `rtk cargo fmt --check`
- [x] 核对所有修改文件行数（`home.css` 532 / `home_charts.js` 204 / `home.js` 343，均远低于 1000 行）与全英文 UI 文案，提交最终收口后询问用户是否合并 `feature/web-home-dashboard` 到 `dev`。

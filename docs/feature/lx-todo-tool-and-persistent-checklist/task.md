# Task

- [x] 全链路更名 `update_plan` → `update_todo`，保留旧历史解析/渲染/Hook/运行时豁免兼容，Prompt 升版 `lx-37`
- [x] 历史 Todo 卡片顶部连续已完成项折叠（连续 ≥ 3 条折叠、`… N completed` ↔ `collapse` 原位切换且仅首行可点、后续及穿插条目按原序全量展示、单条最多 2 行 `…` 截断、空清单 `Todo cleared`）
- [x] 不新增输入框上方常驻 Todo 区与全局快捷键/开关（仅卡片内首行摘要响应点击）
- [x] 折叠/2 行截断/极窄宽渲染测试、单卡与快照组点击测试、旧记录与 Hook 双向兼容测试
- [x] 更新 UI 文案、Skill 手册、standards 文档与 review 修复项

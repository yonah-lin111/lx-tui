//! 工具步骤 UI 摘要：从调用参数与工具结果 JSON 抽取路径、行范围、增删计数与命中数。

use crate::chat::events::MAX_SUMMARY_CHARS;

/// 工具步骤的 UI 摘要：只装路径/行范围/计数，**不装**完整文件内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSummary {
    /// 目标路径（相对/绝对按模型给出的形式，超长按 [`MAX_SUMMARY_CHARS`] 截断）。
    pub path: Option<String>,
    /// 1-based 起止行（`read` 类工具的行范围）。
    ///
    /// **唯一权威来源是结果体的 `start_line`/`end_line`**（见 [`ToolSummary::absorb_result_json`]）；
    /// 参数侧的 `offset`/`limit` 只有在两者都给全时才是兜底值（见 [`ToolSummary::from_arguments`]）。
    pub range: Option<(usize, usize)>,
    /// 新增行数。
    pub added: Option<usize>,
    /// 删除行数。
    pub removed: Option<usize>,
    /// 命中条目数（**只用于 `search`**；目录读取的条目数不再冒充命中数）。
    pub matches: Option<usize>,
    /// `search` 的搜索模式（**只来自调用参数**，结果体里没有）。
    ///
    /// 它是搜索行唯一有意义的「对什么搜」，没有它界面只剩一个「3 matches」的裸计数；
    /// 因此必须进摘要、并在结算/重载两条路径上都不被覆盖丢失。
    pub pattern: Option<String>,
    /// `read` 的结果种类（文件 / 目录）。
    ///
    /// **只来自结果体**（`to_summary` 的 `kind` 字段 / 落库 JSON 的 `"kind"`）；
    /// pending/running 或旧历史为 None，标题回退为 `Read`，绝不按路径猜。
    pub read_kind: Option<crate::chat::tools::ReadKind>,
    /// `read` **实际读到的行数**（`end_line - start_line + 1`，只来自结果体）。
    ///
    /// 与 [`Self::total_lines`]（文件总行数 / 目录条目数）是两件不同的事：UI 的
    /// `(N lines)` 只用本字段，绝不用总行数兜底（否则 `12-40 (1000 lines)` 会被读成
    /// 「读了 1000 行」）。
    pub read_lines: Option<usize>,
    /// 文件总行数（目录读取时为条目数）。
    pub total_lines: Option<usize>,
    /// 内容是否被截断（必须显式告知用户）。
    pub truncated: bool,
    /// `edit` 是否有 hunk 应用后内容与原文相同（无实际变更）。
    ///
    /// 语义见设计 §20.2：本次补丁里至少有一个 hunk「应用了但内容没变」。结果体 JSON
    /// 带 `"partial"`，重载路径从这里补；UI 在 `edit`/`write` 的详情行尾部显示
    /// `· partial`。其它工具恒为 false。
    pub partial: bool,
    /// 增删计数是否已知（旧内容不可解码时为 false，added/removed 不得当事实展示）。
    pub counts_known: bool,
    /// 计数是否来自超限输入的线性简化脚本。
    pub simplified: bool,
    /// 因元数据超限而未保存摘要的文件数（> 0 时 UI 显示省略提示）。
    pub omitted_files: usize,
}

impl Default for ToolSummary {
    /// `counts_known` 默认 true：旧结果与非文件工具都按已知处理。
    fn default() -> Self {
        Self {
            path: None,
            range: None,
            added: None,
            removed: None,
            matches: None,
            pattern: None,
            read_kind: None,
            read_lines: None,
            total_lines: None,
            truncated: false,
            partial: false,
            counts_known: true,
            simplified: false,
            omitted_files: 0,
        }
    }
}

impl ToolSummary {
    /// 从参数 JSON 提取最小摘要（路径 + `search` 模式 + `read` 行范围兜底）。
    ///
    /// 只读参数，不执行任何 IO；执行结果（增删计数/命中数/实际行数/截断）由工具执行层在
    /// 结算时补齐。参数不是 JSON 对象或没有可用字段时返回空摘要。
    ///
    /// **区间以结果体为准，参数侧只是兜底**：只有 `offset` 与 `limit` **同时**给出
    /// （且 `limit > 0`）时才推导 `Some((offset, offset + limit - 1))`；只有 `offset`
    /// 或只有 `limit` 时一律 `None`——单边参数推不出闭区间（旧的「只有 offset 塌成
    /// `(start, start)`」会把 12-1000 显示成 12-12）。
    pub fn from_arguments(arguments_json: &str) -> Self {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(arguments_json) else {
            return Self::default();
        };
        let path = value
            .get("path")
            .and_then(|path| path.as_str())
            .filter(|path| !path.is_empty())
            .map(truncate_summary);
        // `edit` 的参数是 patch 文本，没有 `path` 字段；从 `*** Update File:` 行
        // 取目标路径，否则工具行只剩方块与空 `└─`（重进会话尤其明显）。
        let path = path.or_else(|| patch_target(value.get("patch").and_then(|p| p.as_str())));
        // `search` 的 pattern 只存在于参数里（结果体不带），必须在这里取。
        let pattern = value
            .get("pattern")
            .and_then(|pattern| pattern.as_str())
            .filter(|pattern| !pattern.is_empty())
            .map(truncate_summary);
        let offset = value
            .get("offset")
            .and_then(|offset| offset.as_u64())
            .map(|offset| usize::try_from(offset).unwrap_or(usize::MAX));
        let limit = value
            .get("limit")
            .and_then(|limit| limit.as_u64())
            .map(|limit| usize::try_from(limit).unwrap_or(usize::MAX));
        // 只有 offset + limit 都给全才推得出闭区间（见方法文档）。
        let range = match (offset, limit) {
            (Some(offset), Some(limit)) if limit > 0 => {
                let start = offset.max(1);
                Some((start, start.saturating_add(limit).saturating_sub(1)))
            }
            _ => None,
        };
        Self {
            path,
            range,
            pattern,
            ..Self::default()
        }
    }

    /// 用**落库的结果体**补全摘要（历史重载路径）。
    ///
    /// 增删计数 / 命中数 / 实际行数与区间 / 截断标记只存在于结果体里；只靠
    /// [`Self::from_arguments`] 重建会让重进会话的工具行丢掉这些细节
    /// （旧 bug：写文件类操作重进 session 后只剩方块与空 `└─`）。
    ///
    /// 纯解析、无 IO。字段优先级：
    /// - **`range` / `read_lines` / `matches` / `added` / `removed` / `total_lines`**：
    ///   结果体已给出的值覆盖参数侧（区间与行数的唯一权威来源是结果体）；
    /// - **`path` / `pattern`**：参数侧已有则保留，结果体只填空缺。
    ///
    /// 结果体不是合法 JSON 时原样返回。
    pub fn absorb_result_json(mut self, result_json: Option<&str>) -> Self {
        let Some(result_json) = result_json else {
            return self;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(result_json) else {
            return self;
        };
        let number = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .map(|number| usize::try_from(number).unwrap_or(usize::MAX))
        };
        if self.path.is_none() {
            self.path = value
                .get("path")
                .or_else(|| value.get("current_time"))
                .and_then(|path| path.as_str())
                .filter(|path| !path.is_empty())
                .map(truncate_summary);
        }
        // `read` 的区间、实际行数与目标种类**只以结果体为准**（参数侧只是兜底，
        // 见 `from_arguments`）：结果体给了 `kind` 就按它的区间口径改写——
        // 空文件（`start_line == 0`）与目录读取（`start_line` 是条目序号）都没有行区间。
        // 这里必须清掉参数侧推导值，否则重载路径清空、实时路径留着，两条路不一致。
        let kind = value.get("kind").and_then(serde_json::Value::as_str);
        match kind {
            Some("file") => {
                self.read_kind = Some(crate::chat::tools::ReadKind::File);
                let start = number("start_line").unwrap_or(0);
                let end = number("end_line").unwrap_or(0);
                if start > 0 {
                    self.range = Some((start, end));
                    self.read_lines = Some(end.saturating_sub(start).saturating_add(1));
                } else {
                    self.range = None;
                    self.read_lines = None;
                }
            }
            Some("directory") => {
                self.read_kind = Some(crate::chat::tools::ReadKind::Directory);
                self.range = None;
                self.read_lines = None;
                // 目录条目数**不再映射成 `matches`**：那是搜索命中数的字段，
                // UI 也不显示目录条目数（只有路径）。
            }
            Some("image") => {
                self.read_kind = Some(crate::chat::tools::ReadKind::Image);
                self.range = None;
                self.read_lines = None;
            }
            _ => {}
        }
        // `search` 结果体带 matches 数组；`glob` 带 paths 数组。
        if self.matches.is_none() {
            if let Some(matches) = value.get("matches").and_then(|m| m.as_array()) {
                self.matches = Some(matches.len());
            } else if let Some(paths) = value.get("paths").and_then(|p| p.as_array()) {
                self.matches = Some(paths.len());
            }
        }
        // `edit` 的增删计数在 `changes` 数组里逐文件给，需要汇总；
        // `write` 则直接在顶层。两种形状都要认。
        if let Some(changes) = value.get("changes").and_then(|c| c.as_array()) {
            let sum = |key: &str| {
                changes
                    .iter()
                    .filter_map(|change| change.get(key).and_then(serde_json::Value::as_u64))
                    .fold(None::<usize>, |total, value| {
                        Some(total.unwrap_or(0) + usize::try_from(value).unwrap_or(usize::MAX))
                    })
            };
            if self.added.is_none() {
                self.added = sum("added");
            }
            if self.removed.is_none() {
                self.removed = sum("removed");
            }
            // 单文件补丁：路径也从 changes 里取（`edit` 的参数是 patch 文本，不含 path）。
            if self.path.is_none()
                && let Some(path) = changes
                    .first()
                    .and_then(|change| change.get("path"))
                    .and_then(|path| path.as_str())
                    .filter(|path| !path.is_empty())
            {
                self.path = Some(truncate_summary(path));
            }
        }
        if self.added.is_none() {
            self.added = number("added");
        }
        if self.removed.is_none() {
            self.removed = number("removed");
        }
        if self.total_lines.is_none() {
            self.total_lines = number("total_lines");
        }
        if value
            .get("truncated")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        {
            self.truncated = true;
        }
        // `edit` 的部分成功标记（`to_result_json` 的顶层 `"partial"`）。
        if value
            .get("partial")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        {
            self.partial = true;
        }
        // 调用总计是摘要的唯一权威来源：裁切后的 `changes` 前缀不能重新求和冒充总计。
        // 旧结果没有 `file_totals`，上面的逐项汇总保持原口径。
        if let Some(totals) = value.get("file_totals") {
            let known = !totals.get("added").is_some_and(serde_json::Value::is_null)
                && !totals
                    .get("removed")
                    .is_some_and(serde_json::Value::is_null);
            self.counts_known = known;
            self.added = if known {
                totals
                    .get("added")
                    .and_then(serde_json::Value::as_u64)
                    .map(|number| usize::try_from(number).unwrap_or(usize::MAX))
            } else {
                None
            };
            self.removed = if known {
                totals
                    .get("removed")
                    .and_then(serde_json::Value::as_u64)
                    .map(|number| usize::try_from(number).unwrap_or(usize::MAX))
            } else {
                None
            };
            self.simplified = totals
                .get("simplified")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            self.omitted_files = totals
                .get("omitted_files")
                .and_then(serde_json::Value::as_u64)
                .map_or(0, |number| usize::try_from(number).unwrap_or(usize::MAX));
        }
        // 不识别的文件结果没有计数标志：按已知处理（旧 JSON 兼容）。
        if let Some(known) = value
            .get("counts_known")
            .and_then(serde_json::Value::as_bool)
        {
            self.counts_known = known;
            if !known {
                // 未知必须清掉数字，不能因 None 而保留参数/前缀里的旧值。
                self.added = None;
                self.removed = None;
            }
        }
        if let Some(simplified) = value.get("simplified").and_then(serde_json::Value::as_bool) {
            self.simplified |= simplified;
        }
        self
    }

    /// 用**结果侧摘要**合并参数派生摘要（实时结算路径）。
    ///
    /// `self` 是 [`Self::from_arguments`] 的参数派生值，`result` 是
    /// `chat::tools::to_summary` 从执行结果算出的摘要。合并规则与重载路径
    /// （[`Self::absorb_result_json`]）**同一口径**，两条路径的产出必须逐字段相等：
    ///
    /// - 结果侧已给出的字段**优先覆盖**：`range` / `read_lines` / `matches` /
    ///   `added` / `removed` / `total_lines` / `truncated`；
    /// - `pattern` 与 `path` **参数侧优先**（`search` 的 pattern 只存在于参数里，
    ///   `edit` 的参数是 patch 文本、路径也可能比结果侧的更早可用），结果侧只填空缺。
    pub fn absorb_summary(mut self, result: &Self) -> Self {
        if self.path.is_none() {
            self.path.clone_from(&result.path);
        }
        if self.pattern.is_none() {
            self.pattern.clone_from(&result.pattern);
        }
        if result.read_kind.is_some() || result.total_lines.is_some() {
            self.range = result.range;
            self.read_lines = result.read_lines;
        }
        if let Some(total_lines) = result.total_lines {
            self.total_lines = Some(total_lines);
        }
        if result.matches.is_some() {
            self.matches = result.matches;
        }
        if result.read_kind.is_some() {
            self.read_kind = result.read_kind;
        }
        if result.added.is_some() {
            self.added = result.added;
        }
        if result.removed.is_some() {
            self.removed = result.removed;
        }
        self.truncated |= result.truncated;
        self.partial |= result.partial;
        self.counts_known = result.counts_known;
        if !result.counts_known {
            self.added = None;
            self.removed = None;
        }
        self.simplified |= result.simplified;
        self.omitted_files = result.omitted_files;
        self
    }

    /// 摘要是否**完全没有可展示信息**（所有字段为 None 且两个标志都为 false）。
    ///
    /// UI 用它决定是否把摘要挂到步骤上：`Some(空摘要)` 会让工具行画出孤立的空
    /// `└─`；调用方必须用 [`Self::is_empty`] 判空而不是手写字段 `||` 链——后者
    /// 新增字段时会被静默漏掉（P1-1 的回归温床）。
    pub fn is_empty(&self) -> bool {
        self.path.is_none()
            && self.range.is_none()
            && self.added.is_none()
            && self.removed.is_none()
            && self.matches.is_none()
            && self.pattern.is_none()
            && self.read_kind.is_none()
            && self.read_lines.is_none()
            && self.total_lines.is_none()
            && !self.truncated
            && !self.partial
            && self.omitted_files == 0
            && !self.simplified
    }
}

/// 从 `edit` 的 patch 文本里取第一个被修改文件的路径。
///
/// 只做**展示用**的轻量提取：找 `*** Update File: ` / `*** Add File: ` /
/// `*** Delete File: ` 之后到行尾的那段文本。不做补丁校验（校验在执行层）。
fn patch_target(patch: Option<&str>) -> Option<String> {
    const MARKERS: [&str; 3] = ["*** Update File: ", "*** Add File: ", "*** Delete File: "];
    let patch = patch?;
    patch.lines().find_map(|line| {
        MARKERS
            .iter()
            .find_map(|marker| line.strip_prefix(marker))
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(truncate_summary)
    })
}

/// 摘要单字段截断（按字符数，避免切断 UTF-8）。
pub(super) fn truncate_summary(value: &str) -> String {
    if value.chars().count() <= MAX_SUMMARY_CHARS {
        return value.to_string();
    }
    value.chars().take(MAX_SUMMARY_CHARS).collect()
}

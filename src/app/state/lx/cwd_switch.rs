//! 会话工作目录切换（`change_directory` / `/cd`）的纯状态：生效目录、已批准外部目录、
//! 切换时间线视图与展开状态管理。
//!
//! 只保存 UI 与决策需要的纯内存状态；DB 写入与重载经 `Effect` 交给持久化层。
//! `ui/` 只读本状态，渲染不修改它。

use std::path::{Path, PathBuf};

use super::slash::CdDiscoverySnapshot;
use crate::db::chat::{CwdSwitchRecord, CwdSwitchSource};

/// 一条工作目录切换提示的展示视图（独立时间线条目，模型上下文中以 `<system-update>` 注入）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CwdSwitchNoticeView {
    /// 切换记录 ID（展开状态以它定位）。
    pub id: String,
    /// 时间线序号（与消息、撤销提示、compact、模型/权限切换共用）。
    pub sequence: i64,
    pub from_cwd: String,
    pub to_cwd: String,
    /// 切换来源：`user`（用户手动 `/cd`）或 `tool`（Agent 调用 `change_directory`）。
    pub source: CwdSwitchSource,
    /// 注入的系统提示词文本（展开后显示）。
    pub injected_prompt: String,
    /// 创建时刻（UTC 毫秒）。
    pub created_at_ms: i64,
}

impl CwdSwitchNoticeView {
    /// 从持久化记录构造。
    pub fn from_record(record: &CwdSwitchRecord) -> Self {
        Self::from(record)
    }

    /// 投影回持久化记录（供上下文装配统一读取）。
    pub fn to_record(&self) -> CwdSwitchRecord {
        CwdSwitchRecord {
            id: self.id.clone(),
            sequence: self.sequence,
            from_cwd: self.from_cwd.clone(),
            to_cwd: self.to_cwd.clone(),
            source: self.source,
            injected_prompt: self.injected_prompt.clone(),
            created_at_ms: self.created_at_ms,
        }
    }

    /// 源目录展示路径（`$HOME` 缩写为 `~`）。
    pub fn abbreviated_from(&self) -> String {
        crate::chat::tools::cwd::abbreviate_home(std::path::Path::new(&self.from_cwd))
    }

    /// 目标目录展示路径（`$HOME` 缩写为 `~`）。
    pub fn abbreviated_to(&self) -> String {
        crate::chat::tools::cwd::abbreviate_home(std::path::Path::new(&self.to_cwd))
    }

    /// 展开/摘要单条切换前后跃迁描述。
    pub fn transition_line(&self) -> String {
        crate::ui::text::cwd_switch_transition(&self.abbreviated_from(), &self.abbreviated_to())
    }
}

impl From<&CwdSwitchRecord> for CwdSwitchNoticeView {
    fn from(record: &CwdSwitchRecord) -> Self {
        Self {
            id: record.id.clone(),
            sequence: record.sequence,
            from_cwd: record.from_cwd.clone(),
            to_cwd: record.to_cwd.clone(),
            source: record.source,
            injected_prompt: record.injected_prompt.clone(),
            created_at_ms: record.created_at_ms,
        }
    }
}

impl From<CwdSwitchRecord> for CwdSwitchNoticeView {
    fn from(record: CwdSwitchRecord) -> Self {
        Self {
            id: record.id,
            sequence: record.sequence,
            from_cwd: record.from_cwd,
            to_cwd: record.to_cwd,
            source: record.source,
            injected_prompt: record.injected_prompt,
            created_at_ms: record.created_at_ms,
        }
    }
}

/// 单个窗格持有的工作目录切换状态（随会话重置）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LxCwdSwitch {
    /// 当前会话 Agent 生效的工作目录覆盖（`None` = 跟随工作区启动目录）。
    pub active_cwd: Option<PathBuf>,
    /// 用户通过 `/cd` 设置的 `@` 命令面板根目录覆盖（`None` = 跟随工作区启动目录）。
    /// Agent 自身调用 `change_directory` 不修改此字段。
    pub mention_cwd: Option<PathBuf>,
    /// 窗格启动目录镜像（由状态同步填充，供纯渲染层在 `active_cwd == None` 时显示真实启动路径）。
    pub startup_cwd: Option<PathBuf>,
    /// 本会话 `/cd` 固定项目起点（来自 `agent_session.cd_project_cwd` 或兼容回退；普通 `/cd` 不改变，仅 `/move` 更新）。
    pub cd_project_cwd: Option<PathBuf>,
    /// `/cd` 面板异步工作树发现代次（打开、关闭、重置、`/move` 时递增；过滤词变化不递增）。
    pub cd_panel_generation: u64,
    /// 最近一次有效的同起点工作树发现快照（用于 Git 查询失败时的保守降级）。
    pub cd_discovery_cache: Option<CdDiscoverySnapshot>,
    /// 本会话已批准自动放行的外部目录列表（按规范化路径语义去重；切档/重置时清空）。
    pub approved_external_dirs: Vec<PathBuf>,
    /// 按 `sequence` 升序排列的工作目录切换记录。
    pub switches: Vec<CwdSwitchNoticeView>,
    /// 已展开的切换记录 ID 集合（默认全部折叠）。
    pub expanded: Vec<String>,
    /// 本会话纯内存目录访问栈（补足草稿态 / 0 消息 `/cd` 不写 `agent_cwd_switch` 表的记录）；
    /// 按访问先后升序追加，`reset()` 清空。
    pub draft_history: Vec<PathBuf>,
}

impl LxCwdSwitch {
    /// 空引用（子 agent 详情视图无独立目录切换时间线时借用）。
    pub const EMPTY: Self = Self {
        active_cwd: None,
        mention_cwd: None,
        startup_cwd: None,
        cd_project_cwd: None,
        cd_panel_generation: 0,
        cd_discovery_cache: None,
        approved_external_dirs: Vec::new(),
        switches: Vec::new(),
        expanded: Vec::new(),
        draft_history: Vec::new(),
    };

    /// 旧库缺少 `cd_project_cwd` 时的兼容推导（design §3.2.1）：
    /// 1. 最近一次有效 `Move.to_cwd`；
    /// 2. 其次最早一条切换记录的可证实 `from_cwd`；
    /// 3. 最后回退恢复窗格的启动路径（绝不从最后一次 `Tool.to_cwd` 猜起点）。
    pub fn fallback_legacy_project_cwd(
        records: &[CwdSwitchRecord],
        pane_startup_cwd: Option<&Path>,
    ) -> Option<PathBuf> {
        if let Some(moved) = records
            .iter()
            .rev()
            .find(|r| r.source == CwdSwitchSource::Move && !r.to_cwd.trim().is_empty())
        {
            return Some(PathBuf::from(&moved.to_cwd));
        }
        if let Some(first_from) = records
            .iter()
            .find(|r| !r.from_cwd.trim().is_empty())
            .map(|r| PathBuf::from(&r.from_cwd))
        {
            return Some(first_from);
        }
        pane_startup_cwd
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
    }

    /// 逆序提取每个目标目录最近一次**实际切入**（`from != to`）的操作来源。
    ///
    /// 只把 `source` 赋给 `to_cwd`；`from_cwd`、启动项、单纯发现的工作树根与 `mention_cwd` 不凭空获得来源；
    /// 仅对齐 `@` 根（`from == to`）的空切换不覆盖先前的真实来源。
    pub fn last_arrival_sources(&self) -> Vec<(PathBuf, CwdSwitchSource)> {
        let mut arrivals: Vec<(PathBuf, CwdSwitchSource)> = Vec::new();
        for notice in self.switches.iter().rev() {
            let from = Path::new(&notice.from_cwd);
            let to = Path::new(&notice.to_cwd);
            if to.as_os_str().is_empty() || crate::chat::tools::cwd::paths_same(from, to) {
                continue;
            }
            if !arrivals
                .iter()
                .any(|(existing, _)| crate::chat::tools::cwd::paths_same(existing, to))
            {
                arrivals.push((to.to_path_buf(), notice.source));
            }
        }
        arrivals
    }

    /// 递增 `/cd` 面板发现代次并返回新代次。
    pub fn bump_cd_panel_generation(&mut self) -> u64 {
        self.cd_panel_generation = self.cd_panel_generation.wrapping_add(1);
        self.cd_panel_generation
    }

    /// 从持久化切换记录中提取最近一次用户手动 `/cd` 或 `/move` 设定的目标目录。
    pub fn latest_user_switch_cwd(records: &[CwdSwitchRecord]) -> Option<PathBuf> {
        records
            .iter()
            .rev()
            .find(|record| matches!(record.source, CwdSwitchSource::User | CwdSwitchSource::Move))
            .map(|record| PathBuf::from(&record.to_cwd))
    }

    /// 从持久化切换记录与会话生效目录推算用户通过 `/cd` 或 `/move` 设定的 `@` 根目录（纯函数，无磁盘 IO）：
    /// 1. 优先取最近一次 `CwdSwitchSource::User` 或 `CwdSwitchSource::Move` 记录的 `to_cwd`；
    /// 2. 否则若切换记录为空（草稿态 / 零消息 `/cd` 不插 `agent_cwd_switch` 行，仅写 `agent_session.cwd`），
    ///    回退 `effective_cwd`；
    /// 3. 否则若首条记录不是 `User` / `Move`（草稿态 `/cd` 后首次由 Agent `change_directory` 产生记录），
    ///    回退首条记录的 `from_cwd`（即草稿态 `/cd` 设定的起始目录）。
    ///
    /// 调用方（IO/事件层）需对返回值执行 `.is_dir()` 校验并相对 `startup_cwd` 归一化。
    pub fn persisted_mention_cwd(
        records: &[CwdSwitchRecord],
        effective_cwd: Option<&Path>,
    ) -> Option<PathBuf> {
        if let Some(user_cwd) = Self::latest_user_switch_cwd(records) {
            return Some(user_cwd);
        }
        if records.is_empty() {
            return effective_cwd
                .filter(|dir| !dir.as_os_str().is_empty())
                .map(Path::to_path_buf);
        }
        (!matches!(
            records[0].source,
            CwdSwitchSource::User | CwdSwitchSource::Move
        ) && !records[0].from_cwd.trim().is_empty())
        .then(|| PathBuf::from(&records[0].from_cwd))
    }

    /// 是否有任何目录切换记录。
    pub fn is_empty(&self) -> bool {
        self.switches.is_empty()
    }

    /// 指定切换记录是否展开。
    pub fn is_expanded(&self, id: &str) -> bool {
        self.expanded.iter().any(|item| item == id)
    }

    /// 合并区间（`switches[first..=last]`）内是否有任一条记录展开。
    pub fn is_range_expanded(&self, slice: &[CwdSwitchNoticeView]) -> bool {
        slice.iter().any(|notice| self.is_expanded(&notice.id))
    }

    /// 切换指定记录的展开状态；返回是否命中有效记录。
    pub fn toggle(&mut self, id: &str) -> bool {
        if !self.switches.iter().any(|item| item.id == id) {
            return false;
        }
        if let Some(pos) = self.expanded.iter().position(|item| item == id) {
            self.expanded.remove(pos);
        } else {
            self.expanded.push(id.to_string());
        }
        true
    }

    /// 切换一组连续合并切换记录的展开状态：区间内任一条已展开时全部收起，否则展开首条。
    pub fn toggle_range(&mut self, ids: &[String]) -> bool {
        let Some(first) = ids
            .iter()
            .find(|id| self.switches.iter().any(|item| &item.id == *id))
        else {
            return false;
        };
        if ids.iter().any(|id| self.is_expanded(id)) {
            self.expanded
                .retain(|id| !ids.iter().any(|target| target == id));
        } else {
            self.expanded.push(first.clone());
        }
        true
    }

    /// 替换切换记录列表；保留仍存在条目的展开状态，返回列表或展开集合是否发生变化。
    pub fn set_switches(&mut self, items: Vec<CwdSwitchNoticeView>) -> bool {
        let prev_expanded_len = self.expanded.len();
        self.expanded
            .retain(|id| items.iter().any(|item| &item.id == id));
        let changed = self.switches != items || self.expanded.len() != prev_expanded_len;
        self.switches = items;
        changed
    }

    /// 追加一条目录切换记录。
    pub fn push_switch(&mut self, item: CwdSwitchNoticeView) {
        self.switches.push(item);
    }

    /// 登记本会话已批准自动放行的外部目录（按规范化路径语义去重）。
    pub fn approve_external_dir(&mut self, dir: PathBuf) {
        if !self
            .approved_external_dirs
            .iter()
            .any(|existing| crate::chat::tools::cwd::paths_same(existing, &dir))
        {
            self.approved_external_dirs.push(dir);
        }
    }

    /// 清空本会话已批准的外部目录列表。
    pub fn clear_approved_external_dirs(&mut self) {
        self.approved_external_dirs.clear();
    }

    /// 记录一次会话内目录落点（仅内存，供 `/cd` 面板在草稿态也能列出历史目录）。
    ///
    /// 按规范路径语义去重后追加到尾部（最新在末尾）。
    pub fn record_visited_cwd(&mut self, dir: PathBuf) {
        if dir.as_os_str().is_empty() {
            return;
        }
        self.draft_history
            .retain(|existing| !crate::chat::tools::cwd::paths_same(existing, &dir));
        self.draft_history.push(dir);
    }

    /// 汇总本会话所有历史切过的目录（按最近访问倒序、规范路径语义去重）：
    /// 1. 当前 `active_cwd`；
    /// 2. 持久化时间线 `switches`（逆序，含 `User` 与 `Tool` 两种来源，每条先 `to_cwd` 再 `from_cwd`）；
    /// 3. 内存访问栈 `draft_history`（逆序，补足草稿态未落时间线表的切换）；
    /// 4. `mention_cwd` 兜底（仅当时间线与访问栈均未记录时补全）。
    ///
    /// 纯内存计算，不做任何磁盘 IO。
    pub fn visited_history_newest_first(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        let mut push_unique = |path: PathBuf| {
            if path.as_os_str().is_empty() {
                return;
            }
            if !out
                .iter()
                .any(|existing| crate::chat::tools::cwd::paths_same(existing, &path))
            {
                out.push(path);
            }
        };
        if let Some(active) = self.active_cwd.clone() {
            push_unique(active);
        }
        for notice in self.switches.iter().rev() {
            push_unique(PathBuf::from(&notice.to_cwd));
            push_unique(PathBuf::from(&notice.from_cwd));
        }
        for dir in self.draft_history.iter().rev() {
            push_unique(dir.clone());
        }
        if let Some(mention) = self.mention_cwd.clone() {
            push_unique(mention);
        }
        out
    }

    /// 会话切换/新建时整体清空生效目录、`@` 提及目录覆盖、已批准外部目录、切换记录、展开状态与内存访问历史。
    pub fn reset(&mut self) {
        self.active_cwd = None;
        self.mention_cwd = None;
        self.cd_project_cwd = None;
        self.cd_discovery_cache = None;
        self.bump_cd_panel_generation();
        self.approved_external_dirs.clear();
        self.switches.clear();
        self.expanded.clear();
        self.draft_history.clear();
    }
}

#[cfg(test)]
mod tests;

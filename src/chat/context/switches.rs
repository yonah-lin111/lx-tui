//! 会话中途模型切换、沙箱权限切换、工作目录切换与 Hook 上下文注入的归并与裁剪保留。

use crate::db::chat::{
    CwdSwitchRecord, CwdSwitchSource, HookContextRecord, ModelSwitchRecord, PermissionSwitchRecord,
};

/// 按 `sequence` 排序的系统/Hook 上下文更新条目。
#[derive(Debug, Clone, Copy)]
pub(super) struct SystemUpdateRef<'a> {
    pub sequence: i64,
    pub injected_prompt: &'a str,
    pub kind: UpdateKind<'a>,
    order: u8,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum UpdateKind<'a> {
    SystemUpdate,
    HookContext { event_name: &'a str },
}

impl SystemUpdateRef<'_> {
    /// 渲染为注入模型历史 `ModelItem::UserText` 的包裹文本。
    pub(super) fn render(self) -> String {
        match self.kind {
            UpdateKind::SystemUpdate => {
                crate::chat::agent::wrap_system_update(self.injected_prompt)
            }
            UpdateKind::HookContext { event_name } => {
                wrap_hook_context(event_name, self.injected_prompt)
            }
        }
    }
}

/// 用 XML 元字符转义后包裹 Hook 上下文：防止 Hook 输出伪造闭合标签或系统标签。
pub fn wrap_hook_context(event_name: &str, content: &str) -> String {
    format!(
        "<hook-context event=\"{}\">\n{}\n</hook-context>",
        escape_xml(event_name),
        escape_xml(content.trim()),
    )
}

fn escape_xml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// 构建 `after_user_sequence -> &ModelSwitchRecord` 只读索引（仅包含非空注入文本的新锚定记录）。
pub(super) fn anchored_model_switch_map(
    model_switches: &[ModelSwitchRecord],
) -> std::collections::HashMap<i64, &ModelSwitchRecord> {
    let mut map = std::collections::HashMap::new();
    for sw in model_switches {
        if let Some(anchor) = sw.after_user_sequence
            && !sw.injected_prompt.trim().is_empty()
        {
            map.insert(anchor, sw);
        }
    }
    map
}

/// 估算单条锚定模型更新包裹后的 token 占用（与真实注入共用同一 `wrap_system_update`）。
pub(super) fn anchored_update_tokens(record: Option<&ModelSwitchRecord>) -> u64 {
    let Some(sw) = record.filter(|s| !s.injected_prompt.trim().is_empty()) else {
        return 0;
    };
    super::estimate_tokens(&crate::chat::agent::wrap_system_update(&sw.injected_prompt)) as u64
}

/// 估算保留的 `<system-update>` 与 `<hook-context>` 包裹文本占用的 token 数。
pub(super) fn retained_update_tokens(updates: &[SystemUpdateRef<'_>]) -> u64 {
    updates
        .iter()
        .filter(|sw| !sw.injected_prompt.trim().is_empty())
        .map(|sw| super::estimate_tokens(&sw.render()) as u64)
        .sum()
}

/// 合并模型切换、权限切换与目录切换记录：过滤 `min_sequence` 之后记录，裁剪过历史时各自保留最后一条前置切换。
/// 合并模型切换、权限切换、目录切换与 Hook 上下文注入记录：
/// 过滤 `min_sequence` 之后记录，裁剪过历史时模型/权限各自保留最后一条前置切换；
/// Hook 上下文在未裁剪时全量保留，裁剪时仅保留 `min_hook_sequence` 之后的条目（含当前轮新增）。
pub(super) fn collect_retained_updates<'a>(
    model_switches: &'a [ModelSwitchRecord],
    permission_switches: &'a [PermissionSwitchRecord],
    cwd_switches: &'a [CwdSwitchRecord],
    hook_contexts: &'a [HookContextRecord],
    omitted_turns: usize,
    start_after: i64,
    min_sequence: i64,
    min_hook_sequence: i64,
) -> Vec<SystemUpdateRef<'a>> {
    let mut updates = Vec::new();
    if omitted_turns > 0 {
        // 仅旧独立模型切换（`after_user_sequence.is_none()`）参与裁剪后的前置兜底；
        // 新锚定记录从属于宿主用户轮，宿主被裁则一并丢弃，绝不漂移到下一轮前。
        if let Some(prior) = model_switches.iter().rfind(|sw| {
            sw.after_user_sequence.is_none()
                && sw.sequence > start_after
                && sw.sequence < min_sequence
        }) {
            updates.push(SystemUpdateRef {
                sequence: prior.sequence,
                injected_prompt: &prior.injected_prompt,
                kind: UpdateKind::SystemUpdate,
                order: 0,
            });
        }
        if let Some(prior) = permission_switches
            .iter()
            .rfind(|sw| sw.sequence > start_after && sw.sequence < min_sequence)
        {
            updates.push(SystemUpdateRef {
                sequence: prior.sequence,
                injected_prompt: &prior.injected_prompt,
                kind: UpdateKind::SystemUpdate,
                order: 1,
            });
        }
        if let Some(prior) = cwd_switches.iter().rfind(|sw| {
            matches!(sw.source, CwdSwitchSource::User | CwdSwitchSource::Move)
                && sw.sequence > start_after
                && sw.sequence < min_sequence
        }) {
            updates.push(SystemUpdateRef {
                sequence: prior.sequence,
                injected_prompt: &prior.injected_prompt,
                kind: UpdateKind::SystemUpdate,
                order: 2,
            });
        }
    }
    for sw in model_switches
        .iter()
        .filter(|sw| sw.after_user_sequence.is_none() && sw.sequence > min_sequence)
    {
        updates.push(SystemUpdateRef {
            sequence: sw.sequence,
            injected_prompt: &sw.injected_prompt,
            kind: UpdateKind::SystemUpdate,
            order: 0,
        });
    }
    for sw in permission_switches
        .iter()
        .filter(|sw| sw.sequence > min_sequence)
    {
        updates.push(SystemUpdateRef {
            sequence: sw.sequence,
            injected_prompt: &sw.injected_prompt,
            kind: UpdateKind::SystemUpdate,
            order: 1,
        });
    }
    // 用户手动 `/cd`（`User`）与 `/move`（`Move`）在轮间注入 `<system-update>`；轮内 `Tool` 切换已由工具结果/尾注与下轮
    // `<environment_context>` 表达，不作轮尾重放（同步兼容治愈历史库中遗留的非空 `Tool` 记录）。
    for sw in cwd_switches.iter().filter(|sw| {
        matches!(sw.source, CwdSwitchSource::User | CwdSwitchSource::Move)
            && sw.sequence > min_sequence
    }) {
        updates.push(SystemUpdateRef {
            sequence: sw.sequence,
            injected_prompt: &sw.injected_prompt,
            kind: UpdateKind::SystemUpdate,
            order: 2,
        });
    }
    for hc in hook_contexts
        .iter()
        .filter(|hc| hc.sequence > min_hook_sequence && !hc.injected_context.trim().is_empty())
    {
        updates.push(SystemUpdateRef {
            sequence: hc.sequence,
            injected_prompt: &hc.injected_context,
            kind: UpdateKind::HookContext {
                event_name: &hc.event_name,
            },
            order: 2,
        });
    }
    updates.sort_by_key(|item| (item.sequence, item.order));
    updates
}

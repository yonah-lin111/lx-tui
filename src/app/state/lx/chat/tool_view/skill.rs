//! 已注册 Skill 加载卡片的展示视图（纯数据，由 `read` 工具读取已注册 `SKILL.md` 派生）。

use serde_json::Value;

use crate::skills::{
    SkillEntry, SkillReadMeta, match_registered_skill_path_cached,
    match_registered_skill_path_cached_in_entries,
};

/// 已注册 Skill 加载卡片的类型化展示数据（固定两行只读展示，不展开正文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDetailView {
    /// Skill 注册名（优先 frontmatter `name`）。
    pub name: String,
    /// 作用域：`"project"` / `"user"`。
    pub scope: String,
    /// 来源：`"lx"` / `"agents"` / `"system"`。
    pub source: String,
    /// 原始路径。
    pub path: String,
}

impl SkillDetailView {
    /// 流式参数早期派生（纯内存零 IO）：参数到达 `path` 且命中已注册 `SKILL.md` 时立即构造。
    pub fn from_arguments(arguments_json: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(arguments_json).ok()?;
        let path = value.get("path").and_then(Value::as_str)?.trim();
        let meta = match_registered_skill_path_cached(path)?;
        Some(Self::from_meta(meta, path))
    }

    /// 测试辅助：使用显式注册表切片做纯内存参数派生，避免并行单测竞争全局缓存。
    #[cfg(test)]
    pub(crate) fn from_arguments_with_entries(
        arguments_json: &str,
        entries: &[SkillEntry],
    ) -> Option<Self> {
        let value: Value = serde_json::from_str(arguments_json).ok()?;
        let path = value.get("path").and_then(Value::as_str)?.trim();
        let meta = match_registered_skill_path_cached_in_entries(path, entries)?;
        Some(Self::from_meta(meta, path))
    }

    /// 结算 / 历史重载统一派生：优先读取 `result_json["skill"]`，旧历史缺失时回退查内存注册表。
    pub fn from_result_json(result_json: &str, arguments_json: &str) -> Option<Self> {
        Self::from_result_json_inner(result_json, arguments_json, None)
    }

    /// 测试辅助：使用显式注册表切片做历史回退派生，避免并行单测竞争全局缓存。
    #[cfg(test)]
    pub(crate) fn from_result_json_with_entries(
        result_json: &str,
        arguments_json: &str,
        entries: &[SkillEntry],
    ) -> Option<Self> {
        Self::from_result_json_inner(result_json, arguments_json, Some(entries))
    }

    fn from_result_json_inner(
        result_json: &str,
        arguments_json: &str,
        entries: Option<&[SkillEntry]>,
    ) -> Option<Self> {
        let value: Value = serde_json::from_str(result_json).ok()?;
        if value.get("tool").and_then(Value::as_str)? != "read" {
            return None;
        }
        if value.get("kind").and_then(Value::as_str) != Some("file") {
            return None;
        }
        let arg_path = serde_json::from_str::<Value>(arguments_json)
            .ok()
            .and_then(|v| {
                v.get("path")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_string())
            })
            .filter(|s| !s.is_empty());
        let path = value
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or(arg_path)
            .unwrap_or_default();

        let meta = value
            .get("skill")
            .and_then(|v| serde_json::from_value::<SkillReadMeta>(v.clone()).ok())
            .or_else(|| match entries {
                Some(slice) => match_registered_skill_path_cached_in_entries(&path, slice),
                None => match_registered_skill_path_cached(&path),
            })?;

        Some(Self::from_meta(meta, &path))
    }

    fn from_meta(meta: SkillReadMeta, path: &str) -> Self {
        Self {
            name: meta.name,
            scope: meta.scope,
            source: meta.source,
            path: path.to_string(),
        }
    }
}

#[cfg(test)]
mod tests;

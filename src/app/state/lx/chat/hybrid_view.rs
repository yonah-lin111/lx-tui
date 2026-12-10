//! `hybrid_agent` 工具卡片的类型化展示视图（参数解码、结果结算与历史重载共用）。

use serde_json::Value;

use crate::chat::agent::WaitMode;
use crate::chat::hybrid::{
    ExternalAgentItemView, HYBRID_TOOL_NAME, HybridOp, HybridOutcome, parse_hybrid_op,
};

/// `hybrid_agent` 卡片详情视图（覆盖 `spawn`/`send`/`wait`/`interrupt`/`resume`/`close`/`list`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HybridToolDetailView {
    pub action: String,
    pub provider: Option<String>,
    pub agent_id: Option<String>,
    pub title: Option<String>,
    pub message: Option<String>,
    pub cwd: Option<String>,
    pub model: Option<String>,
    pub status: Option<String>,
    pub live_activity: Option<String>,
    pub targets: Vec<String>,
    pub all: bool,
    pub mode: WaitMode,
    pub timeout_ms: Option<u64>,
    pub timed_out: bool,
    pub agents: Vec<ExternalAgentItemView>,
    pub report: Option<String>,
    pub error: Option<String>,
}

impl HybridToolDetailView {
    fn empty(action: impl Into<String>) -> Self {
        Self {
            action: action.into(),
            provider: None,
            agent_id: None,
            title: None,
            message: None,
            cwd: None,
            model: None,
            status: None,
            live_activity: None,
            targets: Vec::new(),
            all: false,
            mode: WaitMode::All,
            timeout_ms: None,
            timed_out: false,
            agents: Vec::new(),
            report: None,
            error: None,
        }
    }

    /// 由工具调用参数 JSON 构造：参数就绪后在执行期间即展示完整动作与目标。
    pub fn from_arguments(arguments_json: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(arguments_json).ok()?;
        let op = parse_hybrid_op(&value).ok()?;
        let mut view = Self::empty("");
        match op {
            HybridOp::Spawn {
                provider,
                title,
                model,
                cwd,
                ..
            } => {
                view.action = "spawn".to_string();
                view.provider = Some(provider);
                view.title = Some(title);
                view.model = model;
                view.cwd = cwd;
            }
            HybridOp::Send {
                target, message, ..
            }
            | HybridOp::Steer { target, message } => {
                view.action = "send".to_string();
                view.agent_id = Some(target);
                view.message = Some(message);
            }
            HybridOp::Wait {
                targets,
                mode,
                timeout_ms,
            } => {
                view.action = "wait".to_string();
                view.all = targets.is_empty();
                view.targets = targets;
                view.mode = mode;
                view.timeout_ms = Some(timeout_ms);
            }
            HybridOp::Interrupt { target } => {
                view.action = "interrupt".to_string();
                view.agent_id = Some(target);
            }
            HybridOp::Resume { target } => {
                view.action = "resume".to_string();
                view.agent_id = Some(target);
            }
            HybridOp::Close { target } => {
                view.action = "close".to_string();
                view.agent_id = Some(target);
            }
            HybridOp::SetModel { target, model } => {
                view.action = "set_model".to_string();
                view.agent_id = Some(target);
                view.model = Some(model);
            }
            HybridOp::List => {
                view.action = "list".to_string();
            }
        }
        Some(view)
    }

    /// 由领域结果直接构造。
    pub fn from_outcome(outcome: &HybridOutcome) -> Self {
        let mut view = Self::empty(outcome.action_name());
        match outcome {
            HybridOutcome::Spawned {
                agent_id,
                provider,
                title,
                cwd,
                model,
                ..
            } => {
                view.agent_id = Some(agent_id.clone());
                view.provider = Some(provider.clone());
                view.title = Some(title.clone());
                view.cwd = Some(cwd.clone());
                view.model = model.clone();
                view.status = Some("running".to_string());
            }
            HybridOutcome::InputSent {
                agent_id,
                provider,
                status,
            } => {
                view.agent_id = Some(agent_id.clone());
                view.provider = Some(provider.clone());
                view.status = Some(status.clone());
            }
            HybridOutcome::Waited {
                timed_out, agents, ..
            } => {
                view.timed_out = *timed_out;
                view.targets = agents.iter().map(|a| a.agent_id.clone()).collect();
                if agents.len() == 1 {
                    view.report = agents[0].report.clone();
                    view.error = agents[0].error.clone();
                }
                view.agents = agents.clone();
            }
            HybridOutcome::Interrupted {
                agent_id,
                provider,
                status,
                ..
            } => {
                view.agent_id = Some(agent_id.clone());
                view.provider = Some(provider.clone());
                view.status = Some(status.clone());
            }
            HybridOutcome::Resumed {
                agent_id,
                provider,
                title,
                cwd,
                model,
                status,
                ..
            } => {
                view.agent_id = Some(agent_id.clone());
                view.provider = Some(provider.clone());
                view.title = Some(title.clone());
                view.cwd = Some(cwd.clone());
                view.model = model.clone();
                view.status = Some(status.clone());
            }
            HybridOutcome::ModelChanged {
                agent_id,
                provider,
                title,
                model,
                ..
            } => {
                view.agent_id = Some(agent_id.clone());
                view.provider = Some(provider.clone());
                view.title = Some(title.clone());
                view.model = Some(model.clone());
            }
            HybridOutcome::Closed {
                agent_id,
                provider,
                previous_status,
            } => {
                view.agent_id = Some(agent_id.clone());
                view.provider = Some(provider.clone());
                view.status = Some(previous_status.clone());
            }
            HybridOutcome::Listed { agents } => {
                view.agents = agents.clone();
            }
        }
        view
    }

    /// 由已解析的结果 JSON 构造；不匹配 `hybrid_agent` 结果格式时返回 `None`。
    pub fn from_outcome_value(val: &Value) -> Option<Self> {
        if let Some(outcome) = HybridOutcome::from_json(val) {
            return Some(Self::from_outcome(&outcome));
        }
        if val.get("tool").and_then(Value::as_str)? != HYBRID_TOOL_NAME {
            return None;
        }
        let action = val
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())?
            .to_string();
        let mut view = Self::empty(action);
        view.provider = opt_str(val, "provider").or_else(|| opt_str(val, "agent"));
        view.agent_id = opt_str(val, "agent_id").or_else(|| opt_str(val, "target"));
        view.title = opt_str(val, "title");
        view.message = opt_str(val, "message");
        view.cwd = opt_str(val, "cwd");
        view.model = opt_str(val, "model");
        view.status = opt_str(val, "status");
        view.live_activity = opt_str(val, "live_activity");
        view.report = opt_str(val, "report");
        view.error = opt_str(val, "error");
        view.timed_out = val
            .get("timed_out")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(mode) = val.get("mode").and_then(Value::as_str) {
            view.mode = WaitMode::parse(mode);
        }
        view.timeout_ms = val.get("timeout_ms").and_then(Value::as_u64);
        if let Some(targets) = val.get("targets").and_then(Value::as_array) {
            view.targets = targets
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
        }
        view.all = val
            .get("all")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| view.action == "wait" && view.targets.is_empty());
        if let Some(agents_val) = val.get("agents")
            && let Ok(agents) =
                serde_json::from_value::<Vec<ExternalAgentItemView>>(agents_val.clone())
        {
            view.agents = agents;
        }
        Some(view)
    }

    /// 由领域结果 + 调用参数 JSON 构造（补齐结果中未回传的参数字段）。
    pub fn from_outcome_with_arguments(outcome: &HybridOutcome, arguments_json: &str) -> Self {
        let mut view = Self::from_outcome(outcome);
        view.merge_arguments(arguments_json);
        view
    }

    /// 由落库结果 JSON 与调用参数构造；结果缺失时回退参数视图。
    pub fn from_tool(result_json: Option<&str>, arguments_json: &str) -> Option<Self> {
        let args = Self::from_arguments(arguments_json);
        let outcome = result_json
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .and_then(|val| Self::from_outcome_value(&val));
        let Some(mut view) = outcome else {
            return args;
        };
        if let Some(args) = args {
            view.fill_missing_from(args);
        }
        Some(view)
    }

    /// 使用参数 JSON 补齐缺失字段。
    pub fn merge_arguments(&mut self, arguments_json: &str) {
        if let Some(args) = Self::from_arguments(arguments_json) {
            self.fill_missing_from(args);
        }
    }

    fn fill_missing_from(&mut self, args: Self) {
        if self.action.is_empty() {
            self.action = args.action;
        }
        self.provider = self.provider.take().or(args.provider);
        self.agent_id = self.agent_id.take().or(args.agent_id);
        self.title = self.title.take().or(args.title);
        self.message = self.message.take().or(args.message);
        self.cwd = self.cwd.take().or(args.cwd);
        self.model = self.model.take().or(args.model);
        if self.targets.is_empty() {
            self.targets = args.targets;
        }
        if self.action == "wait" {
            self.all = args.all;
            self.mode = args.mode;
            self.timeout_ms = self.timeout_ms.take().or(args.timeout_ms);
        }
    }
}

fn opt_str(val: &Value, key: &str) -> Option<String> {
    val.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_arguments_populate_and_preserve_message() {
        let args = r#"{"action":"send","target":"ext_1","message":"Investigate auth timeout"}"#;
        let from_args = HybridToolDetailView::from_arguments(args).expect("send args");
        assert_eq!(from_args.action, "send");
        assert_eq!(from_args.agent_id.as_deref(), Some("ext_1"));
        assert_eq!(
            from_args.message.as_deref(),
            Some("Investigate auth timeout")
        );

        let outcome = HybridOutcome::InputSent {
            agent_id: "ext_1".into(),
            provider: "opencode".into(),
            status: "running".into(),
        };
        let combined = HybridToolDetailView::from_outcome_with_arguments(&outcome, args);
        assert_eq!(combined.provider.as_deref(), Some("opencode"));
        assert_eq!(combined.status.as_deref(), Some("running"));
        assert_eq!(
            combined.message.as_deref(),
            Some("Investigate auth timeout")
        );

        let outcome_json = outcome.to_json().to_string();
        let from_tool = HybridToolDetailView::from_tool(Some(&outcome_json), args).expect("tool");
        assert_eq!(
            from_tool.message.as_deref(),
            Some("Investigate auth timeout")
        );
    }

    #[test]
    fn wait_arguments_preserve_timeout_ms() {
        let args = r#"{"action":"wait","targets":["ext_1"],"wait_for":"all","timeout_ms":8000}"#;
        let from_args = HybridToolDetailView::from_arguments(args).expect("wait args");
        assert_eq!(from_args.timeout_ms, Some(8_000));
    }
}

//! 外部 Agent 模型热切换测试：`set_model` 动作、未知模型拒绝与 `config_option_update` 同步。

use super::super::*;
use super::{HybridFixture, run_op, setup_harness};
use crate::chat::agent::WaitMode;
use crate::chat::agent_loop::HostError;
use crate::chat::hybrid::{ERR_NOT_FOUND, ERR_UNKNOWN_MODEL, HybridOp, HybridOutcome};

#[test]
fn upsert_run_preserves_known_available_models() {
    use crate::app::state::{ExternalAgentRunView, ExternalAgentsState};
    use crate::chat::hybrid::{AcpModelOption, ExternalAgentStatus};

    let model = AcpModelOption {
        value: "openai/gpt-5".into(),
        name: "GPT-5".into(),
        description: None,
    };
    let run = ExternalAgentRunView {
        agent_id: "ext_model".into(),
        provider: "opencode".into(),
        acp_session_id: "ses_model".into(),
        title: "Model worker".into(),
        cwd: "/ws".into(),
        model: Some(model.value.clone()),
        status: ExternalAgentStatus::Idle,
        started_at_ms: 1,
        last_active_at_ms: None,
        completed_at_ms: None,
        live_activity: None,
        last_report: None,
        error_message: None,
        chat: crate::app::state::LxChat::new(),
        available_models: vec![model],
        waiting_interaction: None,
        wait_pending_delivery: false,
    };

    let mut agents = ExternalAgentsState::default();
    agents.upsert_run(run.clone());
    // 流式更新 / DB 重载带来的空列表不得覆盖已解析的模型选项。
    let mut empty_update = run.clone();
    empty_update.available_models = Vec::new();
    empty_update.live_activity = Some("Running...".into());
    agents.upsert_run(empty_update);

    assert_eq!(agents.runs.len(), 1);
    assert_eq!(agents.runs[0].available_models.len(), 1);
    assert_eq!(agents.runs[0].live_activity.as_deref(), Some("Running..."));
}

#[tokio::test]
async fn set_model_switches_live_instance_and_rejects_unknown_model() {
    let fixture = HybridFixture::new("model-switch");
    let (mut state, key, persistence, mut streams, _tx, mut rx) = setup_harness(&fixture);

    // 1. spawn：mock `session/new` 上报两个候选模型，首轮 prompt 再推送 config_option_update。
    let spawned = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Model worker".into(),
            task: "config_update".into(),
            model: None,
            cwd: None,
        },
    )
    .await
    .expect("spawn ok");
    let agent_id = match spawned {
        HybridOutcome::Spawned { agent_id, .. } => agent_id,
        other => panic!("expected Spawned, got {other:?}"),
    };

    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("wait ok");

    let handle = streams.hybrid.runs.get(&agent_id).expect("live handle");
    assert_eq!(handle.model.as_deref(), Some("anthropic/claude-sonnet-4"));
    assert_eq!(handle.available_models.len(), 2);

    let view = state
        .pane_anywhere(key.pane)
        .expect("pane")
        .lx
        .external_agents
        .by_agent(&agent_id)
        .expect("external run view");
    assert_eq!(view.model.as_deref(), Some("anthropic/claude-sonnet-4"));
    assert_eq!(view.available_models.len(), 2);

    let record = fixture
        .reopen()
        .get_external_run(fixture.workspace(), &key.session, &agent_id)
        .expect("query db")
        .expect("db record exists");
    assert_eq!(record.model.as_deref(), Some("anthropic/claude-sonnet-4"));

    // 2. set_model：切到候选列表中的另一个模型，句柄 / UI / DB 同步更新。
    let switched = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::SetModel {
            target: agent_id.clone(),
            model: "openai/gpt-5".into(),
        },
    )
    .await
    .expect("set_model ok");
    match switched {
        HybridOutcome::ModelChanged {
            agent_id: id,
            model,
            previous_model,
            ..
        } => {
            assert_eq!(id, agent_id);
            assert_eq!(model, "openai/gpt-5");
            assert_eq!(previous_model.as_deref(), Some("anthropic/claude-sonnet-4"));
        }
        other => panic!("expected ModelChanged, got {other:?}"),
    }

    let handle = streams.hybrid.runs.get(&agent_id).expect("live handle");
    assert_eq!(handle.model.as_deref(), Some("openai/gpt-5"));
    assert_eq!(handle.available_models.len(), 2);
    assert!(fixture.markers().contains("set_model:openai/gpt-5"));

    let view = state
        .pane_anywhere(key.pane)
        .expect("pane")
        .lx
        .external_agents
        .by_agent(&agent_id)
        .expect("external run view");
    assert_eq!(view.model.as_deref(), Some("openai/gpt-5"));

    let record = fixture
        .reopen()
        .get_external_run(fixture.workspace(), &key.session, &agent_id)
        .expect("query db")
        .expect("db record exists");
    assert_eq!(record.model.as_deref(), Some("openai/gpt-5"));

    // 3. 未知模型：立即拒绝且不触达 ACP。
    let unknown_err = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::SetModel {
            target: agent_id.clone(),
            model: "bogus/model".into(),
        },
    )
    .await
    .expect_err("unknown model");
    assert_eq!(
        unknown_err,
        HostError::Failed {
            code: ERR_UNKNOWN_MODEL.to_string()
        }
    );
    assert!(!fixture.markers().contains("set_model:bogus/model"));

    // 4. 不存在的目标实例。
    let missing_err = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &mut rx,
        HybridOp::SetModel {
            target: "ext-missing".into(),
            model: "openai/gpt-5".into(),
        },
    )
    .await
    .expect_err("missing target");
    assert_eq!(
        missing_err,
        HostError::Failed {
            code: ERR_NOT_FOUND.to_string()
        }
    );

    shutdown_all_for_exit(&mut streams, None).await;
}

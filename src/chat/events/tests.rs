//! 单元测试；仅测试构建编译。
use super::*;
use crate::db::chat::Usage;

/// `Finished` 是整轮终态，不进即时回投的增量批；其余（含 `ResponseFinished`）都进。
#[test]
fn finished_is_not_incremental_but_response_finished_is() {
    assert!(
        !ChatDelta::Finished {
            reason: StopReason::Complete
        }
        .is_incremental()
    );
    assert!(
        ChatDelta::ResponseFinished {
            stop: ModelStepStop::ToolCalls
        }
        .is_incremental()
    );
    assert!(ChatDelta::ReasoningEnded { item_id: None }.is_incremental());
    assert!(
        ChatDelta::ToolInputStarted {
            call_id: "c".into(),
            name: "read".into(),
            ordinal: 0,
        }
        .is_incremental()
    );
}

/// 负载字节只统计正文与工具参数字符串（checkpoint 阈值与上限估算口径）。
#[test]
fn payload_bytes_counts_text_and_tool_arguments() {
    assert_eq!(
        ChatDelta::Part(PartDelta {
            kind: PartKind::Text,
            text: "abc".into(),
            metadata: None,
        })
        .payload_bytes(),
        3
    );
    assert_eq!(
        ChatDelta::ToolInputDelta {
            call_id: "c".into(),
            chunk: "12".into(),
        }
        .payload_bytes(),
        2
    );
    assert_eq!(
        ChatDelta::ToolInputEnded {
            call_id: "c".into(),
            arguments_json: "{}".into(),
            provider_metadata_json: None,
        }
        .payload_bytes(),
        2
    );
    assert_eq!(ChatDelta::Usage(Usage::default()).payload_bytes(), 0);
}

/// 上限常量与 DB 侧参数上限一致（同一契约，不允许两处漂移）。
#[test]
fn tool_argument_limit_matches_db_limit() {
    assert_eq!(
        MAX_TOOL_ARGUMENTS_BYTES,
        crate::db::chat::MAX_TOOL_ARGUMENT_BYTES
    );
}

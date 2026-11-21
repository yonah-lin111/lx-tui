//! OpenClaw Gateway WebSocket RPC v4 客户端、协议模型与附件打包层。

pub mod attachments;
pub mod client;
pub mod device;
pub mod events;
pub mod probe;
pub mod protocol;

#[cfg(test)]
mod tests;

pub use attachments::{PreparedOpenClawMessage, RpcChatAttachment, detect_mime, pack_attachments};
pub use client::{OpenClawClient, OpenClawCommand};
pub use device::{
    ConnectDeviceProof, build_device_auth_payload_v3, fingerprint_public_key,
    sign_connect_challenge, sign_connect_challenge_for_identity,
};
pub use events::{
    ChatTerminalOutcome, GatewayOpenClawEvent, OpenClawEvent, OpenClawRpcResult, ToolPhase,
    parse_gateway_event,
};
pub use probe::{
    OpenClawProbeOutcome, OpenClawProbeResult, probe_gateway, test_connection,
    test_connection_with_auth_mode,
};
pub use protocol::{
    CONNECT_SCOPES, GatewayId, GatewayPolicy, HelloOkInfo, OpenClawAgentInfo,
    OpenClawApprovalRequest, OpenClawConnStatus, OpenClawCronJob, OpenClawCronRunRow,
    OpenClawDisconnectReason, OpenClawHistoryAttachment, OpenClawHistoryMessage,
    OpenClawHistoryPage, OpenClawHistoryTool, OpenClawInFlightRun, OpenClawMcpServerInfo,
    OpenClawModelInfo, OpenClawQuestionItem, OpenClawQuestionOption, OpenClawQuestionRequest,
    OpenClawSessionRow, OpenClawSkillInfo, OpenClawTaskRow, OpenClawUsage, PROTOCOL_VERSION,
    RpcError, WireFrame, build_connect_request, build_connect_request_with_device,
    infer_agent_from_session_key,
};

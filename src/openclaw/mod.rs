//! OpenClaw Gateway WebSocket RPC v4 客户端、协议模型与附件打包层。

pub mod attachments;
pub mod client;
pub mod events;
pub mod probe;
pub mod protocol;

#[cfg(test)]
mod tests;

pub use attachments::{PreparedOpenClawMessage, RpcChatAttachment, detect_mime, pack_attachments};
pub use client::{OpenClawClient, OpenClawCommand};
pub use events::{
    ChatTerminalOutcome, OpenClawEvent, OpenClawRpcResult, ToolPhase, parse_gateway_event,
};
pub use probe::{OpenClawProbeResult, test_connection};
pub use protocol::{
    GatewayPolicy, HelloOkInfo, OpenClawAgentInfo, OpenClawApprovalRequest, OpenClawCommandInfo,
    OpenClawCommandSource, OpenClawConnStatus, OpenClawCronJob, OpenClawCronRunRow,
    OpenClawDisconnectReason, OpenClawHistoryAttachment, OpenClawHistoryMessage,
    OpenClawHistoryPage, OpenClawHistoryTool, OpenClawInFlightRun, OpenClawMcpServerInfo,
    OpenClawModelInfo, OpenClawQuestionItem, OpenClawQuestionOption, OpenClawQuestionRequest,
    OpenClawSessionRow, OpenClawSkillInfo, OpenClawTaskRow, OpenClawUsage, PROTOCOL_VERSION,
    RpcError, WireFrame, build_connect_request, infer_agent_from_session_key,
};

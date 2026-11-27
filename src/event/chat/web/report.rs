//! AI Web `/report` 事件层：用本地 API 模型执行纯内存一次性总结（不写 SQLite、不发网页消息）。

use tokio::sync::mpsc;

use crate::app::state::{AiWebSite, AppState, FrozenModel};
use crate::chat::compact::{self, WebReportTranscript};
use crate::event::AppEvent;
use crate::tiling::PaneId;
use crate::ui::text;

use super::AiWebEvent;

/// 启动一次 Web `/report` 总结请求；无可用本地 API 模型时立即回投失败事件。
#[allow(clippy::too_many_arguments)]
pub(super) fn start(
    state: &AppState,
    sender: &mpsc::UnboundedSender<AppEvent>,
    pane: PaneId,
    operation_id: String,
    site: AiWebSite,
    session_title: Option<String>,
    note: String,
    transcript: WebReportTranscript,
) -> bool {
    let selection = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.chat.effective_selection(&state.models))
        .or_else(|| state.models.default_selection());
    let Some(frozen) = selection.and_then(|sel| FrozenModel::resolve(&state.models, &sel)) else {
        let _ = sender.send(AppEvent::AiWeb(AiWebEvent::ReportFinished {
            pane,
            operation_id,
            result: Err(text::LX_CHAT_NO_MODEL.to_string()),
        }));
        return true;
    };

    let model = crate::db::chat::ModelSnapshot {
        provider: frozen.provider.clone(),
        model: frozen.model.clone(),
        variant: frozen.variant.clone(),
    };
    let chat_request = compact::report_request_from_transcript(
        &transcript.transcript,
        transcript.start_sequence,
        transcript.end_sequence,
        transcript.message_count,
        transcript.omitted_turns,
        &note,
        &model,
        frozen.variant_params.clone(),
    );
    let site_label = text::ai_web_site_label(site);
    let header = crate::chat::agent::web_report_header(site_label, session_title.as_deref());
    let stream_log = crate::chat::client::StreamLog {
        kind: "web_report",
        pane: Some(pane.raw()),
        session_id: state
            .pane_anywhere(pane)
            .and_then(|target| target.lx.chat.session_id.clone()),
        ..crate::chat::client::StreamLog::default()
    };
    let sender = sender.clone();
    tokio::spawn(async move {
        let result = crate::event::chat::compact::run_one_shot_text_stream(
            &frozen.transport,
            &frozen.base_url,
            Some(frozen.api_key.as_str()),
            frozen.idle_timeout_ms,
            chat_request,
            &stream_log,
            true,
        )
        .await
        .map(|summary| {
            crate::event::chat::compact::finalize_report_body(&header, &summary, &[], 0)
        });
        let _ = sender.send(AppEvent::AiWeb(AiWebEvent::ReportFinished {
            pane,
            operation_id,
            result,
        }));
    });
    true
}

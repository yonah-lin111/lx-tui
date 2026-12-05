//! AI Web `/report` 事件层：用本地 API 模型执行纯内存一次性总结（不写 SQLite、不发网页消息），
//! 并在右侧 `Web` Tab 场景下经一次性 handoff 文件在新终端标签页启动独立 `lx`。

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::app::state::{AiWebSite, AppState, FrozenModel, LxEntry};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::compact::{self, WebReportTranscript};
use crate::event::AppEvent;
use crate::tiling::PaneId;
use crate::ui::text;

use super::AiWebEvent;

const HANDOFF_PREFIX: &str = "web-report-";
const HANDOFF_SUFFIX: &str = ".json";
const HANDOFF_MAX_AGE: Duration = Duration::from_secs(3600);

/// 右侧 `Web` Tab `/report` 交给新开 `lx chat` 标签页的一次性交接载荷。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebReportHandoff {
    pub entry: String,
    pub source: String,
    pub body: String,
}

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
            Some(&sender),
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

/// 读取并立即删除一次性 `/report` handoff JSON 文件；即使解析失败也删除，避免残留在磁盘。
pub fn consume_web_report_handoff(path: &Path) -> io::Result<WebReportHandoff> {
    let bytes = std::fs::read(path);
    let _ = std::fs::remove_file(path);
    let bytes = bytes?;
    serde_json::from_slice(&bytes).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

/// 写入一次性 handoff 文件并在目标工作区新建终端标签页启动独立 `lx`。
pub(super) fn launch_report_tab(
    state: &mut AppState,
    pane: PaneId,
    workspace: usize,
    target_entry: LxEntry,
    source: String,
    body: String,
) -> bool {
    let target_ws = if workspace < state.workspaces.len() {
        workspace
    } else {
        state.active_workspace
    };
    let handoff = WebReportHandoff {
        entry: target_entry.cli_name().to_string(),
        source,
        body,
    };
    let handoff_path = match write_handoff_file(&handoff) {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(%error, "failed to write web report handoff file");
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Danger,
                    text::detail::LX_REPORT_UNAVAILABLE,
                    Some(pane),
                    Instant::now(),
                ),
            );
            return true;
        }
    };

    let exe_cmd = std::env::current_exe()
        .ok()
        .map(|exe| crate::platform::shell_quote_path(&exe))
        .unwrap_or_else(|| "lx".to_string());
    let persisted_cmd = format!("{exe_cmd} chat");
    let launch_cmd = format!(
        "{exe_cmd} chat --entry {} --report-file {}",
        target_entry.cli_name(),
        crate::platform::shell_quote_path(&handoff_path)
    );

    if crate::app::update::create_agent_tab_with_launch_command(
        state,
        target_ws,
        &persisted_cmd,
        &launch_cmd,
    )
    .is_some()
    {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Default,
                text::detail::LX_REPORT_OPENED_TAB,
                Some(pane),
                Instant::now(),
            ),
        );
    } else {
        let _ = std::fs::remove_file(&handoff_path);
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Danger,
                text::detail::LX_REPORT_UNAVAILABLE,
                Some(pane),
                Instant::now(),
            ),
        );
    }
    true
}

fn write_handoff_file(handoff: &WebReportHandoff) -> io::Result<PathBuf> {
    let root = crate::config::user_data_root().map_err(|err| io::Error::other(err.to_string()))?;
    write_handoff_file_in_dir(&root.join("tmp"), handoff)
}

pub(super) fn write_handoff_file_in_dir(
    dir: &Path,
    handoff: &WebReportHandoff,
) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let _ = crate::platform::restrict_dir_permissions(dir);
    cleanup_stale_handoffs_in_dir(dir, HANDOFF_MAX_AGE);

    let filename = format!(
        "{HANDOFF_PREFIX}{}{HANDOFF_SUFFIX}",
        crate::db::new_external_id("handoff")
    );
    let path = dir.join(filename);
    let json = serde_json::to_vec(handoff).map_err(io::Error::other)?;
    crate::platform::write_file_atomic(&path, &json)?;
    crate::platform::restrict_file_permissions(&path)?;
    Ok(path)
}

pub(super) fn cleanup_stale_handoffs_in_dir(dir: &Path, max_age: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with(HANDOFF_PREFIX) || !name.ends_with(HANDOFF_SUFFIX) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if now.duration_since(modified).unwrap_or_default() > max_age {
            let _ = std::fs::remove_file(&path);
        }
    }
}

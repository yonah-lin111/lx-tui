//! 独立端到端验证测试：`lx` 文件读写工具可靠性与 Plan 模式能力/配置升级。
//!
//! 对应验证报告：`docs/feature/lx-file-tools-and-plan-mode-reliability/verification.md`（V5–V12）。
//! 覆盖阶段一至阶段五全部新增能力，经公开 crate 边界驱动真实文件 IO、SQLite CAS、
//! `inspect_command` 子进程、Plan 模式过滤/准入、系统提示词与本地 Settings HTTP 服务。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use lx_tui::chat::agent::ToolSurface;
use lx_tui::chat::prompt::{LX_SYSTEM_PROMPT, PROMPT_VERSION};
use lx_tui::chat::tools::inspect_command::{
    execute_inspect_command_with_allowed, parse_inspect_args_with_allowed,
};
use lx_tui::chat::tools::mcp_policy::{is_mcp_tool_allowed_in_plan, is_read_only_mcp_arguments};
use lx_tui::chat::tools::{
    MutationError, MutationRecorder, MutationTicket, ObservedMutation, PreparedMutation,
    ReadRegistry, ToolContext, ToolErrorCode, ToolExecutionResult, builtin_tools_for_model,
    edit_replace_spec, execute, execute_with, filter_tools_for_work_mode_with_config,
    format_for_model, uses_patch_edit_surface,
};
use lx_tui::chat::work_mode::{WorkMode, render_plan_mode_context_with_tools};
use lx_tui::config::plan_mode::{
    PLAN_LOCKED_FORBIDDEN_TOOLS, PlanMcpRule, PlanModeConfig, load_plan_mode_or_default,
    save_plan_mode_to,
};
use lx_tui::db::Database;
use lx_tui::db::chat::ModelSnapshot;
use lx_tui::db::chat::rewind::{ImageWrite, PathMutationWrite, PreparedTicket};
use lx_tui::mcp::{McpToolEntry, McpToolSnapshot};
use lx_tui::platform::{RawImage, RawKind};
use lx_tui::settings::service::SettingsService;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let unique = format!(
            "lx-verify-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let path = std::env::temp_dir().join(unique);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn raw_image_to_write(image: &RawImage) -> ImageWrite {
    ImageWrite {
        kind: match image.kind {
            RawKind::Missing => "missing".to_string(),
            RawKind::Regular => "regular".to_string(),
            RawKind::Symlink => "symlink".to_string(),
        },
        bytes: (image.kind == RawKind::Regular).then(|| image.bytes.clone()),
        mode: image.mode.map(i64::from),
        link_target: image
            .link_target
            .as_ref()
            .map(|target| lx_tui::platform::encode_path(target)),
        git_oid: None,
        worktree_root: None,
        git_dir: None,
        head_ref: None,
        head_oid: None,
    }
}

struct DbCasRecorder {
    db: Mutex<Database>,
    workspace: PathBuf,
    session_id: String,
    user_message_id: String,
    counter: Mutex<u64>,
}

impl DbCasRecorder {
    fn new(workspace: &Path) -> Self {
        let db_path = workspace.join(".verify_cas.db");
        let db = Database::open(&db_path).expect("open temp db");
        let model = ModelSnapshot {
            provider: "verify".into(),
            model: "verify-model".into(),
            variant: None,
        };
        let turn = db
            .begin_turn(workspace, None, "verify cas", &model)
            .expect("begin_turn");
        Self {
            db: Mutex::new(db),
            workspace: workspace.to_path_buf(),
            session_id: turn.session_id,
            user_message_id: turn.user_message_id,
            counter: Mutex::new(0),
        }
    }
}

impl MutationRecorder for DbCasRecorder {
    fn prepare(&self, mutation: &PreparedMutation) -> Result<MutationTicket, MutationError> {
        let mut seq = self.counter.lock().expect("counter lock");
        *seq += 1;
        let call_id = format!("call-verify-{}", *seq);
        let changes: Vec<PathMutationWrite> = mutation
            .paths
            .iter()
            .map(|p| PathMutationWrite {
                operation: p.operation.as_str().to_string(),
                path: lx_tui::platform::encode_path(&p.path),
                target_path: lx_tui::platform::encode_path(&p.target),
                anchor_path: None,
                anchor_canonical: None,
                before: raw_image_to_write(&p.before),
                planned_after: raw_image_to_write(&p.planned_after),
                expected_version: p.expected_version.clone(),
            })
            .collect();
        let db = self.db.lock().expect("db lock");
        let ticket: PreparedTicket = db
            .prepare_mutations(
                &self.workspace,
                &self.session_id,
                &self.user_message_id,
                &call_id,
                &changes,
            )
            .map_err(|e| MutationError::new("db_cas_error", e.to_string()))?;
        Ok(MutationTicket { ids: ticket.ids })
    }

    fn commit(
        &self,
        _ticket: MutationTicket,
        _observed: &ObservedMutation,
    ) -> Result<(), MutationError> {
        Ok(())
    }
}

fn make_mcp_tool(
    server: &str,
    raw_name: &str,
    read_only_hint: bool,
    destructive_hint: bool,
) -> McpToolEntry {
    McpToolEntry {
        server: server.to_string(),
        raw_name: raw_name.to_string(),
        qualified: format!("mcp__{server}__{raw_name}"),
        description: format!("Tool {raw_name} on {server}"),
        parameters: serde_json::json!({ "type": "object", "properties": {} }),
        read_only_hint,
        destructive_hint,
    }
}

// ============================================================================
// V5: Stale-read CAS 脑裂修复 + 外部修改分级策略（真实 SQLite prepare_mutations）
// ============================================================================

#[test]
fn v5_stale_read_cas_and_external_change_tiered_policy_e2e() {
    let dir = TempDir::new("v5-cas");
    let ws = dir.path();
    let unread_file = ws.join("unread_target.rs");
    let known_file = ws.join("known_target.rs");
    let tracked_file = ws.join("tracked_target.rs");
    fs::write(&unread_file, "fn one() -> i32 { 1 }\n").expect("write unread");
    fs::write(&known_file, "fn old_known() {}\n").expect("write known");
    fs::write(
        &tracked_file,
        "fn header() -> i32 { 10 }\nfn middle() -> i32 { 20 }\nfn footer() -> i32 { 30 }\n",
    )
    .expect("write tracked");

    let reads = Arc::new(ReadRegistry::default());
    reads.seed_known_path(ws, "known_target.rs");
    let recorder = DbCasRecorder::new(ws);
    let ctx = ToolContext::new(ws.to_path_buf()).with_reads(Arc::clone(&reads));

    // 1. 未曾 read 过的文件直接 edit：必须传真实 before token，通过真实 DB prepare_mutations CAS。
    let edit_unread = execute_with(
        &ctx,
        "edit",
        &serde_json::json!({
            "path": "unread_target.rs",
            "old_string": "fn one() -> i32 { 1 }",
            "new_string": "fn one() -> i32 { 11 }"
        })
        .to_string(),
        Some(&recorder),
    );
    assert!(
        matches!(edit_unread, ToolExecutionResult::Edit { .. }),
        "unread edit should succeed through DB CAS, got: {edit_unread:?}"
    );
    assert_eq!(
        fs::read_to_string(&unread_file).expect("read unread"),
        "fn one() -> i32 { 11 }\n"
    );

    // 2. is_known 文件直接 write：必须传真实 before token，通过真实 DB prepare_mutations CAS。
    let write_known = execute_with(
        &ctx,
        "write",
        &serde_json::json!({
            "path": "known_target.rs",
            "content": "fn new_known() {}\n"
        })
        .to_string(),
        Some(&recorder),
    );
    assert!(
        matches!(write_known, ToolExecutionResult::Write { .. }),
        "is_known write should succeed through DB CAS, got: {write_known:?}"
    );

    // 3. 先 read tracked_target.rs，再由外部进程修改 footer()（不影响 header()）。
    let read_res = execute(
        &ctx,
        "read",
        &serde_json::json!({ "path": "tracked_target.rs" }).to_string(),
    );
    assert!(matches!(read_res, ToolExecutionResult::Read { .. }));
    fs::write(
        &tracked_file,
        "fn header() -> i32 { 10 }\nfn middle() -> i32 { 20 }\nfn footer() -> i32 { 999 }\n",
    )
    .expect("external edit");

    // 3a. write 面对外部修改必须硬拒 StaleRead。
    let stale_write = execute_with(
        &ctx,
        "write",
        &serde_json::json!({
            "path": "tracked_target.rs",
            "content": "clobber\n"
        })
        .to_string(),
        Some(&recorder),
    );
    assert!(
        matches!(
            stale_write,
            ToolExecutionResult::Failed {
                code: ToolErrorCode::StaleRead,
                ..
            }
        ),
        "write after external modification must fail StaleRead, got: {stale_write:?}"
    );

    // 3b. apply_patch Delete 面对外部修改必须硬拒 StaleRead。
    let stale_delete = execute_with(
        &ctx,
        "apply_patch",
        &serde_json::json!({
            "patch": "*** Begin Patch\n*** Delete File: tracked_target.rs\n*** End Patch\n"
        })
        .to_string(),
        Some(&recorder),
    );
    assert!(
        matches!(
            stale_delete,
            ToolExecutionResult::Failed {
                code: ToolErrorCode::StaleRead,
                ..
            }
        ),
        "apply_patch Delete after external modification must fail StaleRead, got: {stale_delete:?}"
    );

    // 3c. edit 修改被外部改动的区域（footer 30 -> 40）必须报 StaleRead。
    let stale_edit_conflict = execute_with(
        &ctx,
        "edit",
        &serde_json::json!({
            "path": "tracked_target.rs",
            "old_string": "fn footer() -> i32 { 30 }",
            "new_string": "fn footer() -> i32 { 40 }"
        })
        .to_string(),
        Some(&recorder),
    );
    assert!(
        matches!(
            stale_edit_conflict,
            ToolExecutionResult::Failed {
                code: ToolErrorCode::StaleRead,
                ..
            }
        ),
        "edit on externally mutated region must fail StaleRead, got: {stale_edit_conflict:?}"
    );

    // 3d. edit 修改未冲突区域（header 10 -> 100）应放行并附带外部变更告警。
    let edit_non_conflict = execute_with(
        &ctx,
        "edit",
        &serde_json::json!({
            "path": "tracked_target.rs",
            "old_string": "fn header() -> i32 { 10 }",
            "new_string": "fn header() -> i32 { 100 }"
        })
        .to_string(),
        Some(&recorder),
    );
    match &edit_non_conflict {
        ToolExecutionResult::Edit { changes, .. } => {
            assert_eq!(changes.len(), 1);
            assert!(
                changes[0].external_change_warning,
                "expected external_change_warning=true"
            );
        }
        other => panic!("expected Edit success with warning, got: {other:?}"),
    }
    let model_out = format_for_model(&edit_non_conflict);
    assert!(
        model_out.to_lowercase().contains("modified externally")
            || model_out.to_lowercase().contains("warning"),
        "model output should surface external modification warning: {model_out}"
    );
    assert!(
        fs::read_to_string(&tracked_file)
            .expect("read tracked")
            .contains("fn header() -> i32 { 100 }")
    );
}

// ============================================================================
// V6: 原子批量 edits[]、gpt-6 路由、第 4 级缩进容错、精准诊断与 apply_patch 末尾空行重试
// ============================================================================

#[test]
fn v6_edit_atomic_batch_tier4_indent_diagnostics_and_apply_patch_eof_retry() {
    // 1. 多厂商模型路由：gpt-6 / gpt-5 -> apply_patch；Claude / DeepSeek / Gemini -> edit。
    assert!(uses_patch_edit_surface(None, Some("gpt-6-luna")));
    assert!(uses_patch_edit_surface(None, Some("gpt-5.6-luna")));
    assert!(uses_patch_edit_surface(None, Some("o3-codex")));
    assert!(!uses_patch_edit_surface(None, Some("deepseek-v4.1-flash")));
    assert!(!uses_patch_edit_surface(None, Some("claude-sonnet-4")));
    assert!(!uses_patch_edit_surface(None, Some("gemini-4-neon")));

    let dir = TempDir::new("v6-edit");
    let ws = dir.path();
    let batch_file = ws.join("batch.rs");
    fs::write(
        &batch_file,
        "// banner\nfn a() -> i32 { 1 }\nfn b() -> i32 { 2 }\n",
    )
    .expect("write batch.rs");
    let ctx = ToolContext::new(ws.to_path_buf());

    // 2. 原子批量 edits[]：2 个实质改动 + 1 个 no-op 跳过并附 Note。
    let batch_ok = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "path": "batch.rs",
            "edits": [
                { "old_string": "fn a() -> i32 { 1 }", "new_string": "fn a() -> i32 { 11 }" },
                { "old_string": "// banner", "new_string": "// banner" },
                { "old_string": "fn b() -> i32 { 2 }", "new_string": "fn b() -> i32 { 22 }" }
            ]
        })
        .to_string(),
    );
    match &batch_ok {
        ToolExecutionResult::Edit { skipped_noops, .. } => {
            assert_eq!(skipped_noops, &vec![2]);
        }
        other => panic!("expected batch edit success, got: {other:?}"),
    }
    let batch_text = format_for_model(&batch_ok);
    assert!(
        batch_text.contains("skipped no-op edit item(s)"),
        "expected skipped no-op note in output: {batch_text}"
    );
    assert_eq!(
        fs::read_to_string(&batch_file).expect("read batch"),
        "// banner\nfn a() -> i32 { 11 }\nfn b() -> i32 { 22 }\n"
    );

    // 3. 全空批量 edits[] 返回 NoChanges。
    let all_noop = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "path": "batch.rs",
            "edits": [
                { "old_string": "// banner", "new_string": "// banner" }
            ]
        })
        .to_string(),
    );
    assert!(matches!(
        all_noop,
        ToolExecutionResult::Failed {
            code: ToolErrorCode::NoChanges,
            ..
        }
    ));

    // 4. 中途失败零写入（第一项能匹配、第二项失败 -> 磁盘不变）。
    let before_rollback = fs::read_to_string(&batch_file).expect("read before rollback");
    let rollback = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "path": "batch.rs",
            "edits": [
                { "old_string": "fn a() -> i32 { 11 }", "new_string": "fn a() -> i32 { 999 }" },
                { "old_string": "nonexistent_anchor()", "new_string": "x" }
            ]
        })
        .to_string(),
    );
    assert!(matches!(rollback, ToolExecutionResult::Failed { .. }));
    assert_eq!(
        fs::read_to_string(&batch_file).expect("read after rollback"),
        before_rollback
    );

    // 5. 单点参数与 edits 互斥报错。
    let mutex_err = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "path": "batch.rs",
            "old_string": "a",
            "new_string": "b",
            "edits": [{ "old_string": "a", "new_string": "b" }]
        })
        .to_string(),
    );
    assert!(matches!(
        mutex_err,
        ToolExecutionResult::Failed {
            code: ToolErrorCode::InvalidArguments,
            ..
        }
    ));

    // 6. 第 4 级块缩进容错（文件用 4 空格，模型传 2 空格，保留嵌套相对缩进）+ 歧义拒绝。
    let indent_file = ws.join("indent.rs");
    fs::write(
        &indent_file,
        "fn wrap() {\n    if ok {\n        run_once();\n    }\n}\n",
    )
    .expect("write indent.rs");
    let tier4_ok = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "path": "indent.rs",
            "old_string": "  if ok {\n      run_once();\n  }",
            "new_string": "  if ok {\n      run_twice();\n  }"
        })
        .to_string(),
    );
    assert!(
        matches!(tier4_ok, ToolExecutionResult::Edit { .. }),
        "tier-4 indentation match should succeed, got: {tier4_ok:?}"
    );
    assert_eq!(
        fs::read_to_string(&indent_file).expect("read indent"),
        "fn wrap() {\n    if ok {\n        run_twice();\n    }\n}\n"
    );

    // 7. 行号前缀诊断 + already-applied 诊断。
    let diag_err = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "path": "batch.rs",
            "old_string": "2: fn a() -> i32 { 1 }",
            "new_string": "fn a() -> i32 { 11 }"
        })
        .to_string(),
    );
    let diag_msg = format_for_model(&diag_err);
    assert!(
        diag_msg.contains("line-number") || diag_msg.contains("line number"),
        "expected line-number prefix diagnostic: {diag_msg}"
    );
    assert!(
        diag_msg.contains("already") || diag_msg.contains("new_string"),
        "expected already-applied diagnostic: {diag_msg}"
    );

    // 8. apply_patch 末尾多余空行自动剥离重试。
    let eof_file = ws.join("eof.txt");
    fs::write(&eof_file, "alpha\nbeta\n").expect("write eof.txt");
    let patch_eof = execute(
        &ctx,
        "apply_patch",
        &serde_json::json!({
            "patch": "*** Begin Patch\n*** Update File: eof.txt\n@@\n alpha\n-beta\n+BETA\n \n*** End Patch\n"
        })
        .to_string(),
    );
    assert!(
        matches!(patch_eof, ToolExecutionResult::Edit { .. }),
        "apply_patch trailing empty-line retry should succeed, got: {patch_eof:?}"
    );
    assert_eq!(
        fs::read_to_string(&eof_file).expect("read eof"),
        "alpha\nBETA\n"
    );
}

// ============================================================================
// V7: read 软越界、offset=0 归一、not_found 建议、大文件流式切片与目录软链 [dir]
// ============================================================================

#[test]
fn v7_read_soft_eof_zero_offset_suggestions_large_stream_and_symlink_dir() {
    let dir = TempDir::new("v7-read");
    let ws = dir.path();
    fs::create_dir_all(ws.join("src/widget")).expect("mkdir");
    fs::write(ws.join("src/widget.rs"), "line1\nline2\nline3\n").expect("write widget.rs");
    fs::write(ws.join("src/widget/helper.rs"), "pub fn h() {}\n").expect("write helper.rs");
    fs::create_dir_all(ws.join("real_sub")).expect("mkdir real_sub");
    #[cfg(unix)]
    std::os::unix::fs::symlink(ws.join("real_sub"), ws.join("link_to_sub"))
        .expect("create dir symlink");

    let ctx = ToolContext::new(ws.to_path_buf()).with_reads(Arc::new(ReadRegistry::default()));

    // 1. offset == 0 归一化为 1-based 输出。
    let zero_res = execute(
        &ctx,
        "read",
        &serde_json::json!({ "path": "src/widget.rs", "offset": 0, "limit": 2 }).to_string(),
    );
    match &zero_res {
        ToolExecutionResult::Read {
            start_line,
            end_line,
            content,
            ..
        } => {
            assert_eq!(*start_line, 1);
            assert_eq!(*end_line, 2);
            assert!(content.starts_with("1: line1\n2: line2"));
        }
        other => panic!("expected Read result, got: {other:?}"),
    }

    // 2. 文件 offset > total_lines 返回软成功提示（携带 total_lines 与 file_version）。
    let file_eof = execute(
        &ctx,
        "read",
        &serde_json::json!({ "path": "src/widget.rs", "offset": 50, "limit": 10 }).to_string(),
    );
    assert!(
        matches!(
            file_eof,
            ToolExecutionResult::Read {
                offset_past_eof: Some(50),
                total_lines: 3,
                version: Some(_),
                ..
            }
        ),
        "expected soft offset_past_eof for file with version, got: {file_eof:?}"
    );
    let file_eof_text = format_for_model(&file_eof);
    assert!(
        file_eof_text.contains("3 total lines") && file_eof_text.contains("offset <= 3"),
        "unexpected soft eof text: {file_eof_text}"
    );

    // 3. 目录 offset > entries 返回软成功提示（用 entries 措辞）。
    let dir_eof = execute(
        &ctx,
        "read",
        &serde_json::json!({ "path": "src/widget", "offset": 99, "limit": 10 }).to_string(),
    );
    assert!(matches!(
        dir_eof,
        ToolExecutionResult::Read {
            offset_past_eof: Some(99),
            ..
        }
    ));
    let dir_eof_text = format_for_model(&dir_eof);
    assert!(
        dir_eof_text.contains("entries"),
        "directory soft eof should mention entries: {dir_eof_text}"
    );

    // 4. not_found 建议：mod.rs <-> .rs、同级近邻、:line 选择器误用。
    let mod_missing = execute(
        &ctx,
        "read",
        &serde_json::json!({ "path": "src/widget/mod.rs" }).to_string(),
    );
    let mod_msg = format_for_model(&mod_missing);
    assert!(
        mod_msg.contains("Did you mean") && mod_msg.contains("widget.rs"),
        "expected mod.rs -> .rs suggestion: {mod_msg}"
    );

    let selector_missing = execute(
        &ctx,
        "read",
        &serde_json::json!({ "path": "src/widget.rs:1-2" }).to_string(),
    );
    let sel_msg = format_for_model(&selector_missing);
    assert!(
        sel_msg.contains("offset") && sel_msg.contains("limit"),
        "expected :line selector guidance: {sel_msg}"
    );

    // 5. 目录软链准确标为 [dir]。
    #[cfg(unix)]
    {
        let root_dir = execute(
            &ctx,
            "read",
            &serde_json::json!({ "path": "." }).to_string(),
        );
        let root_text = format_for_model(&root_dir);
        assert!(
            root_text.contains("[dir]") && root_text.contains("link_to_sub"),
            "symlink to directory should be marked [dir]: {root_text}"
        );
    }

    // 6. 超大文件（真实 >16 MiB 稀疏/顺序文本）显式 offset/limit 走流式切片，无分页则拒读。
    let big_file = ws.join("large_17m.log");
    {
        use std::io::Write;
        let mut f = fs::File::create(&big_file).expect("create big file");
        let chunk = "abcdefghij".repeat(100); // 1000 bytes + '\n' = 1001 bytes
        for i in 1..=17_000 {
            writeln!(f, "line-{i:05}-{chunk}").expect("write big line");
        }
    }
    let big_unpaged = execute(
        &ctx,
        "read",
        &serde_json::json!({ "path": "large_17m.log" }).to_string(),
    );
    assert!(
        matches!(
            big_unpaged,
            ToolExecutionResult::Failed {
                code: ToolErrorCode::TooLarge,
                ..
            }
        ),
        "unpaged >16MiB file must fail TooLarge, got: {big_unpaged:?}"
    );

    let big_paged = execute(
        &ctx,
        "read",
        &serde_json::json!({ "path": "large_17m.log", "offset": 16500, "limit": 3 }).to_string(),
    );
    match &big_paged {
        ToolExecutionResult::Read {
            large_file_slice,
            start_line,
            end_line,
            content,
            ..
        } => {
            assert!(*large_file_slice, "expected large_file_slice=true");
            assert_eq!(*start_line, 16500);
            assert_eq!(*end_line, 16502);
            assert!(content.contains("16500: line-16500-"));
        }
        other => panic!("expected streaming slice Read success, got: {other:?}"),
    }
}

// ============================================================================
// V8: PlanModeConfig 持久化、锁定校验与 MCP 五级优先级 + 条件 index_repository
// ============================================================================

#[test]
fn v8_plan_mode_config_persistence_validation_and_mcp_precedence() {
    let dir = TempDir::new("v8-plan-cfg");
    let cfg_path = dir.path().join("config/plan_mode.json");

    // 1. 尝试放开任何硬禁工具都必须校验失败。
    for (forbidden, _reason) in PLAN_LOCKED_FORBIDDEN_TOOLS {
        let mut bad = PlanModeConfig::default();
        bad.enabled_builtin_tools.insert((*forbidden).to_string());
        assert!(
            bad.validate().is_err(),
            "locked forbidden tool {forbidden} must fail validation"
        );
    }

    // 2. 合法配置原子落盘与重读一致。
    let mut cfg = PlanModeConfig::default();
    cfg.enabled_builtin_tools.remove("web_search");
    cfg.inspect_programs = BTreeSet::from(["git".to_string(), "ls".to_string()]);
    cfg.mcp_server_rules
        .insert("custom-srv".to_string(), PlanMcpRule::Allow);
    cfg.mcp_tool_rules
        .insert("custom-srv/dangerous".to_string(), PlanMcpRule::Deny);
    cfg.mcp_server_rules
        .insert("blocked-srv".to_string(), PlanMcpRule::Deny);
    cfg.mcp_tool_rules
        .insert("blocked-srv/safe_query".to_string(), PlanMcpRule::Allow);

    save_plan_mode_to(&cfg_path, &cfg).expect("save plan_mode.json");
    let loaded = load_plan_mode_or_default(&cfg_path).expect("load plan_mode.json");
    assert_eq!(loaded, cfg);

    // 3. MCP 优先级：Tool Deny > Tool Allow > Server Deny > Server Allow > Default。
    let srv_allowed_tool = make_mcp_tool("custom-srv", "list_items", false, false);
    let tool_denied = make_mcp_tool("custom-srv", "dangerous", true, false);
    let srv_denied_tool = make_mcp_tool("blocked-srv", "read_info", true, false);
    let tool_allowed = make_mcp_tool("blocked-srv", "safe_query", false, false);
    assert!(is_mcp_tool_allowed_in_plan(&srv_allowed_tool, &loaded));
    assert!(!is_mcp_tool_allowed_in_plan(&tool_denied, &loaded));
    assert!(!is_mcp_tool_allowed_in_plan(&srv_denied_tool, &loaded));
    assert!(is_mcp_tool_allowed_in_plan(&tool_allowed, &loaded));

    // 4. codebase-memory-mcp:index_repository 条件放行：persistence != true 放行，true 拦截。
    let idx_tool = make_mcp_tool("codebase-memory-mcp", "index_repository", false, false);
    assert!(is_mcp_tool_allowed_in_plan(
        &idx_tool,
        &PlanModeConfig::default()
    ));
    assert!(
        is_read_only_mcp_arguments(
            "codebase-memory-mcp",
            "index_repository",
            r#"{"repo_path":"."}"#
        )
        .is_ok()
    );
    assert!(
        is_read_only_mcp_arguments(
            "codebase-memory-mcp",
            "index_repository",
            r#"{"repo_path":".","persistence":false}"#
        )
        .is_ok()
    );
    assert!(
        is_read_only_mcp_arguments(
            "codebase-memory-mcp",
            "index_repository",
            r#"{"repo_path":".","persistence":true}"#
        )
        .is_err()
    );
}

// ============================================================================
// V9: inspect_command 扩展只读程序真实执行与安全拦截
// ============================================================================

#[tokio::test]
async fn v9_inspect_command_expanded_readonly_programs_and_safety_guards() {
    let dir = TempDir::new("v9-inspect");
    let ws = dir.path();
    fs::write(ws.join("a.txt"), "hello\nworld\n").expect("write a.txt");
    fs::write(ws.join("b.txt"), "hello\nrust\n").expect("write b.txt");

    // 初始化真实 git 仓库用于 git 只读子命令执行。
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(ws)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.email", "verify@example.com"]);
    git(&["config", "user.name", "Verify"]);
    git(&["add", "a.txt", "b.txt"]);
    git(&["commit", "-m", "initial"]);

    let all_allowed: BTreeSet<String> = PlanModeConfig::default().inspect_programs;

    // 1. 扩展只读程序真机执行均应成功（含 --ignored、-L/-ls、无起始路径 BSD find 及可读绝对路径）。
    let ok_cases = [
        serde_json::json!({"program": "git", "args": ["status", "--short", "--ignored"]}),
        serde_json::json!({"program": "git", "args": ["rev-parse", "--abbrev-ref", "HEAD"]}),
        serde_json::json!({"program": "git", "args": ["ls-files"]}),
        serde_json::json!({"program": "git", "args": ["show", "--stat", "HEAD"]}),
        serde_json::json!({"program": "git", "args": ["blame", "a.txt"]}),
        serde_json::json!({"program": "git", "args": ["branch", "--list"]}),
        serde_json::json!({"program": "git", "args": ["worktree", "list"]}),
        serde_json::json!({"program": "ls", "args": ["-la", ws.to_string_lossy()]}),
        serde_json::json!({"program": "stat", "args": ["a.txt"]}),
        serde_json::json!({"program": "file", "args": ["a.txt"]}),
        serde_json::json!({"program": "diff", "args": ["-u", "a.txt", "b.txt"]}),
        serde_json::json!({"program": "find", "args": ["-maxdepth", "1", "-name", "*.txt", "-ls"]}),
    ];
    for case in ok_cases {
        let raw = case.to_string();
        let _parsed = parse_inspect_args_with_allowed(&raw, Some(&all_allowed))
            .unwrap_or_else(|e| panic!("case {case} should parse, got: {e:?}"));
        let exec_res = execute_inspect_command_with_allowed(ws, &raw, Some(&all_allowed)).await;
        match exec_res {
            ToolExecutionResult::InspectCommand(res) => {
                // diff -u returns exit code 1 when files differ, all others return 0.
                assert!(
                    res.exit_code == 0 || (case["program"] == "diff" && res.exit_code == 1),
                    "unexpected exit_code {} for {case}",
                    res.exit_code
                );
            }
            other => panic!("case {case} should execute as InspectCommand, got: {other:?}"),
        }
    }

    // 2. 危险写/执行参数与禁用程序必须被硬拒。
    let blocked_cases = [
        serde_json::json!({"program": "git", "args": ["branch", "-D", "main"]}),
        serde_json::json!({"program": "git", "args": ["worktree", "add", "../wt"]}),
        serde_json::json!({"program": "find", "args": [".", "-exec", "rm", "{}", ";"]}),
        serde_json::json!({"program": "find", "args": [".", "-delete"]}),
        serde_json::json!({"program": "file", "args": ["-C", "a.txt"]}),
    ];
    for case in blocked_cases {
        assert!(
            parse_inspect_args_with_allowed(&case.to_string(), Some(&all_allowed)).is_err(),
            "dangerous case {case} must be rejected"
        );
    }

    // 3. 当 PlanModeConfig 仅允许 ["git"] 时，ls 必须被拒绝。
    let narrow = BTreeSet::from(["git".to_string()]);
    assert!(
        parse_inspect_args_with_allowed(
            &serde_json::json!({"program": "ls", "args": ["."]}).to_string(),
            Some(&narrow)
        )
        .is_err()
    );
}

// ============================================================================
// V10: Plan 模式工具声明面动态过滤联动 PlanModeConfig
// ============================================================================

#[test]
fn v10_plan_mode_schema_filtering_aligns_with_plan_mode_config() {
    let mut cfg = PlanModeConfig::default();
    cfg.enabled_builtin_tools.remove("web_search");
    cfg.enabled_builtin_tools.remove("spawn_agent");
    cfg.inspect_programs = BTreeSet::from(["git".to_string(), "ls".to_string()]);
    cfg.mcp_server_rules = BTreeMap::from([("alpha".to_string(), PlanMcpRule::Allow)]);
    cfg.mcp_tool_rules = BTreeMap::from([("alpha/mutate".to_string(), PlanMcpRule::Deny)]);

    let all_decls = builtin_tools_for_model(
        ToolSurface::Main,
        None,
        Some(("opencode-go", "deepseek-v4.1-flash")),
    );
    let empty_mcp = McpToolSnapshot::default();

    let filtered =
        filter_tools_for_work_mode_with_config(all_decls, WorkMode::Plan, false, &empty_mcp, &cfg);
    let names: Vec<&str> = filtered.iter().map(|d| d.name.as_str()).collect();

    assert!(names.contains(&"read"));
    assert!(names.contains(&"inspect_command"));
    assert!(names.contains(&"request_build"));
    assert!(!names.contains(&"web_search"));
    assert!(!names.contains(&"spawn_agent"));
    assert!(!names.contains(&"exec_command"));
    assert!(!names.contains(&"write_stdin"));

    // inspect_command 的 program enum 必须精确收窄为 ["git", "ls"]。
    let inspect_decl = filtered
        .iter()
        .find(|d| d.name == "inspect_command")
        .expect("inspect_command decl");
    let prog_enum = inspect_decl.parameters["properties"]["program"]["enum"]
        .as_array()
        .expect("program enum");
    let prog_strs: Vec<&str> = prog_enum.iter().filter_map(|v| v.as_str()).collect();
    assert_eq!(prog_strs, vec!["git", "ls"]);

    // MCP 策略一致性复核（与声明面同源）。
    let alpha_inspect = make_mcp_tool("alpha", "inspect_data", false, false);
    let alpha_mutate = make_mcp_tool("alpha", "mutate", true, false);
    let beta_write = make_mcp_tool("beta", "write_db", false, true);
    assert!(is_mcp_tool_allowed_in_plan(&alpha_inspect, &cfg));
    assert!(!is_mcp_tool_allowed_in_plan(&alpha_mutate, &cfg));
    assert!(!is_mcp_tool_allowed_in_plan(&beta_write, &cfg));
}

// ============================================================================
// V11: PROMPT_VERSION=lx-27 首步 enter_plan 契约、批量 edit 指引与动态 Plan 上下文
// ============================================================================

#[test]
fn v11_prompt_v27_plan_first_contract_and_dynamic_plan_context() {
    assert_eq!(PROMPT_VERSION, "lx-28");
    assert!(
        LX_SYSTEM_PROMPT.contains("enter_plan"),
        "system prompt must document first-step enter_plan"
    );
    assert!(
        LX_SYSTEM_PROMPT.contains("edits"),
        "system prompt must document batch edit(edits=[...])"
    );
    assert!(
        LX_SYSTEM_PROMPT.contains("glob"),
        "system prompt must document built-in glob tool"
    );

    let edit_spec = edit_replace_spec();
    assert!(
        edit_spec.parameters()["properties"]["edits"].is_object(),
        "edit tool schema must expose edits[]"
    );

    let cfg = PlanModeConfig {
        inspect_programs: BTreeSet::from(["git".to_string(), "ls".to_string(), "find".to_string()]),
        ..PlanModeConfig::default()
    };
    let empty_mcp = McpToolSnapshot::default();

    let ctx_text = render_plan_mode_context_with_tools(
        &["docs/feature/demo/design.md".to_string()],
        &cfg,
        &empty_mcp,
    );
    assert!(ctx_text.contains("find, git, ls"));
    assert!(ctx_text.contains("docs/feature/demo/design.md"));
}

// ============================================================================
// V12: 真实 SettingsService HTTP 服务 /api/plan-mode 契约与 Web 资产端到端验证
// ============================================================================

async fn http_roundtrip(port: u16, raw_request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect settings server");
    stream
        .write_all(raw_request.as_bytes())
        .await
        .expect("write http request");
    stream.shutdown().await.expect("shutdown write");
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.expect("read response");
    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
async fn v12_settings_http_api_plan_mode_and_web_assets_e2e() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let service = SettingsService::start(tx)
        .await
        .expect("start settings service");
    let port = service.port();
    let token = service.token().to_string();

    // 1. GET / 包含 Plan Mode 左侧 Tab、视图区与 /settings_plan.js 脚本引用。
    let html_resp = http_roundtrip(
        port,
        &format!(
            "GET /?token={token} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(html_resp.starts_with("HTTP/1.1 200"));
    assert!(html_resp.contains("id=\"tab-plan\""));
    assert!(html_resp.contains("id=\"view-plan\""));
    assert!(html_resp.contains("id=\"actions-plan\""));
    assert!(html_resp.contains("/settings_plan.js"));

    // 2. GET /settings_plan.js 返回 200 JS 且不含 innerHTML。
    let js_resp = http_roundtrip(
        port,
        &format!(
            "GET /settings_plan.js HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(js_resp.starts_with("HTTP/1.1 200"));
    assert!(js_resp.contains("/api/plan-mode"));
    assert!(!js_resp.contains(".innerHTML"));

    // 3. GET /api/plan-mode 未带 token 必须 403，带 token 返回 200 + 完整 catalog。
    let unauth = http_roundtrip(
        port,
        &format!(
            "GET /api/plan-mode HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(unauth.starts_with("HTTP/1.1 403"));

    let ok_get = http_roundtrip(
        port,
        &format!(
            "GET /api/plan-mode?token={token} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(ok_get.starts_with("HTTP/1.1 200"));
    let body = ok_get
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .expect("http body");
    let json: serde_json::Value = serde_json::from_str(body).expect("parse api json");
    assert!(json["catalog"]["requiredBuiltin"].is_array());
    assert!(json["catalog"]["configurableBuiltin"].is_array());
    assert!(json["catalog"]["inspectPrograms"].is_array());
    assert!(json["catalog"]["lockedForbidden"].is_array());

    // 4. PUT /api/plan-mode 试图放开硬禁工具 exec_command 必须返回 400（且不写盘）。
    let bad_payload = serde_json::json!({
        "enabledBuiltinTools": ["web_search", "exec_command"],
        "inspectPrograms": ["rg", "git"],
        "mcpServerRules": {},
        "mcpToolRules": {}
    })
    .to_string();
    let bad_put = http_roundtrip(
        port,
        &format!(
            "PUT /api/plan-mode?token={token} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            bad_payload.len(),
            bad_payload
        ),
    )
    .await;
    assert!(
        bad_put.starts_with("HTTP/1.1 400"),
        "PUT with locked exec_command must return 400, got: {bad_put}"
    );

    service.shutdown();
}

// ============================================================================
// V13: 内置 glob 工具、Plan 必选工具集成与 exec_command 多余 justification 容错
// ============================================================================

#[test]
fn v13_builtin_glob_plan_integration_and_exec_justification_tolerance() {
    let dir = TempDir::new("v13-glob");
    let ws = dir.path();
    fs::create_dir_all(ws.join("src/nested")).expect("mkdir");
    fs::write(ws.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");
    fs::write(ws.join("src/nested/mod.rs"), "pub fn m() {}\n").expect("write mod.rs");
    fs::write(ws.join("README.md"), "# demo\n").expect("write readme");

    let ctx = ToolContext::new(ws.to_path_buf());
    let res = execute(
        &ctx,
        "glob",
        &serde_json::json!({ "pattern": "**/*.rs" }).to_string(),
    );
    match &res {
        ToolExecutionResult::Glob {
            paths,
            total_matched,
            truncated,
            ..
        } => {
            assert_eq!(*total_matched, 2);
            assert!(!truncated);
            assert!(paths.iter().any(|p| p.ends_with("src/main.rs")));
            assert!(paths.iter().any(|p| p.ends_with("src/nested/mod.rs")));
        }
        other => panic!("expected Glob result, got: {other:?}"),
    }
    let out = format_for_model(&res);
    assert!(out.contains("Found 2 file(s) matching `**/*.rs`"));

    // Plan 模式必选工具必须包含 glob。
    assert!(
        lx_tui::config::plan_mode::PLAN_REQUIRED_BUILTIN_TOOLS.contains(&"glob"),
        "glob must be required in Plan mode"
    );

    // exec_command 未请求提权时附带 justification 不应再报错。
    let parsed = lx_tui::chat::tools::parse_exec_request(
        r#"{"cmd":"echo ok","justification":"checking output"}"#,
    )
    .expect("harmless justification should be ignored");
    assert!(parsed.escalation.is_none());
}

//! 读后版本保护的测试：token 稳定性、登记表隔离与四种拒绝路径。

use std::sync::Arc;

use super::*;
use crate::chat::tools::test_support::Fixture;
use crate::chat::tools::{ToolContext, ToolErrorCode, execute};

/// 同一镜像永远得到同一 token；任一字段变化都改变 token。
#[test]
fn version_token_is_stable_and_sensitive() {
    let image = RawImage::regular(b"one\n".to_vec(), Some(0o644));
    assert_eq!(version_token_of(&image), version_token_of(&image));

    let changed = RawImage::regular(b"two\n".to_vec(), Some(0o644));
    assert_ne!(version_token_of(&image), version_token_of(&changed));

    let mode_changed = RawImage::regular(b"one\n".to_vec(), Some(0o600));
    assert_ne!(version_token_of(&image), version_token_of(&mode_changed));

    let link = RawImage::symlink(std::path::PathBuf::from("/tmp/x"));
    assert_ne!(version_token_of(&image), version_token_of(&link));
    assert!(version_token_of(&image).starts_with(crate::platform::VERSION_PREFIX));
}

/// 由持久化字段重算必须与镜像 token 完全一致（跨进程持久化的前提）。
#[test]
fn version_token_from_parts_matches_image() {
    let image = RawImage::regular(b"abc".to_vec(), Some(0o755));
    let token = version_token_of(&image);
    assert_eq!(
        crate::platform::version_token_from_parts("regular", Some(b"abc"), Some(0o755), None),
        Some(token)
    );
    assert_eq!(
        crate::platform::version_token_from_parts("missing", None, None, None),
        Some(version_token_of(&RawImage::missing()))
    );
    let link = RawImage::symlink(std::path::PathBuf::from("/tmp/target"));
    let encoded = crate::platform::encode_path(std::path::Path::new("/tmp/target"));
    assert_eq!(
        crate::platform::version_token_from_parts("symlink", None, None, Some(&encoded)),
        Some(version_token_of(&link))
    );
    // 损坏的 kind 不参与 CAS。
    assert_eq!(
        crate::platform::version_token_from_parts("bogus", Some(b"x"), None, None),
        None
    );
}

/// 登记表按会话隔离：同一路径在不同会话里各自记录。
#[test]
fn registries_are_per_session() {
    drop_registry("sess-a");
    drop_registry("sess-b");
    let a = registry("sess-a");
    let b = registry("sess-b");
    let image = RawImage::regular(b"x".to_vec(), None);
    let token = a.record("key", "a.txt", &image, &image);
    assert_eq!(
        a.views_for("key").map(|(followed, _)| followed),
        Some(token)
    );
    assert_eq!(b.views_for("key"), None);
    drop_registry("sess-a");
    drop_registry("sess-b");
}

/// 读取后写：`read` 返回 token，`write` 带上它才成功。
#[test]
fn read_then_write_with_version_succeeds() {
    let fixture = Fixture::new("rv-ok");
    fixture.write("a.txt", "one\n");
    let ctx = fixture.ctx().with_reads(Arc::new(ReadRegistry::default()));
    let read = execute(&ctx, "read", r#"{"path":"a.txt"}"#);
    let token = read_token(&read);
    let arguments = serde_json::json!({
        "path": "a.txt",
        "content": "two\n",
        "read_version": token,
    })
    .to_string();
    let result = execute(&ctx, "write", &arguments);
    assert!(!result.is_failure(), "带上读版本必须允许覆盖：{result:?}");
    assert_eq!(fixture.read("a.txt"), "two\n");
}

/// 没读过就覆盖：拒绝且文件不变。
#[test]
fn write_without_read_is_rejected() {
    let fixture = Fixture::new("rv-noread");
    fixture.write("a.txt", "one\n");
    let ctx = fixture.ctx().with_reads(Arc::new(ReadRegistry::default()));
    let before = fixture.read_bytes("a.txt");
    let result = execute(&ctx, "write", r#"{"path":"a.txt","content":"two\n"}"#);
    assert_eq!(expect_code(&result), ToolErrorCode::StaleRead);
    assert_eq!(fixture.read_bytes("a.txt"), before, "拒绝必须零写入");
}

/// 读了之后被外部修改：写入时拒绝且保留外部内容。
#[test]
fn external_change_after_read_is_rejected() {
    let fixture = Fixture::new("rv-external");
    fixture.write("a.txt", "one\n");
    let ctx = fixture.ctx().with_reads(Arc::new(ReadRegistry::default()));
    let read = execute(&ctx, "read", r#"{"path":"a.txt"}"#);
    let token = read_token(&read);
    // 外部进程改了文件。
    fixture.write("a.txt", "external\n");
    let arguments = serde_json::json!({
        "path": "a.txt",
        "content": "mine\n",
        "read_version": token,
    })
    .to_string();
    let result = execute(&ctx, "write", &arguments);
    assert_eq!(expect_code(&result), ToolErrorCode::StaleRead);
    assert_eq!(fixture.read("a.txt"), "external\n", "拒绝必须零写入");
}

/// 伪造/过期的 token 同样被拒绝（票据不能自证）。
#[test]
fn forged_version_is_rejected() {
    let fixture = Fixture::new("rv-forged");
    fixture.write("a.txt", "one\n");
    let ctx = fixture.ctx().with_reads(Arc::new(ReadRegistry::default()));
    let _ = execute(&ctx, "read", r#"{"path":"a.txt"}"#);
    let arguments = serde_json::json!({
        "path": "a.txt",
        "content": "two\n",
        "read_version": "lxv1-00000000000000000000000000000000",
    })
    .to_string();
    let result = execute(&ctx, "write", &arguments);
    assert_eq!(expect_code(&result), ToolErrorCode::StaleRead);
    assert_eq!(fixture.read("a.txt"), "one\n");
}

/// 新文件：目标不存在时允许创建；提交前目标已出现则拒绝。
#[test]
fn create_requires_target_to_be_missing() {
    let fixture = Fixture::new("rv-create");
    let ctx = fixture.ctx().with_reads(Arc::new(ReadRegistry::default()));
    let result = execute(&ctx, "write", r#"{"path":"new.txt","content":"x\n"}"#);
    assert!(!result.is_failure(), "新文件无需读版本：{result:?}");
    assert_eq!(fixture.read("new.txt"), "x\n");

    // 目标是已存在的文件：即便内容“像是新建”，也必须先读。
    fixture.write("exists.txt", "old\n");
    let result = execute(&ctx, "write", r#"{"path":"exists.txt","content":"new\n"}"#);
    assert_eq!(expect_code(&result), ToolErrorCode::StaleRead);
    assert_eq!(fixture.read("exists.txt"), "old\n");
}

/// `edit` 不再强制未读文件先调 `read`（上下文匹配自证原文），但若已读且磁盘被外部篡改
/// 或传入伪造 `read_versions`，依然严格以 `StaleRead` 拦截并保持零写入。
#[test]
fn edit_allows_unread_but_guards_tracked_external_changes() {
    let fixture = Fixture::new("rv-edit");
    fixture.write("a.txt", "alpha\nbeta\n");
    let ctx = fixture.ctx().with_reads(Arc::new(ReadRegistry::default()));
    let patch = "*** Begin Patch\n*** Update File: a.txt\n@@\n-beta\n+gamma\n*** End Patch\n";
    let result = execute(
        &ctx,
        "edit",
        &serde_json::json!({ "patch": patch }).to_string(),
    );
    assert!(
        !result.is_failure(),
        "未读文件带精确补丁应直接放行：{result:?}"
    );
    assert_eq!(fixture.read("a.txt"), "alpha\ngamma\n");

    // 读后外部篡改：
    // 1. 旧上下文已失配时返回 StaleRead 且零写入；
    // 2. 若上下文仍唯一匹配当前文件，放行落盘并附带 external_change_warning。
    let read = execute(&ctx, "read", r#"{"path":"a.txt"}"#);
    let token = read_token(&read);
    fixture.write("a.txt", "alpha\nexternal\n");
    let patch_stale =
        "*** Begin Patch\n*** Update File: a.txt\n@@\n-gamma\n+delta\n*** End Patch\n";
    let blocked = execute(
        &ctx,
        "edit",
        &serde_json::json!({ "patch": patch_stale }).to_string(),
    );
    assert_eq!(expect_code(&blocked), ToolErrorCode::StaleRead);
    assert_eq!(fixture.read("a.txt"), "alpha\nexternal\n", "拒绝必须零写入");

    let patch_still_matches =
        "*** Begin Patch\n*** Update File: a.txt\n@@\n-external\n+mid\n*** End Patch\n";
    let warned = execute(
        &ctx,
        "edit",
        &serde_json::json!({ "patch": patch_still_matches }).to_string(),
    );
    let warned_changes = crate::chat::tools::test_support::expect_changes(&warned);
    assert!(warned_changes[0].external_change_warning);
    assert_eq!(fixture.read("a.txt"), "alpha\nmid\n");

    // 重新读取并带新 token 后成功且无告警。
    let reread = execute(&ctx, "read", r#"{"path":"a.txt"}"#);
    let fresh_token = read_token(&reread);
    assert_ne!(fresh_token, token);
    let patch_final = "*** Begin Patch\n*** Update File: a.txt\n@@\n-mid\n+delta\n*** End Patch\n";
    let arguments = serde_json::json!({
        "patch": patch_final,
        "read_versions": { "a.txt": fresh_token },
    })
    .to_string();
    let ok = execute(&ctx, "edit", &arguments);
    let ok_changes = crate::chat::tools::test_support::expect_changes(&ok);
    assert!(!ok_changes[0].external_change_warning);
    assert_eq!(fixture.read("a.txt"), "alpha\ndelta\n");
}

/// `write` 智能识别：0 字节空文件、`search` 命中、以及通过 `seed_known_path`（`@file`/历史）
/// 登记的文件直接放行；误传 read 行选择器被拦截。
#[test]
fn write_smart_eligibility_and_line_selector_guard() {
    let fixture = Fixture::new("rv-smart-write");
    fixture.write("empty.txt", "");
    fixture.write("searched.txt", "needle = 1\n");
    fixture.write("attached.txt", "from_at = true\n");
    fixture.write("untouched.txt", "secret = 42\n");

    let reads = Arc::new(ReadRegistry::default());
    let ctx = fixture.ctx().with_reads(Arc::clone(&reads));

    // 1. 0 字节空文件直接放行。
    let empty_res = execute(
        &ctx,
        "write",
        r#"{"path":"empty.txt","content":"filled\n"}"#,
    );
    assert!(
        !empty_res.is_failure(),
        "空文件覆写应直接放行：{empty_res:?}"
    );
    assert_eq!(fixture.read("empty.txt"), "filled\n");

    // 2. `search` 命中过的文件直接放行。
    let search_res = execute(&ctx, "search", r#"{"pattern":"needle","literal":true}"#);
    assert!(!search_res.is_failure(), "{search_res:?}");
    let searched_write = execute(
        &ctx,
        "write",
        r#"{"path":"searched.txt","content":"needle = 2\n"}"#,
    );
    assert!(
        !searched_write.is_failure(),
        "search 命中的文件应直接放行：{searched_write:?}"
    );
    assert_eq!(fixture.read("searched.txt"), "needle = 2\n");

    // 3. `@file` 附件或 `/resume` 历史种子登记的文件直接放行。
    reads.seed_known_path(&ctx.cwd, "attached.txt");
    let attached_write = execute(
        &ctx,
        "write",
        r#"{"path":"attached.txt","content":"updated\n"}"#,
    );
    assert!(
        !attached_write.is_failure(),
        "已知路径覆写应直接放行：{attached_write:?}"
    );
    assert_eq!(fixture.read("attached.txt"), "updated\n");

    // 4. 完全未接触过的非空已存在文件仍被 StaleRead 拦截。
    let untouched = execute(
        &ctx,
        "write",
        r#"{"path":"untouched.txt","content":"clobber\n"}"#,
    );
    assert_eq!(expect_code(&untouched), ToolErrorCode::StaleRead);
    assert_eq!(fixture.read("untouched.txt"), "secret = 42\n");

    // 5. 误传 `read` 行范围选择器（目标不存在）时拦截，避免生成带冒号废文件。
    let selector = execute(
        &ctx,
        "write",
        r#"{"path":"untouched.txt:1-10","content":"oops\n"}"#,
    );
    assert_eq!(expect_code(&selector), ToolErrorCode::InvalidArguments);
    assert!(!ctx.cwd.join("untouched.txt:1-10").exists());
}

/// 路径别名（`./a.txt` 与 `a.txt`）共享同一份读取版本。
#[test]
fn path_aliases_share_one_version() {
    let fixture = Fixture::new("rv-alias");
    fixture.write("a.txt", "one\n");
    let ctx = fixture.ctx().with_reads(Arc::new(ReadRegistry::default()));
    let read = execute(&ctx, "read", r#"{"path":"./a.txt"}"#);
    let token = read_token(&read);
    let arguments = serde_json::json!({
        "path": "a.txt",
        "content": "two\n",
        "read_version": token,
    })
    .to_string();
    let result = execute(&ctx, "write", &arguments);
    assert!(
        !result.is_failure(),
        "同一文件的两个写法必须共享版本：{result:?}"
    );
    assert_eq!(fixture.read("a.txt"), "two\n");
}

/// 符号链接：`read` 同时登记“跟随后的内容”与“目录项本身”，
/// 因此 `delete`（目录项语义）不会被误判为读取后外部修改。
#[cfg(unix)]
#[test]
fn symlink_read_records_both_views_for_delete() {
    let fixture = Fixture::new("rv-symlink-delete");
    let real = fixture.write("real.txt", "one\n");
    let link = fixture.join("link.txt");
    std::os::unix::fs::symlink(&real, &link).expect("symlink");
    let ctx = fixture.ctx().with_reads(Arc::new(ReadRegistry::default()));
    let read = execute(&ctx, "read", r#"{"path":"link.txt"}"#);
    let token = read_token(&read);
    // 用返回的 token 删除链接本身：目录项视图必须被接受。
    let patch = "*** Begin Patch\n*** Delete File: link.txt\n*** End Patch\n";
    let arguments = serde_json::json!({
        "patch": patch,
        "read_versions": { "link.txt": token },
    })
    .to_string();
    let result = execute(&ctx, "edit", &arguments);
    assert!(!result.is_failure(), "删除符号链接必须被允许：{result:?}");
    assert!(!fixture.exists("link.txt"), "链接本身必须被删除");
    assert_eq!(fixture.read("real.txt"), "one\n", "目标内容不得被删除");
}

/// 取出 `read` 结果的版本 token（测试辅助）。
fn read_token(result: &crate::chat::tools::ToolExecutionResult) -> String {
    match result {
        crate::chat::tools::ToolExecutionResult::Read {
            version: Some(version),
            ..
        } => version.clone(),
        other => panic!("expected read result with version, got {other:?}"),
    }
}

/// 取出失败错误码（测试辅助）。
fn expect_code(result: &crate::chat::tools::ToolExecutionResult) -> ToolErrorCode {
    match result {
        crate::chat::tools::ToolExecutionResult::Failed { code, .. } => *code,
        other => panic!("expected failure, got {other:?}"),
    }
}

/// 只有 `ToolContext` 的 cwd 语义参与相等比较（登记表是句柄）。
#[test]
fn context_equality_ignores_registry_handle() {
    let a = ToolContext::new("/tmp/x");
    let b = a.clone().with_reads(Arc::new(ReadRegistry::default()));
    assert_eq!(a, b);
    assert_ne!(a, ToolContext::new("/tmp/y"));
}

/// 读一次后省略 `read_version` / `read_versions` 可连续 `write` / `edit`，外部修改仍被拦截。
#[test]
fn read_then_write_and_edit_without_explicit_tokens_refresh_registry() {
    let fixture = Fixture::new("rv-refresh-chain");
    fixture.write("a.txt", "v1\n");
    let reads = Arc::new(ReadRegistry::default());
    let ctx = fixture.ctx().with_reads(Arc::clone(&reads));

    let first_read = execute(&ctx, "read", r#"{"path":"a.txt"}"#);
    let old_token = read_token(&first_read);

    // 1. 省略 read_version 覆写文件应成功并刷新 ReadRegistry。
    let write_res = execute(&ctx, "write", r#"{"path":"a.txt","content":"v2\nline2\n"}"#);
    assert!(
        !write_res.is_failure(),
        "省略 read_version 覆盖：{write_res:?}"
    );
    assert_eq!(fixture.read("a.txt"), "v2\nline2\n");

    // 2. 紧接着不传 read_versions 直接 edit 应成功，且再次刷新 ReadRegistry。
    let patch1 = "*** Begin Patch\n*** Update File: a.txt\n@@\n-v2\n+v3\n*** End Patch\n";
    let edit_res1 = execute(
        &ctx,
        "edit",
        &serde_json::json!({ "patch": patch1 }).to_string(),
    );
    assert!(!edit_res1.is_failure(), "write 后紧接 edit：{edit_res1:?}");
    assert_eq!(fixture.read("a.txt"), "v3\nline2\n");

    // 3. 连续第二次 edit 不重新 read 仍应成功。
    let patch2 =
        "*** Begin Patch\n*** Update File: a.txt\n@@\n-line2\n+line2-updated\n*** End Patch\n";
    let edit_res2 = execute(
        &ctx,
        "edit",
        &serde_json::json!({ "patch": patch2 }).to_string(),
    );
    assert!(!edit_res2.is_failure(), "连续第二次 edit：{edit_res2:?}");
    assert_eq!(fixture.read("a.txt"), "v3\nline2-updated\n");

    // 4. 若显式传入已过期的旧 token，仍必须被拒绝。
    let stale_edit = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "patch": "*** Begin Patch\n*** Update File: a.txt\n@@\n-v3\n+v4\n*** End Patch\n",
            "read_versions": { "a.txt": old_token },
        })
        .to_string(),
    );
    assert_eq!(expect_code(&stale_edit), ToolErrorCode::StaleRead);

    // 5. 外部进程修改磁盘内容后，省略 token 同样触发 StaleRead 拒绝写入。
    fixture.write("a.txt", "external-change\n");
    let blocked = execute(&ctx, "write", r#"{"path":"a.txt","content":"overwrite\n"}"#);
    assert_eq!(expect_code(&blocked), ToolErrorCode::StaleRead);
    assert_eq!(fixture.read("a.txt"), "external-change\n");
}

/// `write` 新建文件与 `edit *** Add File:` 成功后同步登记，随后可直接 `edit` 无需先 `read`。
#[test]
fn created_files_from_write_and_edit_add_are_immediately_editable() {
    let fixture = Fixture::new("rv-create-warm");
    let ctx = fixture.ctx().with_reads(Arc::new(ReadRegistry::default()));

    let created = execute(
        &ctx,
        "write",
        r#"{"path":"new_write.txt","content":"hello\nworld\n"}"#,
    );
    assert!(!created.is_failure(), "{created:?}");
    let edit_written = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "patch": "*** Begin Patch\n*** Update File: new_write.txt\n@@\n-world\n+rust\n*** End Patch\n"
        })
        .to_string(),
    );
    assert!(!edit_written.is_failure(), "{edit_written:?}");
    assert_eq!(fixture.read("new_write.txt"), "hello\nrust\n");

    let added = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "patch": "*** Begin Patch\n*** Add File: new_add.txt\n+alpha\n+beta\n*** End Patch\n"
        })
        .to_string(),
    );
    assert!(!added.is_failure(), "{added:?}");
    let edit_added = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "patch": "*** Begin Patch\n*** Update File: new_add.txt\n@@\n-beta\n+gamma\n*** End Patch\n"
        })
        .to_string(),
    );
    assert!(!edit_added.is_failure(), "{edit_added:?}");
    assert_eq!(fixture.read("new_add.txt"), "alpha\ngamma\n");
}

/// `Move to:` 与 `Delete File:` 成功后同步清理旧键、登记新目标；多文件部分失败时已落盘文件仍刷新。
#[test]
fn move_delete_and_partial_edit_keep_registry_accurate() {
    let fixture = Fixture::new("rv-move-del-partial");
    let src_path = fixture.write("src.txt", "one\ntwo\n");
    let gone_path = fixture.write("gone.txt", "bye\n");
    fixture.write("first.txt", "f1\n");
    fixture.write("second.txt", "s1\n");

    let reads = Arc::new(ReadRegistry::default());
    let ctx = fixture.ctx().with_reads(Arc::clone(&reads));
    let _ = execute(&ctx, "read", r#"{"path":"src.txt"}"#);
    let _ = execute(&ctx, "read", r#"{"path":"gone.txt"}"#);
    let _ = execute(&ctx, "read", r#"{"path":"first.txt"}"#);
    let _ = execute(&ctx, "read", r#"{"path":"second.txt"}"#);

    // 1. Move to: 移除旧键、登记新路径，可直接继续编辑 dst.txt。
    let mv_patch = "*** Begin Patch\n*** Update File: src.txt\n*** Move to: dst.txt\n@@\n-two\n+moved\n*** End Patch\n";
    let mv_res = execute(
        &ctx,
        "edit",
        &serde_json::json!({ "patch": mv_patch }).to_string(),
    );
    assert!(!mv_res.is_failure(), "{mv_res:?}");
    assert!(
        reads.views_for(&canonical_key(&src_path)).is_none(),
        "旧路径应被移除"
    );
    let edit_dst = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "patch": "*** Begin Patch\n*** Update File: dst.txt\n@@\n-moved\n+moved-twice\n*** End Patch\n"
        })
        .to_string(),
    );
    assert!(!edit_dst.is_failure(), "{edit_dst:?}");
    assert_eq!(fixture.read("dst.txt"), "one\nmoved-twice\n");

    // 2. Delete File: 移除登记；若外部重造同名文件，不读直接写必须被拒。
    let del_patch = "*** Begin Patch\n*** Delete File: gone.txt\n*** End Patch\n";
    let del_res = execute(
        &ctx,
        "edit",
        &serde_json::json!({ "patch": del_patch }).to_string(),
    );
    assert!(!del_res.is_failure(), "{del_res:?}");
    assert!(
        reads.views_for(&canonical_key(&gone_path)).is_none(),
        "删除后应移除登记"
    );
    fixture.write("gone.txt", "recreated-externally\n");
    let write_recreated = execute(
        &ctx,
        "write",
        r#"{"path":"gone.txt","content":"clobber\n"}"#,
    );
    assert_eq!(expect_code(&write_recreated), ToolErrorCode::StaleRead);

    // 3. 多文件补丁 hunk 1 成功、hunk 2 失配失败：first.txt 登记必须已刷新，可直接继续 edit。
    let partial_patch = "*** Begin Patch\n*** Update File: first.txt\n@@\n-f1\n+f2\n*** Update File: second.txt\n@@\n-missing-line\n+s2\n*** End Patch\n";
    let partial_res = execute(
        &ctx,
        "edit",
        &serde_json::json!({ "patch": partial_patch }).to_string(),
    );
    assert_eq!(
        expect_code(&partial_res),
        ToolErrorCode::PatchContextMismatch
    );
    assert_eq!(fixture.read("first.txt"), "f2\n");
    let follow_first = execute(
        &ctx,
        "edit",
        &serde_json::json!({
            "patch": "*** Begin Patch\n*** Update File: first.txt\n@@\n-f2\n+f3\n*** End Patch\n"
        })
        .to_string(),
    );
    assert!(!follow_first.is_failure(), "{follow_first:?}");
    assert_eq!(fixture.read("first.txt"), "f3\n");
}

/// 复现并验证 `stale read` 契约脑裂修复：
/// 模拟 `db::chat::rewind::prepare_mutations` 的严格 CAS 门槛（非 create/move_dst 必须带
/// `expected_version` 且与 `before` 镜像重算一致），确认未读 `edit`/`apply_patch`、
/// 0 字节 `write`、以及 `is_known` `write` 均填充锁内真实 token，不再误报 `stale read`。
#[test]
fn strict_db_cas_recorder_accepts_unread_edit_and_eligible_write() {
    use crate::chat::tools::execute_with;
    use crate::chat::tools::mutation::{
        MutationError, MutationRecorder, MutationTicket, ObservedMutation, PreparedMutation,
    };

    struct StrictCasRecorder;
    impl MutationRecorder for StrictCasRecorder {
        fn prepare(&self, mutation: &PreparedMutation) -> Result<MutationTicket, MutationError> {
            for change in &mutation.paths {
                let op = change.operation.as_str();
                if !matches!(op, "create" | "move_dst") && change.expected_version.is_none() {
                    return Err(MutationError::new("stale_read", "stale read"));
                }
                if let Some(expected) = change.expected_version.as_deref() {
                    let actual = crate::platform::version_token_of(&change.before);
                    if actual != expected {
                        return Err(MutationError::new("stale_read", "stale read"));
                    }
                }
            }
            Ok(MutationTicket {
                ids: vec![1; mutation.paths.len()],
            })
        }
        fn commit(
            &self,
            _ticket: MutationTicket,
            _observed: &ObservedMutation,
        ) -> Result<(), MutationError> {
            Ok(())
        }
    }

    let fixture = Fixture::new("rv-strict-cas");
    fixture.write("unread_replace.txt", "hello\n");
    fixture.write("unread_patch.txt", "foo\nbar\n");
    fixture.write("unread_del.txt", "bye\n");
    fixture.write("empty.txt", "");
    let known = fixture.write("known.txt", "old\n");

    let reads = Arc::new(ReadRegistry::default());
    reads.mark_known(&canonical_key(&known));
    let ctx = fixture.ctx().with_reads(Arc::clone(&reads));
    let recorder = StrictCasRecorder;

    // 1. 未读文件 edit(replace) 必须通过严格 CAS recorder。
    let r1 = execute_with(
        &ctx,
        "edit",
        r#"{"path":"unread_replace.txt","old_string":"hello","new_string":"world"}"#,
        Some(&recorder),
    );
    assert!(!r1.is_failure(), "未读 edit 不应报 stale read：{r1:?}");
    assert_eq!(fixture.read("unread_replace.txt"), "world\n");

    // 2. 未读文件 apply_patch Update 与 Delete 均必须通过严格 CAS recorder。
    let r2 = execute_with(
        &ctx,
        "apply_patch",
        &serde_json::json!({
            "patch": "*** Begin Patch\n*** Update File: unread_patch.txt\n@@\n-bar\n+baz\n*** Delete File: unread_del.txt\n*** End Patch\n"
        })
        .to_string(),
        Some(&recorder),
    );
    assert!(
        !r2.is_failure(),
        "未读 apply_patch Update/Delete 不应报 stale read：{r2:?}"
    );
    assert_eq!(fixture.read("unread_patch.txt"), "foo\nbaz\n");
    assert!(!fixture.exists("unread_del.txt"));

    // 3. 0 字节空文件与 is_known 文件 write 均必须通过严格 CAS recorder。
    let r3 = execute_with(
        &ctx,
        "write",
        r#"{"path":"empty.txt","content":"filled\n"}"#,
        Some(&recorder),
    );
    assert!(!r3.is_failure(), "空文件 write 不应报 stale read：{r3:?}");
    assert_eq!(fixture.read("empty.txt"), "filled\n");

    let r4 = execute_with(
        &ctx,
        "write",
        r#"{"path":"known.txt","content":"updated\n"}"#,
        Some(&recorder),
    );
    assert!(!r4.is_failure(), "is_known write 不应报 stale read：{r4:?}");
    assert_eq!(fixture.read("known.txt"), "updated\n");

    // 4. 已读且外部修改的文件，write 全量覆盖仍必须硬拒 StaleRead。
    let _ = execute(&ctx, "read", r#"{"path":"known.txt"}"#);
    fixture.write("known.txt", "external-change\n");
    let r5 = execute_with(
        &ctx,
        "write",
        r#"{"path":"known.txt","content":"clobber\n"}"#,
        Some(&recorder),
    );
    assert_eq!(expect_code(&r5), ToolErrorCode::StaleRead);
    assert_eq!(fixture.read("known.txt"), "external-change\n");
}

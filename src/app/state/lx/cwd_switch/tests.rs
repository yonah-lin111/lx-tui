use std::path::PathBuf;

use super::*;
use crate::app::state::Lx;

fn make_record(id: &str, sequence: i64, from: &str, to: &str) -> CwdSwitchRecord {
    CwdSwitchRecord {
        id: id.to_string(),
        sequence,
        from_cwd: from.to_string(),
        to_cwd: to.to_string(),
        source: CwdSwitchSource::Tool,
        injected_prompt: format!("<system-update>cwd: {to}</system-update>"),
        created_at_ms: 1_700_000_000_000 + sequence,
    }
}

#[test]
fn notice_view_converts_from_record_and_back() {
    let record = make_record("csw-1", 3, "/repo/a", "/repo/b");
    let from_ref = CwdSwitchNoticeView::from(&record);
    assert_eq!(from_ref, CwdSwitchNoticeView::from_record(&record));
    assert_eq!(from_ref.to_record(), record);

    let from_owned = CwdSwitchNoticeView::from(record.clone());
    assert_eq!(from_owned, from_ref);
}

#[test]
fn toggle_and_toggle_range_validate_switch_ids() {
    let mut state = LxCwdSwitch::default();
    assert!(state.is_empty());
    assert!(!state.toggle("missing"));
    assert!(!state.is_expanded("missing"));

    let sw1 = CwdSwitchNoticeView::from(make_record("csw-1", 1, "/a", "/b"));
    let sw2 = CwdSwitchNoticeView::from(make_record("csw-2", 2, "/b", "/c"));
    state.push_switch(sw1.clone());
    state.push_switch(sw2.clone());
    assert!(!state.is_empty());

    assert!(state.toggle("csw-1"));
    assert!(state.is_expanded("csw-1"));
    assert!(state.is_range_expanded(&[sw1.clone(), sw2.clone()]));
    assert!(state.toggle("csw-1"));
    assert!(!state.is_expanded("csw-1"));
    assert!(!state.is_range_expanded(&[sw1, sw2]));

    let range_ids = vec!["csw-1".to_string(), "csw-2".to_string()];
    assert!(state.toggle_range(&range_ids));
    assert!(state.is_expanded("csw-1"));
    assert!(!state.is_expanded("csw-2"));
    assert!(state.toggle_range(&range_ids));
    assert!(!state.is_expanded("csw-1"));
    assert!(!state.toggle_range(&["unknown".to_string()]));
}

#[test]
fn set_switches_preserves_existing_expanded_and_reports_changes() {
    let mut state = LxCwdSwitch::default();
    let sw1 = CwdSwitchNoticeView::from(make_record("csw-1", 1, "/a", "/b"));
    let sw2 = CwdSwitchNoticeView::from(make_record("csw-2", 2, "/b", "/c"));

    assert!(state.set_switches(vec![sw1.clone(), sw2.clone()]));
    assert!(!state.set_switches(vec![sw1.clone(), sw2.clone()]));

    assert!(state.toggle("csw-1"));
    assert!(state.toggle("csw-2"));

    // 仅保留 csw-2：csw-1 的展开状态应被清理，csw-2 应保留。
    assert!(state.set_switches(vec![sw2]));
    assert!(!state.is_expanded("csw-1"));
    assert!(state.is_expanded("csw-2"));
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let unique = format!(
            "lx-tui-{prefix}-{}-{}",
            std::process::id(),
            crate::db::now_ms()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn approve_external_dir_deduplicates_normalized_and_canonical_paths() {
    let temp = TempDir::new("cwd-switch-approve");
    let first = temp.path().join("dir_a");
    std::fs::create_dir_all(&first).expect("create first");
    let canonical = crate::chat::tools::cwd::canonical_or_self(&first);
    let uncanonical = first.join("..").join("dir_a");

    let mut state = LxCwdSwitch::default();
    state.approve_external_dir(first);
    state.approve_external_dir(canonical);
    state.approve_external_dir(uncanonical);
    assert_eq!(state.approved_external_dirs.len(), 1);

    let other = temp.path().join("other");
    std::fs::create_dir_all(&other).expect("create other dir");
    state.approve_external_dir(other);
    assert_eq!(state.approved_external_dirs.len(), 2);

    state.clear_approved_external_dirs();
    assert!(state.approved_external_dirs.is_empty());
}

#[test]
fn reset_clears_all_cwd_switch_fields_and_sandbox_reset_clears_approved_dirs() {
    let mut lx = Lx::new();
    lx.cwd_switch.active_cwd = Some(PathBuf::from("/tmp/target"));
    lx.cwd_switch.mention_cwd = Some(PathBuf::from("/tmp/mention"));
    lx.cwd_switch.startup_cwd = Some(PathBuf::from("/tmp/startup"));
    lx.cwd_switch
        .approve_external_dir(PathBuf::from("/tmp/ext-a"));
    lx.cwd_switch
        .push_switch(CwdSwitchNoticeView::from(make_record(
            "csw-1", 1, "/a", "/b",
        )));
    assert!(lx.cwd_switch.toggle("csw-1"));

    lx.reset_session_sandbox_state();
    assert!(
        lx.cwd_switch.approved_external_dirs.is_empty(),
        "沙箱重置必须清空已批准的外部目录"
    );
    assert_eq!(
        lx.cwd_switch.active_cwd,
        Some(PathBuf::from("/tmp/target")),
        "沙箱重置不抹除当前生效目录"
    );
    assert_eq!(
        lx.cwd_switch.mention_cwd,
        Some(PathBuf::from("/tmp/mention")),
        "沙箱重置不抹除用户 /cd 设置的 @ 根目录"
    );
    assert_eq!(lx.cwd_switch.switches.len(), 1);

    lx.cwd_switch.reset();
    assert_eq!(lx.cwd_switch.active_cwd, None);
    assert_eq!(lx.cwd_switch.mention_cwd, None);
    assert_eq!(
        lx.cwd_switch.startup_cwd,
        Some(PathBuf::from("/tmp/startup")),
        "reset 保留窗格启动目录镜像"
    );
    assert!(lx.cwd_switch.approved_external_dirs.is_empty());
    assert!(lx.cwd_switch.switches.is_empty());
    assert!(lx.cwd_switch.expanded.is_empty());
}

#[test]
fn latest_user_switch_cwd_returns_most_recent_user_record_only() {
    assert_eq!(LxCwdSwitch::latest_user_switch_cwd(&[]), None);

    let tool_only = vec![make_record("csw-t1", 1, "/a", "/b")];
    assert_eq!(LxCwdSwitch::latest_user_switch_cwd(&tool_only), None);

    let mut user_b = make_record("csw-u1", 1, "/a", "/b");
    user_b.source = CwdSwitchSource::User;
    let tool_c = make_record("csw-t2", 2, "/b", "/c");
    let mut user_d = make_record("csw-u2", 3, "/c", "/d");
    user_d.source = CwdSwitchSource::User;

    assert_eq!(
        LxCwdSwitch::latest_user_switch_cwd(&[user_b.clone(), tool_c.clone()]),
        Some(PathBuf::from("/b"))
    );
    assert_eq!(
        LxCwdSwitch::latest_user_switch_cwd(&[user_b, tool_c, user_d]),
        Some(PathBuf::from("/d"))
    );
}

#[test]
fn persisted_mention_cwd_recovers_draft_cd_with_empty_or_tool_only_records() {
    use std::path::Path;

    // 1. 无记录且 effective_cwd 为 None：返回 None。
    assert_eq!(LxCwdSwitch::persisted_mention_cwd(&[], None), None);

    // 2. 草稿态 `/cd /B` 后首条消息落库（无 agent_cwd_switch 行，agent_session.cwd = /B）：回退 effective_cwd。
    assert_eq!(
        LxCwdSwitch::persisted_mention_cwd(&[], Some(Path::new("/b"))),
        Some(PathBuf::from("/b"))
    );

    // 3. 草稿态 `/cd /B` 后 Agent 调用 `change_directory(/C)`（仅 [Tool(/B -> /C)]）：回退首条记录 from_cwd (/B)。
    let tool_after_draft = vec![make_record("csw-t1", 1, "/b", "/c")];
    assert_eq!(
        LxCwdSwitch::persisted_mention_cwd(&tool_after_draft, Some(Path::new("/c"))),
        Some(PathBuf::from("/b"))
    );

    // 4. 存在 User 记录时仍优先取最近一次 User 记录的 to_cwd。
    let mut user_d = make_record("csw-u2", 2, "/c", "/d");
    user_d.source = CwdSwitchSource::User;
    let tool_e = make_record("csw-t3", 3, "/d", "/e");
    assert_eq!(
        LxCwdSwitch::persisted_mention_cwd(
            &[tool_after_draft[0].clone(), user_d, tool_e],
            Some(Path::new("/e"))
        ),
        Some(PathBuf::from("/d"))
    );
}

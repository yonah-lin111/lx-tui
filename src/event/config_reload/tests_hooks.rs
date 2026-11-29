//! `DiskConfigWatcher` Hook 配置文件变更检测与热重载测试。

use std::fs;

use super::tests::{TempConfigDir, TestHarness, empty_state};
use super::*;
use crate::config::hooks::{
    HookDiscoveryPaths, HookHandlerConfig, HooksFile, MatcherGroup, save_hooks_file,
};

#[test]
fn hooks_json_and_hooks_state_changes_trigger_hooks_reload_and_suppress_mark_synced() {
    let dir = TempConfigDir::new("hooks-reload");
    let hooks_path = dir.paths.user_hooks.as_ref().expect("user_hooks path");
    let state_path = dir.paths.hooks_state.as_ref().expect("hooks_state path");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    streams.hooks.set_test_paths_override(HookDiscoveryPaths {
        user_path: Some(hooks_path.clone()),
        state_path: Some(state_path.clone()),
        ..HookDiscoveryPaths::default()
    });
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);

    let mut file = HooksFile::default();
    file.hooks.stop.push(MatcherGroup {
        matcher: None,
        hooks: vec![HookHandlerConfig::Command {
            command: "echo done".into(),
            command_windows: None,
            timeout_sec: Some(5),
            is_async: false,
            status_message: None,
            on_failure: None,
            additional_context_limit: None,
        }],
    });
    save_hooks_file(hooks_path, &file).expect("save hooks.json");

    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.hooks, "writing hooks.json must trigger hooks reload");

    // 修改 hooks_state.json 后调用 mark_synced -> 不应再重复触发
    fs::write(state_path, r#"{"hooks":{}}"#).expect("write state");
    watcher.mark_synced(&state);
    let after_sync = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(!after_sync.hooks, "mark_synced must suppress self-write");
}

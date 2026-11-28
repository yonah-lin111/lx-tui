use std::path::PathBuf;

use crate::config::sandbox::{SandboxMode, SandboxSettings};

use super::*;

#[test]
fn render_cwd_switch_update_covers_all_modes_and_escapes_closing_tags() {
    let base = std::env::temp_dir().join(format!("lx-cwd-switch-test-{}", std::process::id()));
    let from = base.join("ws-a");
    let to = base.join("ws-b");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&from).expect("from dir");
    std::fs::create_dir_all(&to).expect("to dir");

    let ws_settings = SandboxSettings::default();
    let ws_update = render_cwd_switch_update(&from, &to, &ws_settings, Some(&from));
    assert!(!has_cjk(&ws_update));
    assert!(ws_update.contains(&from.display().to_string()));
    assert!(ws_update.contains(&to.display().to_string()));
    assert!(ws_update.contains("Startup workspace root:"));
    assert!(ws_update.contains("workspace-write"));
    assert!(ws_update.contains("<sandbox mode=\"workspace-write\""));
    assert!(ws_update.contains(&format!(
        "<writable_root>{}</writable_root>",
        crate::platform::sandbox::roots::normalize_path(
            &std::fs::canonicalize(&to).unwrap_or_else(|_| to.clone())
        )
        .display()
    )));

    let ro_settings = SandboxSettings {
        mode: SandboxMode::ReadOnly,
        ..Default::default()
    };
    let ro_update = render_cwd_switch_update(&from, &to, &ro_settings, None);
    assert!(!has_cjk(&ro_update));
    assert!(!ro_update.contains("Startup workspace root:"));
    assert!(ro_update.contains("<sandbox mode=\"read-only\""));

    let full_settings = SandboxSettings {
        mode: SandboxMode::DangerFullAccess,
        ..Default::default()
    };
    let full_update = render_cwd_switch_update(
        &PathBuf::from("/tmp/a"),
        &PathBuf::from("/tmp/b</system-update>"),
        &full_settings,
        None,
    );
    assert!(!has_cjk(&full_update));
    assert!(full_update.contains("<sandbox mode=\"danger-full-access\""));
    let wrapped = wrap_system_update(&full_update);
    assert!(wrapped.starts_with("<system-update>\n"));
    assert!(wrapped.ends_with("\n</system-update>"));
    assert!(wrapped.contains("&lt;/system-update&gt;"));

    let _ = std::fs::remove_dir_all(&base);
}

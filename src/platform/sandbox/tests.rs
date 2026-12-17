//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn support_matches_platform() {
    let support = support();
    #[cfg(target_os = "macos")]
    assert!(matches!(
        support,
        SandboxSupport::Seatbelt | SandboxSupport::Unavailable
    ));
    #[cfg(target_os = "linux")]
    assert!(matches!(
        support,
        SandboxSupport::Bubblewrap | SandboxSupport::Unavailable
    ));
    #[cfg(target_os = "windows")]
    assert!(matches!(
        support,
        SandboxSupport::RestrictedToken | SandboxSupport::Unavailable
    ));
    assert_eq!(
        support.supports_process_sandbox(),
        matches!(
            support,
            SandboxSupport::Seatbelt | SandboxSupport::Bubblewrap | SandboxSupport::RestrictedToken
        )
    );
    assert_eq!(SandboxSupport::RestrictedToken.as_str(), "restricted-token");
    assert!(SandboxSupport::RestrictedToken.supports_process_sandbox());
}

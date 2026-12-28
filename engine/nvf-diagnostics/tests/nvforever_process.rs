//! The report uploader checks both process liveness and the executable name.
//! This integration target keeps the game prefix after the library split.
#![cfg(any(windows, target_os = "linux"))]

use nvf_diagnostics::reports::upload::still_running;

#[test]
fn this_process_is_still_running() {
    assert!(still_running(std::process::id()));
    assert!(!still_running(u32::MAX - 3));
}

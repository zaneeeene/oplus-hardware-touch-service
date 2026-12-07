//! Shared Android power-wake helpers.
//!
//! OPlus power policy does not reliably wake Android from a raw uinput
//! `KEY_WAKEUP`, even when the touch driver reports it successfully. This is
//! the path used by the working raise-to-wake daemon: hold a short wake lock
//! and ask the power service to wake the device explicitly.

use std::process::{Command, Stdio};
use std::time::Duration;

/// Hold an expiring wake lock so the AP cannot suspend while the power command
/// is being delivered. Failure is non-fatal because some vendor policies only
/// permit the power-service path.
pub fn hold_wake_lock(name: &str, duration: Duration) {
    let timeout_ns = duration.as_nanos().min(u64::MAX as u128) as u64;
    let request = format!("{name} {timeout_ns}");
    let _ = std::fs::write("/sys/power/wake_lock", request);
}

/// Release an explicitly held wake lock before its timeout expires.
pub fn release_wake_lock(name: &str) {
    let _ = std::fs::write("/sys/power/wake_unlock", name);
}

/// Request a full Android wake through the power service.
///
/// This matches the proven `oplus-hardware-raise2wake` injection and avoids
/// treating a driver-emitted `KEY_WAKEUP` as proof that Android resumed.
pub fn request_power_wakeup() -> Result<(), String> {
    request_power_command(&["power", "wakeup", "0"])
}

/// Request sleep explicitly; never toggle the device's current power state.
pub fn request_power_sleep() -> Result<(), String> {
    request_power_command(&["power", "sleep"])
}

fn request_power_command(arguments: &[&str]) -> Result<(), String> {
    let description = format!("cmd {}", arguments.join(" "));
    let result = Command::new("/system/bin/cmd")
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();

    match result {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(format!(
            "{description} exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Err(error) => Err(format!("{description} failed: {error}")),
    }
}

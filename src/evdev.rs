//! Linux input-device discovery and FocalTech DT2W control.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Equivalent to `sendevent <path> 0 1 5` (enable) or `0 1 4` (disable).
/// Write exactly one native input_event; never create a missing device node.
pub fn set_dt2w(path: &Path, enable: bool) -> io::Result<()> {
    let mut device = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    // Zero the timestamp and any ABI padding before exposing the event as bytes.
    let mut event: libc::input_event = unsafe { std::mem::zeroed() };
    event.type_ = 0; // EV_SYN
    event.code = 1; // SYN_CONFIG
    event.value = if enable { 5 } else { 4 };
    let bytes = unsafe {
        std::slice::from_raw_parts(
            &event as *const libc::input_event as *const u8,
            std::mem::size_of::<libc::input_event>(),
        )
    };
    device.write_all(bytes)
}

/// Return the configured device when usable, otherwise discover an input
/// event node whose kernel name or handler matches one of `keywords`.
pub fn configured_or_discover(configured: &Path, keywords: &[&str]) -> Option<PathBuf> {
    if configured.exists() {
        return Some(configured.to_path_buf());
    }
    discover_input_device(keywords)
}

/// Inspect `/proc/bus/input/devices` and return the first matching event node.
pub fn discover_input_device(keywords: &[&str]) -> Option<PathBuf> {
    let table = std::fs::read_to_string("/proc/bus/input/devices").ok()?;
    let keywords: Vec<String> = keywords.iter().map(|s| s.to_ascii_lowercase()).collect();

    for block in table.split("\n\n") {
        let lower = block.to_ascii_lowercase();
        if !keywords.iter().any(|keyword| lower.contains(keyword)) {
            continue;
        }

        for line in block.lines() {
            let Some(handlers) = line.strip_prefix("H: Handlers=") else {
                continue;
            };
            for handler in handlers.split_whitespace() {
                if handler.starts_with("event") {
                    let path = PathBuf::from("/dev/input").join(handler);
                    if path.exists() {
                        return Some(path);
                    }
                }
            }
        }
    }
    None
}

pub fn find_touchscreen() -> Option<PathBuf> {
    discover_input_device(&[
        "touchscreen",
        "touch screen",
        "touch_dev",
        "nt36",
        "focaltech",
        "ft3",
        "ft5",
        "goodix",
        "synaptics",
        "sec_ts",
        "ili2",
        "ili9",
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dt2w_writes_native_syn_config_events_without_creating_nodes() {
        let path = std::env::temp_dir().join(format!(
            "oplus-touch-evdev-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert_eq!(
            set_dt2w(&path, true).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert!(!path.exists());

        std::fs::File::create(&path).unwrap();
        for (enable, value) in [(true, 5), (false, 4)] {
            set_dt2w(&path, enable).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(bytes.len(), std::mem::size_of::<libc::input_event>());
            let event =
                unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast::<libc::input_event>()) };
            assert_eq!(event.time.tv_sec, 0);
            assert_eq!(event.time.tv_usec, 0);
            assert_eq!(event.type_, 0);
            assert_eq!(event.code, 1);
            assert_eq!(event.value, value);
        }
        std::fs::remove_file(path).unwrap();
    }
}

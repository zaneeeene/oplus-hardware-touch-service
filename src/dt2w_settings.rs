//! Read-only Oplus double-tap SettingsProvider compatibility.

use std::io::Read;
use std::os::fd::AsRawFd;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Dt2wSettingsSnapshot {
    pub modern: Option<bool>,
    pub legacy: Option<bool>,
    pub gestures_disabled: Option<bool>,
    // These are probed for diagnosis. Their meaning differs across ports;
    // neither is an inverted DT2W flag or an assumed double-tap bitmask.
    pub double_touch_off: Option<String>,
    pub screen_off_gesture_state: Option<String>,
}

impl Dt2wSettingsSnapshot {
    pub fn resolve(&self) -> Option<bool> {
        if self.gestures_disabled == Some(true) {
            Some(false)
        } else {
            self.modern.or(self.legacy)
        }
    }

    pub fn source(&self) -> &'static str {
        if self.gestures_disabled == Some(true) {
            "disable_gestures"
        } else if self.modern.is_some() {
            "oplus_customize_gesture_double_touch_on"
        } else if self.legacy.is_some() {
            "oplus_customize_gesture_double_touch"
        } else {
            "compiled default (Oplus DT2W keys absent)"
        }
    }
}

pub fn parse_dt2w_settings(listing: &str) -> Result<Dt2wSettingsSnapshot, String> {
    let mut snapshot = Dt2wSettingsSnapshot::default();
    let mut seen = std::collections::HashSet::new();
    for line in listing.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let target = match key {
            "oplus_customize_gesture_double_touch_on" => &mut snapshot.modern,
            "oplus_customize_gesture_double_touch" => &mut snapshot.legacy,
            "disable_gestures" => &mut snapshot.gestures_disabled,
            "oplus_customize_gesture_double_touch_off" => {
                snapshot.double_touch_off = Some(value.to_owned());
                continue;
            }
            "oplus_screen_off_gesture_state" => {
                snapshot.screen_off_gesture_state = Some(value.to_owned());
                continue;
            }
            _ => continue,
        };
        if !seen.insert(key) {
            return Err(format!("duplicate DT2W setting {key}"));
        }
        *target = match value.trim() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            "null" | "" => None,
            "-1" if key == "oplus_customize_gesture_double_touch_on" => None,
            _ => return Err(format!("invalid boolean for DT2W setting {key}")),
        };
    }
    Ok(snapshot)
}

/// One bounded settings call supplies a consistent snapshot for the current
/// Android user. Drain stdout while waiting so a large secure table cannot
/// fill the pipe and hang shutdown. Never log unrelated secure values.
pub fn read_dt2w_settings() -> Result<Dt2wSettingsSnapshot, String> {
    // Call the native `cmd` entry point rather than the `settings` shell
    // wrapper. The wrapper needs shell/app_process execution that a vendor or
    // ODM daemon domain does not have.
    let mut child = Command::new("/system/bin/cmd")
        .args(["settings", "--user", "current", "list", "secure"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("could not read DT2W settings: {error}"))?;
    let result = (|| {
        let mut stdout = child.stdout.take().ok_or("settings stdout unavailable")?;
        let fd = stdout.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err("could not configure settings output".to_owned());
        }
        let started = Instant::now();
        let mut bytes = Vec::new();
        let mut eof = false;
        let mut status = None;
        loop {
            let mut buffer = [0u8; 4096];
            loop {
                match stdout.read(&mut buffer) {
                    Ok(0) => {
                        eof = true;
                        break;
                    }
                    Ok(count) => {
                        if bytes.len() + count > 256 * 1024 {
                            return Err("settings output exceeded limit".to_owned());
                        }
                        bytes.extend_from_slice(&buffer[..count]);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => return Err("could not read settings output".to_owned()),
                }
            }
            if status.is_none() {
                status = child.try_wait().map_err(|error| error.to_string())?;
            }
            if let Some(status) = status {
                if !status.success() {
                    return Err(format!("settings exited with {status}"));
                }
                if eof {
                    return parse_dt2w_settings(
                        std::str::from_utf8(&bytes).map_err(|_| "invalid settings output")?,
                    );
                }
            }
            if started.elapsed() >= Duration::from_millis(1500) {
                return Err("DT2W settings read timed out".to_owned());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_keys_retain_the_compiled_default() {
        let snapshot = parse_dt2w_settings("unrelated_setting=1\n").unwrap();
        assert_eq!(snapshot.resolve(), None);
    }

    #[test]
    fn modern_value_wins_and_legacy_is_a_fallback() {
        for (listing, expected) in [
            ("oplus_customize_gesture_double_touch_on=0\noplus_customize_gesture_double_touch=1", false),
            ("oplus_customize_gesture_double_touch_on=1\noplus_customize_gesture_double_touch=0", true),
            ("oplus_customize_gesture_double_touch_on=-1\noplus_customize_gesture_double_touch=1", true),
            ("oplus_customize_gesture_double_touch=0", false),
        ] {
            assert_eq!(parse_dt2w_settings(listing).unwrap().resolve(), Some(expected));
        }
    }

    #[test]
    fn global_disable_overrides_per_gesture_and_default() {
        for listing in [
            "disable_gestures=1",
            "oplus_customize_gesture_double_touch_on=1\ndisable_gestures=1",
        ] {
            assert_eq!(parse_dt2w_settings(listing).unwrap().resolve(), Some(false));
        }
    }

    #[test]
    fn auxiliary_keys_are_probed_without_guessing_their_semantics() {
        let snapshot = parse_dt2w_settings(
            "oplus_screen_off_gesture_state=128\noplus_customize_gesture_double_touch_off=1",
        )
        .unwrap();
        assert_eq!(snapshot.resolve(), None);
        assert_eq!(snapshot.screen_off_gesture_state.as_deref(), Some("128"));
        assert_eq!(snapshot.double_touch_off.as_deref(), Some("1"));
    }

    #[test]
    fn malformed_authoritative_values_are_rejected() {
        for listing in [
            "oplus_customize_gesture_double_touch_on=2",
            "disable_gestures=-1",
            "oplus_customize_gesture_double_touch=garbage",
            "oplus_customize_gesture_double_touch_on=1\noplus_customize_gesture_double_touch_on=0",
        ] {
            assert!(parse_dt2w_settings(listing).is_err());
        }
    }
}

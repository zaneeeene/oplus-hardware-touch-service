# C++20 touch HAL

This directory contains a standalone C++20 translation of
`oplus-hardware-touch-service`. It does not link to, wrap, or invoke the Rust
library. The installed executable keeps the required name:

```text
vendor.oplus.hardware.touch-V2-service
```

The C++ implementation follows the current Rust behavior and uses the same
init service, SELinux domain, Binder service name, and vendor ZIP layout.
Install either the Rust or C++ build, never both at once.

## Architecture

The daemon is one executable with long-lived workers:

- `main.cpp` parses options, installs shutdown handling, starts the panel
  Binder service, and owns the `TouchHal` lifecycle.
- `hal.cpp` coordinates the gesture, AOD, and raise-to-wake managers.
- `gesture.cpp` discovers the touchscreen evdev node, classifies taps,
  arms `/proc/tp_gesture`, dispatches AOD preview, and requests DT2W wake.
- `doze.cpp` owns the `mi_display` doze-level ioctl and MIPI DCS brightness
  stabilization.
- `aod_defaults.cpp` applies the one-time and every-boot OPlus AOD settings
  through `/system/bin/cmd settings`.
- `panel_feature.cpp` registers the stable AIDL
  `IDisplayPanelFeature` service through `libbinder_ndk.so`.
- `raise_to_wake.cpp` discovers pickup sensors through `libandroid.so`, keeping
  the configured/Xiaomi sensor first and falling back to the MediaTek
  `xiaomi pick up sensor` string type or Android pickup gesture (type `25`).
  Wake-up sensor variants are preferred for all matches (the non-wake-up
  variant misses events during AP suspend). MediaTek's `xiaomi pick up sensor`
  uses inverted state values (`2.0` pickup, `1.0` lowered). The queue
  re-arms one-shot sensors after delivery. Valid pickup events consume and
  disable special-trigger sensors before the next arm cycle, matching the
  working Qualcomm helper. Successful transitions happen immediately; only
  failed operations wait five seconds before retrying.
- `xiaomi_touch.cpp`, `procfs.cpp`, `sysfs.cpp`, `evdev.cpp`, and
  `uinput.cpp` contain the kernel and input ABIs.

No runtime configuration file is used. Defaults are compiled from
`include/oplus_touch/config.hpp`.

`dt2w_settings.cpp` reads the current user's secure settings before gestures
start and every two seconds using `/system/bin/cmd settings`, not the shell
wrapper. `oplus_customize_gesture_double_touch_on` takes
priority over the legacy `oplus_customize_gesture_double_touch`, with
`disable_gestures=1` overriding both. Missing keys keep the compiled default;
invalid or failed reads keep the current state. `oplus_screen_off_gesture_state`
and `oplus_customize_gesture_double_touch_off` are probed for diagnostics,
without assuming bitmask or inverted-switch semantics. No settings are written.

NVT uses `/sys/touchscreen/double_tap` directly (`dt2w_sysfs_path`, `1`/`0`);
it does not need `/proc/tp_gesture`. Missing nodes are not created. DT2W also
uses the FocalTech evdev switch: the HAL writes the equivalent of
`sendevent /dev/input/event3 0 1 5` when enabling and `0 1 4` when disabling
or stopping. The device node is the compiled-in `dt2w_input_path`; the
Xiaomi touch, NVT, compatibility sysfs, and `/proc/tp_gesture` backends are
attempted independently. The software event gate follows the same setting.
Shared procfs stays armed for other enabled gestures; shutdown stops the
monitor before disabling backends. A complete backend failure is retried.

## Requirements

- Android NDK r26 or r27
- CMake 3.20 or newer
- A host-executable Clang/Clang++ with the NDK sysroot
- `zip`, `unzip`, `file`, and `readelf`

The build script supports both AArch64 Linux and x86_64 Linux hosts. On an
AArch64 host, the NDK's x86_64 compiler driver may not execute; the script
automatically finds a host Clang instead.

## Build

From the repository root:

```bash
export ANDROID_NDK_HOME=/path/to/android-ndk-r26d
./cpp-build.sh --variant both
```

Build one gesture backend:

```bash
./cpp-build.sh --variant stable
./cpp-build.sh --variant backlight
```

Environment overrides:

```text
ANDROID_NDK_HOME or ANDROID_NDK_ROOT   NDK location
CPP_CLANG                              host C compiler
CPP_CLANGXX                            host C++ compiler
ANDROID_API_LEVEL                      target API, default 30
CPP_BUILD_DIR                          build root, default build/cpp
CPP_OUT_DIR                            output root, default build/cpp/out
```

`--partition odm` (or `PARTITION=odm`) packages the same binary for `/odm/bin`
and `/odm/etc/init` under a separate output directory.

The script performs a host build first, runs the C++ logic tests and the
executable self-test, cross-compiles the requested Android variants, checks
the ELF type, interpreter, load alignment, and shared-library dependencies,
then creates the vendor ZIP and SHA-256 checksums.

The C++ build does not modify `target/` or the Rust output under `build/out/`.

## Stable and backlight variants

The common behavior is identical. The variants differ only in touchscreen
discovery and AOD-preview dispatch:

| Behavior | `stable` | `backlight` |
| --- | --- | --- |
| Common touchscreen names | Yes | Yes |
| `fts`/FocalTech name discovery | No | Yes |
| `panel0-backlight` fallback when tracing says ON | No | Yes |
| AOD preview command | `cmd input keyevent 134` | `/system/bin/input keyevent 134` |

Use `stable` unless the target panel needs the FTS/backlight fallback.

## Outputs

Stable:

```text
build/cpp/out/vendor.oplus.hardware.touch-V2-service
build/cpp/out/oplus-hardware-touch-service-cpp-vendor.zip
build/cpp/out/oplus-hardware-touch-service-cpp-SHA256SUMS
```

Backlight:

```text
build/cpp/out/backlight-gesture/vendor.oplus.hardware.touch-V2-service
build/cpp/out/backlight-gesture/oplus-hardware-touch-service-cpp-backlight-gesture-vendor.zip
build/cpp/out/backlight-gesture/oplus-hardware-touch-service-cpp-backlight-gesture-SHA256SUMS
```

Each vendor ZIP contains exactly:

```text
README.md
vendor/bin/vendor.oplus.hardware.touch-V2-service
vendor/etc/init/vendor.oplus.hardware.touch-V2-service.rc
```

The executable is an ELF64 AArch64 PIE for `/system/bin/linker64`, targets
Android API 30, uses 64 KiB ELF load alignment, and statically links the C++
runtime. It does not require `libc++_shared.so`.

## Vendor installation

Merge one ZIP's `vendor/` directory into the vendor image:

```text
/vendor/bin/vendor.oplus.hardware.touch-V2-service        root:root 0755
/vendor/etc/init/vendor.oplus.hardware.touch-V2-service.rc root:root 0644
```

The init `.rc` must exist before Android boots. For a rooted test device with
a writable vendor partition:

```bash
adb root
adb remount
adb push vendor/bin/vendor.oplus.hardware.touch-V2-service /vendor/bin/
adb push vendor/etc/init/vendor.oplus.hardware.touch-V2-service.rc /vendor/etc/init/
adb shell chown root:root /vendor/bin/vendor.oplus.hardware.touch-V2-service
adb shell chmod 0755 /vendor/bin/vendor.oplus.hardware.touch-V2-service
adb shell chown root:root /vendor/etc/init/vendor.oplus.hardware.touch-V2-service.rc
adb shell chmod 0644 /vendor/etc/init/vendor.oplus.hardware.touch-V2-service.rc
adb reboot
```

The init service does not hardcode `seclabel`; init enters the
`oplus_hardware_touch_service` domain through `file_contexts` and
`init_daemon_domain()`. The complete SELinux policy, `file_contexts`
(including the `/odm/bin` path), `service_contexts`, required permissions, and
service-manager rules are in the repository root
[`README.md`](../README.md#vendor-installation). Use those rules for both the
Rust and C++ builds.

## Runtime checks

```bash
getprop init.svc.oplus-touch-service
cat /proc/tp_gesture
service list | grep displaypanelfeature
logcat -s oplus-touch-service
```

Expected startup log messages include:

```text
Registered display panel capability service vendor.oplus.hardware.displaypanelfeature.IDisplayPanelFeature/default
AOD doze keeper started
Raise-to-wake selected name='...' string='xiaomi.sensor.pickup' ...
All touch services started
```

Check the service process and SELinux denials:

```bash
ps -A | grep vendor.oplus.hardware.touch-V2-service
dmesg | grep -E 'avc:.*oplus_hardware_touch_service'
```

The service is controlled by `vendor.touch.hal.enable`:

```bash
setprop vendor.touch.hal.enable 1
setprop vendor.touch.hal.enable 0
```

## Tests and diagnostics

Host logic tests:

```bash
ctest --test-dir build/cpp/host --output-on-failure
./build/cpp/host/bin/vendor.oplus.hardware.touch-V2-service --test
```

On-device sensor probe:

```bash
su -c '/vendor/bin/vendor.oplus.hardware.touch-V2-service \
  --diagnose-sensors --sensor-seconds 30'
```

The probe uses the daemon's sensor selection rules, prints each sensor's
reporting mode, and re-arms one-shot sensors so repeated lifts can be checked.
Only events with the selected sensor's type and handle are accepted. The
daemon wakes for finite pickup value `1.0` while off/dozing. Recognized Xiaomi
vendor sensors also stay available while on: a value `1.0` followed by `2.0`
can request sleep. Initial or repeated `2.0` cannot sleep the device. Both
actions share `oplus_customize_gesture_wake_up_arouse`; there is no new toggle.
Standard Android pickup sensors never request sleep, and vendor lowering
requires the hardware to actually emit both states. One-shot triggers skip the startup state grace period; special-trigger
sensors retain that grace period to suppress their initial state report.
Wake requests use `/system/bin/cmd power wakeup 0`, matching the working
Qualcomm helper's command. Sleep uses `cmd power sleep` and falls back to
Linux `KEY_SLEEP`, never a power-state toggle. The diagnostic probe only
prints events and does not send either power command.

Use the repository-root `tools/capture-aod-dt2w-logs.sh` for AOD, DT2W,
preview, brightness, and raise-to-wake captures.

## API compatibility

The binary targets API 30 and uses stable NDK/libc ABIs. It is expected to run
on API 35+ vendor images, but panel drivers, SELinux policy, servicemanager,
sensor HALs, and OPlus SystemUI behavior remain device-specific. On-device
verification is still required before treating a ROM build as supported.

## Verification status

Host tests and both AArch64 cross-builds are automated by `cpp-build.sh`.
Hardware behavior cannot be verified by a host build. In particular, verify
DT2W, single-tap AOD preview, classic/static AOD brightness, panoramic
full-screen all-day AOD, panel feature discovery, and raise-to-wake on the
actual Redmi Note 12 4G vendor image.

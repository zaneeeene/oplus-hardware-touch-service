# OPlus Hardware Touch Service for topaz

`oplus-hardware-touch-service` is a userspace HAL for the Redmi Note 12 4G
(`topaz`, SM6225). It replaces the broken userspace `xiaomi-touch` helper with
one Android/bionic executable and keeps all runtime behavior in the daemon and
init service. No companion shell script or user-installed helper is required.

The repository contains two independent implementations:

- the original Rust implementation in `src/`;
- a standalone C++20 translation in `cpp/` with no Rust FFI or wrapper.

Both implement the same touch, gesture, AOD, display-panel, and
raise-to-wake behavior. They are built separately, produce the same installed
executable name, and must not be installed at the same time.

The installed HAL executable uses the required name
`vendor.oplus.hardware.touch-V2-service`. Its init service is
`oplus-touch-service`; the shorter service name keeps the generated
`init.svc.*` property within Android's property-name limit.

The daemon does not modify or build a kernel. MiCode `topaz-t-oss` was used
only as an ABI reference; no other device kernel tree is touched.

## Features

- Arms kernel DT2W through NVT `/sys/touchscreen/double_tap`,
  `/proc/tp_gesture`, and the FocalTech evdev `SYN_CONFIG` switch, following
  available Oplus DT2W settings.
- Uses the `/dev/xiaomi-touch` `_IO('T', command)` misc ABI when present.
- Wakes screen-off gestures through `/system/bin/cmd power wakeup 0`, matching
  the working raise-to-wake injection instead of relying on a raw
  `KEY_WAKEUP`. The request is checked after 250 ms and retried once if the
  panel is still off/dozing; uinput remains a command-failure fallback.
- Uses FTS/FocalTech touchscreen discovery, a direct `panel0-backlight`
  screen-off fallback, and native `/system/bin/cmd input keyevent 134`
  AOD-preview dispatch in the single default gesture backend.
- Suppresses the DT2S immediate-rewake race: a tap sequence that starts while
  the display is awake cannot inject a wake key after the framework turns the
  display off.
- Supports single-tap AOD preview through Linux `KEY_F4` (Android keycode
  `134`), plus the touch driver's native `KEY_GOTO` signal.
- Keeps classic AOD/static-image/analog-clock styles visible through the
  `mi_display` doze level and MIPI DCS brightness commands.
- Follows the full-screen AOD fade when the panel exposes it, falls back to the
  classic AOD path as soon as the fade collapses, and performs at most one
  settled DBV fallback when DCS readback is unavailable.
- Serves `vendor.oplus.hardware.displaypanelfeature.IDisplayPanelFeature`
  feature `217` as `15` (panoramic, all-day, smooth transition, doze-direct)
  and feature `211` as `16` (local HBM UDFPS). This is what lets OPlus SystemUI
  keep full-screen/panoramic AOD enabled instead of using its temporary
  energy-saving path.
- Applies the OPlus full-screen/all-day AOD secure defaults once, then
  re-applies the every-boot AOD media capability flag. The current one-time
  marker is `oplus_touch_hal_aod_defaults_v3`; older builds with a stale marker
  automatically apply the corrected profile once.
- Discovers Qualcomm/Xiaomi and MediaTek pickup sensors through Android's
  sensor manager, including the standard Android pick-up gesture. Wake-up
  sensor variants are preferred so events still arrive while the AP is
  suspended. It follows the reference `oplus-hardware-raise2wake` activation
  cycle and uses `/system/bin/cmd power wakeup 0` with a uinput fallback.
- Uses the same raise-to-wake switch for put-down-to-sleep on supported Xiaomi
  vendor sensors that report pickup/lowering states. MediaTek's
  `xiaomi pick up sensor` uses inverted state values (`2.0` pickup, `1.0`
  lowered) compared with the Qualcomm Xiaomi hub (`1.0` pickup, `2.0`
  lowered). The standard Android pickup fallback remains wake-only.
- Reads Settings through the native `/system/bin/cmd settings` entry point
  instead of the `settings` shell wrapper, so DT2W and raise-to-wake setting
  probes work from a confined vendor/ODM daemon domain.

## Build outputs

The build produces:

```text
target/aarch64-linux-android/release/oplus-hardware-touch-service
build/out/vendor.oplus.hardware.touch-V2-service
build/out/oplus-hardware-touch-service-vendor.zip
build/out/oplus-hardware-touch-service-SHA256SUMS
```

Inside the release ZIP, files are arranged as:

```text
README.md
vendor/bin/vendor.oplus.hardware.touch-V2-service
vendor/etc/init/vendor.oplus.hardware.touch-V2-service.rc
```

The runtime configuration is compiled into the executable. The ZIP contains
only the installable vendor payload and this README; it has no config file,
installer metadata, helper script, or separate policy directory.

The executable is ELF64 AArch64 PIE, uses `/system/bin/linker64`, targets
Android API 30, and uses 64 KiB ELF load alignment. It uses only stable NDK
ABI symbols and has no dependency on the NDK clang compiler driver at runtime.

The target is an AArch64 build. The host may be AArch64 Linux; the supplied
`tools/android-linker.sh` uses Rust's native `rust-lld` because the NDK's
x86_64 clang driver cannot execute on that host.

The standalone C++ port builds into separate directories and does not replace
or remove any Rust artifact:

```text
build/cpp/out/vendor.oplus.hardware.touch-V2-service
build/cpp/out/oplus-hardware-touch-service-cpp-vendor.zip
build/cpp/out/oplus-hardware-touch-service-cpp-SHA256SUMS
```

The C++ source, architecture, and build details are documented in
[`cpp/README.md`](cpp/README.md).

## Build

```bash
cd oplus-hardware-touch-service
export ANDROID_NDK_HOME=/path/to/android-ndk-r26d
./build.sh
```

To package the payload for the ODM partition instead of vendor:

```bash
./build.sh --partition odm
```

The equivalent environment form is `PARTITION=odm ./build.sh`.

The script checks formatting, runs all tests, cross-builds the Android target,
verifies the ELF interpreter and page alignment, packages the HAL binary,
init service, and README, tests the ZIP, and writes fresh checksums. Generated
files stay under `build/` and `target/`.

GitHub Actions runs the host checks and the full Android build. Both AArch64
Linux hosts and conventional x86_64 GitHub runners are supported.

### C++ build

```bash
cd oplus-hardware-touch-service
export ANDROID_NDK_HOME=/path/to/android-ndk-r26d
./cpp-build.sh
```

Use `./cpp-build.sh --partition odm` to package the ODM payload.

`cpp-build.sh` locates the NDK and a host-executable Clang automatically, or
accepts `ANDROID_NDK_HOME`, `ANDROID_NDK_ROOT`, `CPP_CLANG`, and
`CPP_CLANGXX`. It supports an AArch64 Linux host as well as a conventional
x86_64 host. The script runs the host logic tests and executable self-test,
cross-builds the Android target, verifies the Android ELF properties,
packages the three-file vendor ZIP, and writes SHA-256 checksums.

## Repository layout

```text
etc/init/               Android init service (vendor payload)
etc/init-odm/           Android init service (ODM payload)
kernel/                 Optional kernel-interface reference stubs
sepolicy/               SELinux policy and file/service contexts
src/                    Rust daemon, compiled-in defaults, and HAL implementation
cpp/                    Standalone C++20 HAL translation and host tests
tools/                  Linker and on-device diagnostic tools
build.sh                Format, test, cross-build, package, and checksum
cpp-build.sh            C++ host-test, cross-build, verify, and package script
```

Compiled binaries, ZIP archives, `target/`, `build/`, and the generated
vendor tree are ignored by Git.

## Vendor installation

The ZIP is an install-only vendor payload. Its complete layout is:

```text
README.md
vendor/bin/vendor.oplus.hardware.touch-V2-service
vendor/etc/init/vendor.oplus.hardware.touch-V2-service.rc
```

Install the Rust ZIP or one C++ ZIP, never both. Every build uses the same
installed binary and init-service names, so merging two payloads would replace
one implementation with the other.

Merge the ZIP's `vendor/` directory into the vendor image. The final device
paths must be:

```text
/vendor/bin/vendor.oplus.hardware.touch-V2-service        root:root 0755
/vendor/etc/init/vendor.oplus.hardware.touch-V2-service.rc root:root 0644
```

For a quick test on a rooted device with a writable vendor partition:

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

For an ODM payload (`--partition odm`), merge the ZIP's `odm/` directory
instead:

```text
/odm/bin/vendor.oplus.hardware.touch-V2-service        root:root 0755
/odm/etc/init/vendor.oplus.hardware.touch-V2-service.rc root:root 0644
```

In both cases the matching `file_contexts` entry and the SELinux policy below
must be present in the ROM; simply copying the binary and `.rc` into an
enforcing vendor/ODM image leaves the service unable to start or access its
devices. The `.rc` file must exist before boot so Android init parses it.
Pushing the files into a running system is not enough by itself.

The AOSP prebuilt recipe is included in the source repository as `Android.mk`.

### Init service

The included init service already contains:

```text
service oplus-touch-service /vendor/bin/vendor.oplus.hardware.touch-V2-service --foreground
    class main
    user root
    group root system input
    capabilities SYS_RESOURCE
    disabled
```

The init service intentionally has no hardcoded `seclabel`. The
`oplus_hardware_touch_service` domain is entered automatically through the
`file_contexts` entry and `init_daemon_domain()` below. This matches standard
vendor init services and avoids a second, conflicting service label. Do not
change the service to `u:r:su:s0`.

### Required file_contexts

Add these entries to the device's vendor file contexts (both are present in
`sepolicy/oplus-hardware-touch-service-file_contexts`):

```text
/vendor/bin/vendor.oplus.hardware.touch-V2-service u:object_r:oplus_hardware_touch_service_exec:s0
/odm/bin/vendor.oplus.hardware.touch-V2-service u:object_r:oplus_hardware_touch_service_exec:s0
```

The `/odm/bin` line is required when installing the ODM payload
(`./build.sh --partition odm` or `./cpp-build.sh --partition odm`). Without the
matching `file_contexts` entry the service cannot start on an enforcing image.

In a ROM source tree, put it in the device vendor policy directory, normally
as a file such as `sepolicy/vendor/file_contexts`. After flashing the rebuilt
vendor image, the executable should report:

```bash
ls -Z /vendor/bin/vendor.oplus.hardware.touch-V2-service
# u:object_r:oplus_hardware_touch_service_exec:s0
```

### Required service_contexts

The display-panel AIDL service must be visible to SystemUI and
`system_server`, otherwise panoramic/full-screen AOD falls back to the
temporary energy-saving path. Add:

```text
vendor.oplus.hardware.displaypanelfeature.IDisplayPanelFeature/default u:object_r:oplus_hardware_touch_service_panel_service:s0
```

This is a vendor service context, normally placed in
`vendor/etc/selinux/vendor_service_contexts` in a ROM build.

### Required SELinux policy

Two forms are provided:

- `sepolicy/oplus-hardware-touch-service.cil` is the actual CIL snippet to
  append to the vendor image's `/vendor/etc/selinux/vendor_sepolicy.cil`.
  It targets vendor policy version `33.0` (`_33_0` type suffix). If
  `/vendor/etc/selinux/plat_sepolicy_vers.txt` is different, replace every
  `_33_0` suffix with the matching version suffix. Append `file_contexts` and
  `service_contexts` to `vendor_file_contexts` and `vendor_service_contexts`
  as well.
- `sepolicy/oplus-hardware-touch-service.te` is the equivalent source policy
  for ROM source builds with `BOARD_VENDOR_SEPOLICY_DIRS`.

For a direct vendor image/repack workflow:

```bash
cat sepolicy/oplus-hardware-touch-service.cil >> /vendor/etc/selinux/vendor_sepolicy.cil
cat sepolicy/oplus-hardware-touch-service-file_contexts >> /vendor/etc/selinux/vendor_file_contexts
cat sepolicy/oplus-hardware-touch-service-service_contexts >> /vendor/etc/selinux/vendor_service_contexts
```

The source policy assumes the standard topaz labels listed below; adapt the
device-label rules if your ROM uses different existing labels.

Source-policy equivalent for ROM source builds:

```te
type oplus_hardware_touch_service, domain;
type oplus_hardware_touch_service_exec, exec_type, vendor_file_type, file_type;
type oplus_hardware_touch_service_panel_service, service_manager_type, hal_service_type, protected_service;

init_daemon_domain(oplus_hardware_touch_service)

# /dev/xiaomi-touch and /proc/tp_gesture
allow oplus_hardware_touch_service touchfeature_device:chr_file rw_file_perms;
allow oplus_hardware_touch_service proc_touchpad:file rw_file_perms;
allow oplus_hardware_touch_service proc:file r_file_perms;

# Touchscreen evdev and uinput wake/preview injection. AOSP labels
# /dev/uinput as uhid_device; uinput_device is not a topaz policy type.
allow oplus_hardware_touch_service input_device:dir r_dir_perms;
allow oplus_hardware_touch_service input_device:chr_file rw_file_perms;
allow oplus_hardware_touch_service uhid_device:chr_file rw_file_perms;

# Xiaomi mi_display doze and DCS brightness interfaces.
allow oplus_hardware_touch_service graphics_device:dir r_dir_perms;
allow oplus_hardware_touch_service graphics_device:chr_file rw_file_perms;
allow oplus_hardware_touch_service vendor_sysfs_graphics:dir r_dir_perms;
allow oplus_hardware_touch_service vendor_sysfs_graphics:file rw_file_perms;
allow oplus_hardware_touch_service vendor_sysfs_graphics:lnk_file r_file_perms;

# Optional /sys/class/touch compatibility nodes.
allow oplus_hardware_touch_service vendor_sysfs_touch:dir r_dir_perms;
allow oplus_hardware_touch_service vendor_sysfs_touch:file rw_file_perms;
allow oplus_hardware_touch_service vendor_sysfs_touch:lnk_file r_file_perms;

# Raise-to-wake wake lock and logging.
allow oplus_hardware_touch_service sysfs_wake_lock:file rw_file_perms;
allow oplus_hardware_touch_service self:unix_stream_socket create_stream_socket_perms;
allow oplus_hardware_touch_service logd:unix_stream_socket connectto;
allow oplus_hardware_touch_service logd_socket:sock_file write;

# Screen state, boot state and vendor properties.
get_prop(oplus_hardware_touch_service, { debug_prop system_prop vendor_default_prop })

# Binder service registration and discovery by SystemUI/system_server.
allow oplus_hardware_touch_service servicemanager:binder { call transfer };
allow oplus_hardware_touch_service oplus_hardware_touch_service_panel_service:service_manager { add find };
allow platform_app oplus_hardware_touch_service_panel_service:service_manager find;
allow system_app oplus_hardware_touch_service_panel_service:service_manager find;
allow priv_app oplus_hardware_touch_service_panel_service:service_manager find;
allow system_server oplus_hardware_touch_service_panel_service:service_manager find;
allow platform_app oplus_hardware_touch_service:binder { call transfer };
allow system_app oplus_hardware_touch_service:binder { call transfer };
allow priv_app oplus_hardware_touch_service:binder { call transfer };
allow system_server oplus_hardware_touch_service:binder { call transfer };
allow oplus_hardware_touch_service platform_app:binder transfer;
allow oplus_hardware_touch_service system_app:binder transfer;
allow oplus_hardware_touch_service priv_app:binder transfer;
allow oplus_hardware_touch_service system_server:binder transfer;
allow platform_app oplus_hardware_touch_service:fd use;
allow system_app oplus_hardware_touch_service:fd use;
allow priv_app oplus_hardware_touch_service:fd use;
allow system_server oplus_hardware_touch_service:fd use;

# Android sensor-manager client for xiaomi.sensor.pickup.
allow oplus_hardware_touch_service sensorservice_service:service_manager find;
allow oplus_hardware_touch_service sensorservice_service:binder { call transfer };
allow oplus_hardware_touch_service system_server:binder { call transfer };
allow oplus_hardware_touch_service system_server:fd use;
allow system_server oplus_hardware_touch_service:binder transfer;
allow system_server oplus_hardware_touch_service:fd use;

# /system/bin/cmd for power wakeup, settings defaults and input injection.
allow oplus_hardware_touch_service system_file:file { execute execute_no_trans getattr map open read };
allow oplus_hardware_touch_service settings_service:service_manager find;
allow oplus_hardware_touch_service settings_service:binder { call transfer };
allow oplus_hardware_touch_service input_service:service_manager find;
allow oplus_hardware_touch_service input_service:binder { call transfer };
allow oplus_hardware_touch_service power_service:service_manager find;
allow oplus_hardware_touch_service power_service:binder { call transfer };
allow oplus_hardware_touch_service activity_service:service_manager find;
allow oplus_hardware_touch_service activity_service:binder { call transfer };
```

Add the vendor policy directory containing these files to
`BOARD_VENDOR_SEPOLICY_DIRS` in the device tree, then rebuild the vendor image
and SELinux policy. If your ROM does not use split vendor policy directories,
append these rules to the equivalent existing vendor policy files instead.

The policy intentionally reuses existing device labels:

```text
/dev/xiaomi-touch       -> touchfeature_device
input event nodes       -> input_device
/dev/uinput             -> uhid_device
/proc/tp_gesture        -> proc_touchpad
mi_display nodes        -> graphics_device / vendor_sysfs_graphics
touch sysfs nodes       -> vendor_sysfs_touch
```

Do not relabel these shared devices globally. If a label is missing on another
ROM, add a narrow rule for that existing type rather than changing the device
node's label.

### Permissions

The HAL must run as `root` with groups `root system input` and the
`SYS_RESOURCE` capability, as already declared in the included `.rc` file. It
needs access to:

```text
/dev/xiaomi-touch
/proc/tp_gesture
/dev/input/touchscreen0 or the discovered touchscreen event node
/dev/uinput
/dev/mi_display/disp_feature
/sys/devices/virtual/mi_display/.../doze_brightness
/sys/devices/virtual/mi_display/.../mipi_rw
/sys/class/backlight/panel0-backlight/brightness
/sys/class/touch/* (optional compatibility nodes)
/sys/power/wake_lock
/system/bin/cmd
```

The service registers
`vendor.oplus.hardware.displaypanelfeature.IDisplayPanelFeature/default` on
Binder and uses `cmd power wakeup`, `cmd input keyevent`, and
`cmd settings put` for gesture, AOD-preview, and AOD-default behavior.

### Verify installation

```bash
getprop init.svc.oplus-aod-support
getprop init.svc.oplus-touch-service
ps -A | grep vendor.oplus.hardware.touch-V2-service
logcat -s oplus-touch-service
dmesg | grep -E 'avc:.*oplus_hardware_touch_service'
```

`oplus-aod-support` should be `running`. `oplus-touch-service` should be
`running` only when `persist.vendor.touch.hal.enable=1` was set before boot. See
[Configuration](#configuration).

## Configuration

There is no runtime `config.json`. Rust defaults are defined in
`src/config.rs`; C++ defaults are defined in
`cpp/include/oplus_touch/config.hpp`. Both are compiled directly into the HAL
executable, so the service does not create or read anything under
`/vendor/etc/oplus-hardware-touch-service` and works with a read-only vendor
image. Change the relevant defaults and rebuild to produce a different
profile.

The executable is split into two long-lived init services:

- `oplus-aod-support` (`--aod-only`) always starts on `late-fs` and owns the
  display-panel capability service, AOD defaults, AOD doze/brightness keeper,
  and AOD touch mode. Full-screen and all-day AOD therefore keep working even
  when the touch HAL is disabled.
- `oplus-touch-service` (`--touch-only`) owns gestures, DT2W, and
  raise-to-wake. It is **boot-only opt-in**: it starts at `late-fs` only when
  `persist.vendor.touch.hal.enable=1` is set before boot. The persistent
  property survives reboots; changing it at runtime does not start or stop the
  service until the next reboot. Set it once with:

```bash
setprop persist.vendor.touch.hal.enable 1
# reboot to apply; use 0 and reboot to disable
```

It can also be pre-set in a boot-time vendor property source such as
`vendor/build.prop` or `PRODUCT_VENDOR_PROPERTIES`. When unset or `0`, only
AOD support runs. Running the executable without `--aod-only`/`--touch-only`
keeps the combined legacy behavior.

## Touch interfaces

### `/proc/tp_gesture`

On the Novatek/Xiaomi touch driver this is a boolean arming node:

```text
write 1 -> arm gesture engine (including DT2W)
write 0 -> disarm gesture engine
```

It is not a 64-bit gesture bitmap. The daemon preserves the boolean ABI and
the self-test checks it.

### `/dev/xiaomi-touch`

The misc device ABI is:

```text
_IO('T', 0) = SetCurValue
_IO('T', 7) = SetLongValue
```

The argument is an `int[256]`; `buf[0]` is the mode and `buf[1]` is the value.
If the device is absent, startup continues and procfs/evdev/sysfs paths remain
usable.

### Input, DT2W, and single-tap preview

The daemon discovers the touchscreen from `/proc/bus/input/devices` with a
config override. A userspace double tap is emitted only after two valid
releases within 350 ms and only when the tap sequence began while the display
was off or dozing.

Kernel `KEY_WAKEUP`, `KEY_POWER`, and `KEY_F4` reports trigger the gesture, but
are not treated as proof that Android resumed. OPlus power policy can accept
the input event while leaving the display off, so the daemon explicitly asks
the power service to wake. A second request is made after 250 ms only if the
display is still off or dozing.

Single-tap AOD preview defaults to gesture ID `35` (`action: aod_preview`,
`wake_screen: false`). It injects Android keycode `134` without waking the
device and is debounced to avoid duplicate previews.

### DT2W arming

The compiled `enable_dt2w` and `gestures.double_tap.enabled` flags permit
DT2W. Before gesture startup, then every two seconds, the HAL reads the
current Android user's secure SettingsProvider table. An explicit
`oplus_customize_gesture_double_touch_on` value takes priority; if absent,
`oplus_customize_gesture_double_touch` is used. `disable_gestures=1`
overrides both. Missing keys retain the compiled default; failed, malformed,
or timed-out reads preserve the current state. The HAL never writes them.
This priority follows the
[ColorOS DT2W bridge](https://github.com/YuKongA/ColorOS-AVD/blob/main/native/double_tap_wake/DoubleTapWake.java).

The reader also probes `oplus_screen_off_gesture_state` and
`oplus_customize_gesture_double_touch_off` for debug diagnostics. Neither has
a verified universal DT2W meaning: the former is not assumed to be a
double-tap bitmask, and the latter is not an inverted wake switch.

At startup and when the setting changes, independent backends are attempted:

- `/dev/xiaomi-touch` DT2W ioctl;
- NVT `/sys/touchscreen/double_tap`, written as `1` or `0` when present;
- the configured compatibility DT2W sysfs node, when present;
- the boolean `/proc/tp_gesture` engine;
- the FocalTech evdev `EV_SYN/SYN_CONFIG` switch, value `5` to enable or `4`
  to disable (equivalent to `sendevent /dev/input/event3 0 1 5` / `0 1 4`).

NVT does not require `/proc/tp_gesture`. Its dedicated path is compiled as
`dt2w_sysfs_path`; the FocalTech path is `dt2w_input_path`. Change them in
`src/config.rs` or `cpp/include/oplus_touch/config.hpp` for another kernel.
Missing sysfs/input nodes are never created as ordinary files. Runtime
`set_dt2w` succeeds when any backend accepts the state, and the monitor
retries a complete backend failure. The target ROM must grant access under
each node's actual SELinux label.

Turning DT2W off updates the dedicated switches and software event gate. A
shared `tp_gesture` engine stays armed when other configured gestures need
it, preserving single-tap and swipe support. Shutdown stops the Settings
monitor before disabling the backends. Missing Oplus keys therefore do not
silently disable DT2W on ports using different settings.

## AOD behavior

The daemon owns the `mi_display` doze keeper. When `debug.tracing.screen_state`
enters doze or doze-suspend:

- classic clocks/static images use doze level `1` and DBV `808`;
- full-screen AOD follows the panel fade where possible;
- if DCS readback is unavailable, the keeper still writes the desired AOD DBV
  instead of leaving the panel nearly black, with at most one settled fallback
  write per AOD entry;
- if the low framework fallback makes DCS read back the same value as the
  normal backlight node, the settled classic-AOD path still restores DBV
  `808`; this is the case which previously left AOD dim indefinitely;
- a full-screen fade that collapses below backlight register `40` switches to
  the classic path at the next dense DBV check rather than waiting for 300 ms,
  avoiding the black frame during the ON -> AOD transition;
- classic AOD checks DBV once at 300 ms, avoiding repeated brightness
  corrections while entering or leaving AOD;
- the panel doze level is re-applied if it is cleared during an extended AOD
  session;
- waking to the lockscreen sends `DOZE_OFF` immediately and rechecks it at
  300/800 ms, reapplying only if the AOD level survived or its node is absent.

The panel capability service is registered before the touch worker starts.
It returns a stable AIDL response in this order:

```text
status header + return 0 + int[] values
```

Unknown features and methods return an unknown transaction, matching the
reference service's fallback behavior. The service intentionally does not call
`AIBinder_markVintfStability`: the reference build does not define
`BINDER_STABILITY_SUPPORT`, and marking a local service VINTF-stable would
require a matching VINTF manifest entry.

### AOD defaults

The one-time secure settings are applied after `sys.boot_completed=1` and a
short delay. They are guarded by
`oplus_touch_hal_aod_defaults_v3`, so settings changed later in the UI are not
overwritten. The every-boot `aod_media_support=1` flag is applied again after
SystemUI starts.

The defaults are written with `/system/bin/cmd settings` and require the
service domain to be allowed to execute that command. If the ROM's policy
rejects the command, inspect `logcat -s oplus-touch-service` and merge the
corresponding `system_file` and service-manager permissions from the supplied
policy.

## Raise to wake

Raise-to-wake is enabled only when the OPlus setting is enabled:

```bash
settings put secure oplus_customize_gesture_wake_up_arouse 1
```

The daemon enumerates Android sensors and selects a known pickup sensor in
this order:

| Match | Wake-up preference |
| --- | --- |
| Configured string type (`xiaomi.sensor.pickup` by default) | Configured preference; wake-up by default |
| Xiaomi vendor type `33171036` (Qualcomm or MediaTek) | Configured preference; wake-up by default |
| MediaTek alias `xiaomi pick up sensor` | Wakeup first |
| Android type `25` or `android.sensor.pick_up_gesture` | Wakeup first |

If enumeration finds no match, discovery also tries the Xiaomi and Android
numeric types through `ASensorManager_getDefaultSensorEx`. Missing sensors
are retried while sensorservice starts. Names containing "pickup" alone do
not qualify, and tilt, accelerometer, and general motion sensors are not used
as pickup substitutes.

The selected sensor is armed while the screen is off/dozing and the setting
is enabled. Recognized Xiaomi vendor sensors are also monitored while the
screen is on so they can report put-down. Both directions use the existing
`oplus_customize_gesture_wake_up_arouse` switch; no separate toggle is needed.
Qualcomm `xiaomi.sensor.pickup` reports `1.0` for pickup and `2.0` for lowered;
MediaTek `xiaomi pick up sensor` reports the reverse (`2.0` pickup, `1.0`
lowered). Only a matched pickup value can request wake, and only while
off/dozing. A recognized vendor lowering value can request sleep only while on
and after an observed pickup in the enabled session. Initial/repeated lowering
reports, unknown screen state, and standard Android pickup-only sensors cannot
request sleep. Turning off the switch or rebuilding the queue clears the pickup
baseline. The setting is read with `/system/bin/cmd settings get`; transient
read failures keep the last known state instead of silently disabling the
feature.

Wake uses `/system/bin/cmd power wakeup 0`, including the trailing reference
argument. Sleep uses `/system/bin/cmd power sleep`, with a sleep-only Linux
`KEY_SLEEP` fallback if that command fails. It never toggles `KEY_POWER`.
After an accepted action, the daemon explicitly
disables an active sensor and checks screen/setting state before rearming.
Successful transitions have no five-second cooldown; only failed operations
are delayed before retrying.

Standard one-shot sensors (reporting mode `2`) automatically deactivate on
delivery and are rearmed when screen/setting state still permits, including
after rejected or debounced events. Their genuine trigger events bypass the
initial-state grace period. Special-trigger sensors (mode `3`, including the
MediaTek Xiaomi pickup sensor) remain armed until explicitly disabled; they
retain the initial-state grace period. A one-second wake lock is held only
after a real sensor event so the AP cannot suspend before the wake request is
delivered. The sensor queue is rebuilt after poll errors. Actual lowering
support depends on the vendor reporting both states; chip identity alone
cannot supply a missing lowering event. See also
[AOSPA's pickup/lowering implementation](https://github.com/AOSPA/android_packages_apps_ParanoidDoze/blob/uvite/src/co/aospa/doze/PickupSensor.java).

The Qualcomm activation behavior was checked against the supplied
`oplus-hardware-raise2wake` binary with SHA-256
`7e7481142cae92079f82984e2b9f7467415e3bd38b3a3349130138a5e4e9c50d`.
Standard pickup type/payload semantics follow the
[Android sensor contract](https://android.googlesource.com/platform/hardware/interfaces/+/refs/heads/main/sensors/1.0/types.hal)
and MediaTek's
[pickup driver](https://github.com/MiCode/Xiaomi_Kernel_OpenSource/blob/evergo-r-oss/drivers/misc/mediatek/sensors-1.0/situation/pickup_gesture/pickup_gesture.c).

Validation covers both implementations and simulated sensor probes in
Rust and C++: MediaTek vendor pickup with inverted values, repeated Android one-shot delivery,
default-only discovery, and rejection of unrelated tilt sensors. A live
MT6833 probe discovered and enabled the wake-up `xiaomi pick up sensor`
(type `33171036`, reporting mode `3`), but received no lift events during
the short capture. End-to-end wake and put-down sleep still require device
tests, including Qualcomm hardware. Additional tests cover NVT without
procfs, Settings precedence/fallback, invalid snapshots, lowering sequences,
and sleep-only input packets.

To disable the setting again:

```bash
settings put secure oplus_customize_gesture_wake_up_arouse 0
```

## Diagnostic capture

`tools/capture-aod-dt2w-logs.sh` collects the properties, Settings XML,
DT2W/raise-to-wake values, `/proc/tp_gesture`, input capabilities, panel
backlight/doze nodes, SELinux denials, bounded logcat, and bounded evdev
events. It then prompts for the screen-on, AOD, preview, immediate DT2W,
spammed DT2W, long full-screen AOD, and raise-to-wake probe steps:

```bash
su -c 'sh /sdcard/Download/capture-aod-dt2w-logs.sh /sdcard/Download/aod-dt2w-logs'
```

The script runs entirely on the device and needs root only through `su`. If it
is started as a normal shell or app user, it relaunches itself through `su`
automatically. Root is required for the Settings XML snapshots, panel nodes,
and kernel log. The default output directory is
`/sdcard/Download/aod-dt2w-logs-<UTC timestamp>`; if that location cannot be
created, it falls back to `/data/local/tmp`. Both logcat and evdev capture stop
when the seven-step sequence finishes, with a hard 15-minute limit.

The sensor-manager package identity is `vendor.oplus.hardware.raise2wake`,
matching the working reference binary's `ASensorManager_getInstanceForPackage`
path. The wake-up pickup sensor variant is preferred by default so events are
delivered while the AP is suspended.

If raise-to-wake does not arm, run the on-device sensor probe as root:

```bash
su -c '/vendor/bin/vendor.oplus.hardware.touch-V2-service \
  --diagnose-sensors --sensor-seconds 30'
```

It prints every Android sensor with its name, string type, numeric type,
handle, wake-up flag, and reporting mode, then subscribes to the selected pickup sensor for 30
seconds. Keep the screen off, leave the phone still, then lift it. The probe
temporarily holds a wake lock so AP suspend cannot hide the event stream; the
normal HAL also monitors capable vendor sensors while on and does not hold
a continuous lock. The probe uses the same Qualcomm/MediaTek discovery as the
daemon, rearms one-shot sensors so repeated lifts can be observed, and does
not inject wake or sleep commands or change the Settings switch. Also put
the phone down during the probe to check whether its sensor reports `2`.

## API 35+

Both binaries target API 30 and use only stable NDK/libc ABI symbols, so they
are expected to run on API 35+ vendor images. API 35 compatibility is not a
guarantee until verified on the target device with its actual SELinux policy,
service-manager behavior, panel driver, and OPlus SystemUI. Both ZIPs are
built with 64 KiB ELF load alignment to remain compatible with newer page
sizes.

## On-device verification

```bash
getprop init.svc.oplus-touch-service
logcat -s oplus-touch-service
cat /proc/tp_gesture
ls -lZ /dev/xiaomi-touch /dev/uinput /dev/mi_display/disp_feature
cat /proc/bus/input/devices
service list | grep displaypanelfeature
```

For a host-side self-test:

```bash
cargo run -- --test
./build/cpp/host/bin/vendor.oplus.hardware.touch-V2-service --test
```

The Rust self-test and the C++ self-test both check boolean
`/proc/tp_gesture` arming and do not claim that the node accepts a gesture
bitmap.

Hardware verdicts still require the target device. In particular, verify:

1. the panel service is listed after boot;
2. SystemUI keeps panoramic/full-screen AOD active beyond its old timeout;
3. classic AOD/static clocks are visible at DBV 808;
4. a DT2S tap sequence does not immediately re-wake;
5. single-tap preview works while the screen is off;
6. pickup wake works with the secure setting enabled.

## Sources and acknowledgements

This project was developed using the following public references and
device-behavior observations:

- [hoshikv/MiOplusFingerprint-rs commit `fa36acc`](https://github.com/hoshikv/MiOplusFingerprint-rs/commit/fa36acc074b1f29df5d2a6d3aa9cb7d031ffde3a)
  and [commit `6d15f27`](https://github.com/hoshikv/MiOplusFingerprint-rs/commit/6d15f27cb0a43f635c9f392b093fd53911d2a343)
  for AOD, gesture, and wake behavior references.
- [Xia-s-Projekt/oplus-touch-hal](https://github.com/Xia-s-Projekt/oplus-touch-hal)
  for OPlus touch-service structure, AIDL behavior, and gesture-watcher design
  references.
- [nischay12089/oplus-sensor-bridge](https://github.com/nischay12089/oplus-sensor-bridge)
  for sensor bridge, screen transition, flicker, and one-tap-preview behavior
  references.
- [MiCode/Xiaomi_Kernel_OpenSource branch `topaz-t-oss`](https://github.com/MiCode/Xiaomi_Kernel_OpenSource/tree/topaz-t-oss)
  for read-only topaz kernel ABI references covering `xiaomi-touch`,
  `mi_display`, touch input, and gesture interfaces.
- [oppo-source/android_kernel_oppo_sm6225](https://github.com/oppo-source/android_kernel_oppo_sm6225)
  for read-only SM6225-compatible touch and display interface references.
- [kquieter-debug/dt2w_rust](https://github.com/kquieter-debug/dt2w_rust)
  for investigating dynamic DT2W Settings/XML behavior. The current reader
  uses explicit modern/legacy keys and a compiled-default fallback.
- The locally supplied `oplus-hardware-raise2wake` binary was used as a
  behavioral reference for pickup-sensor selection and Android power-wake
  injection. It is not redistributed in this repository.

No unrelated device-kernel source or configuration was used or modified.
Kernel trees were consulted only for the SM6225/topaz interfaces relevant to
this userspace service.

## License

GPL-2.0-only. See [LICENSE](LICENSE).

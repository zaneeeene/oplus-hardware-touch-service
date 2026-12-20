//! Raise-to-wake through vendor and standard Android pickup sensors.
//!
//! The working `oplus-hardware-raise2wake` binary does not read an
//! accelerometer evdev node. It subscribes to the Android sensor manager's
//! `xiaomi.sensor.pickup` sensor, accepts `data[0] == 1.0` as "picked up", and
//! wakes the device with `/system/bin/cmd power wakeup 0`. That path survives AP
//! suspend because the vendor sensor HAL owns delivery.
//! MediaTek can expose that same vendor type as `xiaomi pick up sensor`, or
//! publish the standard Android pick-up gesture (type 25). Standard one-shot
//! sensors must be rearmed after delivery; Xiaomi special-trigger sensors
//! remain armed until explicitly disabled.

use std::ffi::{CStr, CString};
use std::fmt::Write as _;
use std::process::{Command, Stdio};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use log::{debug, info, warn};
use tokio::sync::broadcast;

use crate::config::RaiseToWakeConfig;
use crate::error::{TouchError, TouchResult};
use crate::screen_state::ScreenState;
use crate::sysfs::SysfsManager;
use crate::uinput::WakeInjector;
use crate::wake;

const ALOOPER_PREPARE_ALLOW_NON_CALLBACKS: i32 = 1;
const ALOOPER_POLL_ERROR: i32 = -4;
const EVENT_BATCH: usize = 8;
const POLL_TIMEOUT_MS: i32 = 500;
const SETTING_RECHECK: Duration = Duration::from_secs(2);
const DISCOVERY_WARNING_INTERVAL: Duration = Duration::from_secs(30);
const PICKUP_TYPE_CODE: i32 = 33171036;
const ANDROID_PICKUP_TYPE_CODE: i32 = 25;
const MTK_PICKUP_STRING_TYPE: &str = "xiaomi pick up sensor";
const ANDROID_PICKUP_STRING_TYPE: &str = "android.sensor.pick_up_gesture";
const REPORTING_MODE_ONE_SHOT: i32 = 2;

#[derive(Debug, Clone)]
pub struct RaiseToWakeEvent {
    pub timestamp: u64,
    pub value: f32,
}

#[repr(C)]
struct ASensorEvent {
    version: i32,
    sensor: i32,
    type_: i32,
    reserved0: i32,
    timestamp: i64,
    data: [f32; 16],
    flags: u32,
    reserved1: [i32; 3],
}

enum ASensorManager {}
enum ASensor {}
enum ASensorEventQueue {}
enum ALooper {}

type ALooperCallbackFunc = Option<unsafe extern "C" fn(i32, i32, *mut libc::c_void) -> i32>;

struct AndroidApi {
    _handle: *mut libc::c_void,
    get_instance: unsafe extern "C" fn(*const libc::c_char) -> *mut ASensorManager,
    get_sensor_list: unsafe extern "C" fn(*mut ASensorManager, *mut *const *const ASensor) -> i32,
    get_default_sensor: unsafe extern "C" fn(*mut ASensorManager, i32, bool) -> *const ASensor,
    get_type: unsafe extern "C" fn(*const ASensor) -> i32,
    get_name: unsafe extern "C" fn(*const ASensor) -> *const libc::c_char,
    get_string_type: unsafe extern "C" fn(*const ASensor) -> *const libc::c_char,
    get_handle: unsafe extern "C" fn(*const ASensor) -> i32,
    is_wakeup_sensor: unsafe extern "C" fn(*const ASensor) -> i32,
    get_reporting_mode: unsafe extern "C" fn(*const ASensor) -> i32,
    looper_prepare: unsafe extern "C" fn(i32) -> *mut ALooper,
    create_event_queue: unsafe extern "C" fn(
        *mut ASensorManager,
        *mut ALooper,
        i32,
        ALooperCallbackFunc,
        *mut libc::c_void,
    ) -> *mut ASensorEventQueue,
    destroy_event_queue: unsafe extern "C" fn(*mut ASensorManager, *mut ASensorEventQueue),
    enable_sensor: unsafe extern "C" fn(*mut ASensorEventQueue, *const ASensor) -> i32,
    disable_sensor: unsafe extern "C" fn(*mut ASensorEventQueue, *const ASensor) -> i32,
    get_events: unsafe extern "C" fn(*mut ASensorEventQueue, *mut ASensorEvent, usize) -> isize,
    looper_poll_all: unsafe extern "C" fn(i32, *mut i32, *mut i32, *mut *mut libc::c_void) -> i32,
}

impl AndroidApi {
    fn load() -> Option<Self> {
        let handle =
            unsafe { libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            warn!("Raise-to-wake: libandroid.so load failed: {}", dlerror());
            return None;
        }

        let api = unsafe {
            (|| {
                Some(Self {
                    _handle: handle,
                    get_instance: required_symbol(handle, c"ASensorManager_getInstanceForPackage")?,
                    get_sensor_list: required_symbol(handle, c"ASensorManager_getSensorList")?,
                    get_default_sensor: required_symbol(
                        handle,
                        c"ASensorManager_getDefaultSensorEx",
                    )?,
                    get_type: required_symbol(handle, c"ASensor_getType")?,
                    get_name: required_symbol(handle, c"ASensor_getName")?,
                    get_string_type: required_symbol(handle, c"ASensor_getStringType")?,
                    get_handle: required_symbol(handle, c"ASensor_getHandle")?,
                    is_wakeup_sensor: required_symbol(handle, c"ASensor_isWakeUpSensor")?,
                    get_reporting_mode: required_symbol(handle, c"ASensor_getReportingMode")?,
                    looper_prepare: required_symbol(handle, c"ALooper_prepare")?,
                    create_event_queue: required_symbol(
                        handle,
                        c"ASensorManager_createEventQueue",
                    )?,
                    destroy_event_queue: required_symbol(
                        handle,
                        c"ASensorManager_destroyEventQueue",
                    )?,
                    enable_sensor: required_symbol(handle, c"ASensorEventQueue_enableSensor")?,
                    disable_sensor: required_symbol(handle, c"ASensorEventQueue_disableSensor")?,
                    get_events: required_symbol(handle, c"ASensorEventQueue_getEvents")?,
                    looper_poll_all: required_symbol(handle, c"ALooper_pollAll")?,
                })
            })()
        };
        if api.is_none() {
            unsafe { libc::dlclose(handle) };
        }
        api
    }
}

impl Drop for AndroidApi {
    fn drop(&mut self) {
        unsafe { libc::dlclose(self._handle) };
    }
}

#[derive(Clone)]
struct PickupSensor {
    sensor: *const ASensor,
    name: String,
    string_type: String,
    handle: i32,
    type_code: i32,
    wakeup: bool,
    reporting_mode: i32,
    source: &'static str,
}

#[derive(Clone)]
struct SensorDescriptor {
    sensor: *const ASensor,
    name: String,
    string_type: String,
    handle: i32,
    type_code: i32,
    wakeup: bool,
    reporting_mode: i32,
}

impl PickupSensor {
    fn supports_put_down(&self) -> bool {
        // Android's standard pick-up gesture only specifies value 1. A port
        // using that type must never acquire vendor state-2 sleep semantics.
        self.type_code != ANDROID_PICKUP_TYPE_CODE
            && self.string_type != ANDROID_PICKUP_STRING_TYPE
            && (self.type_code == PICKUP_TYPE_CODE
                || self.string_type == "xiaomi.sensor.pickup"
                || self.string_type == MTK_PICKUP_STRING_TYPE)
    }

    /// MediaTek's `xiaomi pick up sensor` uses the opposite state values to
    /// the Qualcomm Xiaomi pickup hub: 2.0 is report/triggered and 1.0 is
    /// lowered. Treating 1.0 as pickup made raise-to-wake reverse on MTK.
    fn uses_inverted_values(&self) -> bool {
        self.string_type == MTK_PICKUP_STRING_TYPE
    }

    fn classify_value(&self, value: f32) -> PickupValue {
        if self.uses_inverted_values() {
            if is_approx(value, 2.0) {
                PickupValue::Pickup
            } else if is_approx(value, 1.0) {
                PickupValue::PutDown
            } else {
                PickupValue::Other
            }
        } else if is_approx(value, 1.0) {
            PickupValue::Pickup
        } else if is_approx(value, 2.0) {
            PickupValue::PutDown
        } else {
            PickupValue::Other
        }
    }

    fn can_arm(&self, screen: ScreenState) -> bool {
        screen.is_screen_off_or_doze() || (screen.is_on() && self.supports_put_down())
    }

    fn action(&self, value: f32, screen: ScreenState) -> PickupAction {
        match self.classify_value(value) {
            PickupValue::Pickup if screen.is_screen_off_or_doze() => PickupAction::Wake,
            PickupValue::PutDown if self.supports_put_down() && screen.is_on() => {
                PickupAction::Sleep
            }
            _ => PickupAction::None,
        }
    }

    fn is_one_shot(&self) -> bool {
        self.reporting_mode == REPORTING_MODE_ONE_SHOT
    }

    fn matches_event(&self, event: &ASensorEvent) -> bool {
        event.type_ == self.type_code && event.sensor == self.handle
    }

    fn value_label(&self, value: f32) -> &'static str {
        match self.classify_value(value) {
            PickupValue::Pickup => "picked up",
            PickupValue::PutDown => "put down",
            PickupValue::Other => "unknown state",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickupValue {
    Pickup,
    PutDown,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickupAction {
    None,
    Wake,
    Sleep,
}

#[derive(Default)]
struct PickupSequenceState {
    held: bool,
}

impl PickupSequenceState {
    fn observe(&mut self, sensor: &PickupSensor, value: f32, screen: ScreenState) -> PickupAction {
        if screen == ScreenState::Unknown {
            self.held = false;
            return PickupAction::None;
        }
        if !sensor.supports_put_down() {
            self.held = false;
            return sensor.action(value, screen);
        }
        let was_held = self.held;
        match sensor.classify_value(value) {
            PickupValue::Pickup => self.held = true,
            PickupValue::PutDown => self.held = false,
            PickupValue::Other => {}
        }
        match sensor.action(value, screen) {
            PickupAction::Sleep if !was_held => PickupAction::None,
            action => action,
        }
    }
}

#[derive(Clone)]
pub struct RaiseToWakeManager {
    config: RaiseToWakeConfig,
    sysfs: Arc<SysfsManager>,
    event_tx: broadcast::Sender<RaiseToWakeEvent>,
    running: Arc<AtomicBool>,
    thread: Arc<StdMutex<Option<JoinHandle<()>>>>,
}

impl RaiseToWakeManager {
    pub fn new(config: RaiseToWakeConfig, sysfs: Arc<SysfsManager>) -> TouchResult<Self> {
        let (event_tx, _) = broadcast::channel(50);
        Ok(Self {
            config,
            sysfs,
            event_tx,
            running: Arc::new(AtomicBool::new(false)),
            thread: Arc::new(StdMutex::new(None)),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RaiseToWakeEvent> {
        self.event_tx.subscribe()
    }

    pub async fn start(&self) -> TouchResult<()> {
        if !self.config.enabled {
            info!("Raise to wake is disabled in config");
            return Ok(());
        }
        if self.running.swap(true, Ordering::AcqRel) {
            return Ok(());
        }

        if let Err(error) = self.sysfs.write_bool("raise_to_wake_enable", true).await {
            debug!("Optional raise-to-wake enable node unavailable: {error}");
        }

        let manager = self.clone();
        let handle = thread::Builder::new()
            .name("oplus-raise-to-wake".to_string())
            .spawn(move || manager.run_sensor_loop())
            .map_err(TouchError::Io)?;
        *self.thread.lock().expect("raise-to-wake thread lock") = Some(handle);
        info!(
            "Raise to wake started with pickup sensor discovery (preferred '{}')",
            self.config.sensor_type
        );
        Ok(())
    }

    pub async fn stop(&self) -> TouchResult<()> {
        self.running.store(false, Ordering::Release);
        if let Err(error) = self.sysfs.write_bool("raise_to_wake_enable", false).await {
            debug!("Optional raise-to-wake disable node unavailable: {error}");
        }
        let handle = self
            .thread
            .lock()
            .expect("raise-to-wake thread lock")
            .take();
        if let Some(handle) = handle {
            let _ = tokio::task::spawn_blocking(move || handle.join()).await;
        }
        info!("Raise to wake stopped");
        Ok(())
    }

    pub async fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    fn run_sensor_loop(&self) {
        let mut last_load_warning = Instant::now() - DISCOVERY_WARNING_INTERVAL;
        let api = loop {
            if !self.running.load(Ordering::Acquire) {
                return;
            }
            if let Some(api) = AndroidApi::load() {
                break api;
            }
            if last_load_warning.elapsed() >= DISCOVERY_WARNING_INTERVAL {
                warn!("Raise-to-wake: waiting for the Android sensor NDK API");
                last_load_warning = Instant::now();
            }
            thread::sleep(Duration::from_secs(1));
        };

        let package = match CString::new(self.config.sensor_package.as_str()) {
            Ok(package) => package,
            Err(_) => {
                warn!("Raise-to-wake sensor package contains a NUL byte");
                self.running.store(false, Ordering::Release);
                return;
            }
        };
        let mut last_discovery_warning = Instant::now() - DISCOVERY_WARNING_INTERVAL;

        // late-fs starts this daemon before sensorservice is guaranteed to be
        // ready. Keep trying instead of disabling raise-to-wake until reboot.
        while self.running.load(Ordering::Acquire) {
            let manager = unsafe { (api.get_instance)(package.as_ptr()) };
            if manager.is_null() {
                if last_discovery_warning.elapsed() >= DISCOVERY_WARNING_INTERVAL {
                    warn!("Raise-to-wake: waiting for the Android sensor manager");
                    last_discovery_warning = Instant::now();
                }
                thread::sleep(Duration::from_secs(1));
                continue;
            }

            let descriptors = enumerate_sensors(&api, manager);
            let Some(pickup) = select_pickup_sensor(&api, manager, &self.config, &descriptors)
            else {
                if last_discovery_warning.elapsed() >= DISCOVERY_WARNING_INTERVAL {
                    warn!(
                        "Raise-to-wake: no pickup sensor published yet (preferred '{}', Xiaomi/MediaTek type {}, Android type {}); retrying ({})",
                        self.config.sensor_type,
                        PICKUP_TYPE_CODE,
                        ANDROID_PICKUP_TYPE_CODE,
                        summarize_sensors(&descriptors)
                    );
                    last_discovery_warning = Instant::now();
                }
                thread::sleep(Duration::from_secs(1));
                continue;
            };
            last_discovery_warning = Instant::now();
            info!(
                "Raise-to-wake selected name='{}' string='{}' type={} handle={} wakeup={} reporting_mode={} source={}",
                pickup.name,
                pickup.string_type,
                pickup.type_code,
                pickup.handle,
                pickup.wakeup,
                pickup.reporting_mode,
                pickup.source
            );

            let looper = unsafe { (api.looper_prepare)(ALOOPER_PREPARE_ALLOW_NON_CALLBACKS) };
            if looper.is_null() {
                warn!("Raise-to-wake: ALooper_prepare failed; retrying");
                thread::sleep(Duration::from_secs(1));
                continue;
            }
            let queue =
                unsafe { (api.create_event_queue)(manager, looper, 1, None, ptr::null_mut()) };
            if queue.is_null() {
                warn!("Raise-to-wake: sensor event queue creation failed; retrying");
                thread::sleep(Duration::from_secs(1));
                continue;
            }

            let mut sensor_enabled = false;
            let mut cycle_consumed = false;
            let mut enabled_at = Instant::now();
            let mut last_setting_check = Instant::now() - SETTING_RECHECK;
            let mut setting_enabled = false;
            let mut last_setting_state = None;
            let mut last_setting_error = Instant::now() - DISCOVERY_WARNING_INTERVAL;
            let mut last_screen_state = None;
            let mut last_trigger = Instant::now() - Duration::from_secs(10);
            let mut last_value = None;
            let mut fallback_injector = None;
            let mut last_arm_failure = None;
            let mut sequence = PickupSequenceState::default();

            info!("Raise-to-wake sensor HAL loop is ready");
            while self.running.load(Ordering::Acquire) {
                if last_setting_check.elapsed() >= SETTING_RECHECK {
                    last_setting_check = Instant::now();
                    match self.setting_enabled() {
                        Ok(enabled) => {
                            setting_enabled = enabled;
                            if last_setting_state != Some(enabled) {
                                if enabled || !self.config.require_setting {
                                    info!(
                                        "Raise-to-wake setting {}.{} is enabled",
                                        self.config.setting_namespace, self.config.setting_key
                                    );
                                } else {
                                    warn!(
                                        "Raise-to-wake is disabled by secure setting {}.{}; enable it in Settings",
                                        self.config.setting_namespace, self.config.setting_key
                                    );
                                }
                                last_setting_state = Some(enabled);
                            }
                        }
                        Err(error) => {
                            // Keep the last good value across transient failures
                            // (for example while system_server is restarting).
                            if last_setting_error.elapsed() >= DISCOVERY_WARNING_INTERVAL {
                                warn!(
                                    "Raise-to-wake could not read secure setting {}.{}: {error}",
                                    self.config.setting_namespace, self.config.setting_key
                                );
                                last_setting_error = Instant::now();
                            }
                        }
                    }
                }

                let screen_state = ScreenState::read();
                if !setting_enabled || !pickup.can_arm(screen_state) {
                    sequence = PickupSequenceState::default();
                }
                if last_screen_state != Some(screen_state) {
                    debug!("Raise-to-wake screen state changed to {screen_state:?}");
                    last_screen_state = Some(screen_state);
                }
                if !sensor_enabled {
                    cycle_consumed = false;
                }
                let should_enable =
                    pickup.can_arm(screen_state) && setting_enabled && !cycle_consumed;
                if sensor_transition_due(
                    sensor_enabled,
                    should_enable,
                    last_arm_failure,
                    Instant::now(),
                ) {
                    let result = if should_enable {
                        unsafe { (api.enable_sensor)(queue, pickup.sensor) }
                    } else {
                        unsafe { (api.disable_sensor)(queue, pickup.sensor) }
                    };
                    if result == 0 {
                        last_arm_failure = None;
                        sensor_enabled = should_enable;
                        enabled_at = Instant::now();
                        last_value = None;
                        info!(
                            "Raise-to-wake sensor {}",
                            if sensor_enabled { "armed" } else { "disarmed" }
                        );
                    } else {
                        last_arm_failure = Some((should_enable, Instant::now()));
                        warn!(
                            "Raise-to-wake sensor {} failed: {result}",
                            if should_enable { "enable" } else { "disable" }
                        );
                    }
                }

                let poll = unsafe {
                    (api.looper_poll_all)(
                        POLL_TIMEOUT_MS,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                    )
                };
                if poll == ALOOPER_POLL_ERROR {
                    warn!("Raise-to-wake sensor poll failed; rebuilding the queue");
                    break;
                }
                // pollAll returns a non-negative identifier only when the
                // looper actually has an event. Do not touch the global wake
                // lock on ordinary timeouts or the device would never sleep.
                if poll >= 0 && sensor_enabled && !cycle_consumed {
                    // getEvents acknowledges the sensor service's wake-up
                    // wakelock. Hold our own for one second so the userspace
                    // wake request cannot race AP suspend.
                    hold_wake_lock();
                }
                loop {
                    let mut events: [ASensorEvent; EVENT_BATCH] = unsafe { std::mem::zeroed() };
                    let count =
                        unsafe { (api.get_events)(queue, events.as_mut_ptr(), EVENT_BATCH) };
                    if count <= 0 {
                        break;
                    }
                    for event in events.iter().take(count as usize) {
                        // Drain inactive queues too: leaving a readable queue
                        // pending would spin the looper and retain old lifts.
                        if !pickup.matches_event(event) || !sensor_enabled || cycle_consumed {
                            continue;
                        }
                        // One-shot delivery auto-disables the framework sensor,
                        // even if its value is rejected below. Recheck the
                        // screen and Settings before arming it on the next pass.
                        if pickup.is_one_shot() {
                            sensor_enabled = false;
                            cycle_consumed = true;
                        }
                        if !should_enable {
                            continue;
                        }
                        let value = event.data[0];
                        if last_value != Some(value) {
                            info!(
                                "Raise-to-wake sensor value {:.1} ({})",
                                value,
                                pickup.value_label(value)
                            );
                            last_value = Some(value);
                        }
                        // The screen may have changed while polling. Decide
                        // against its current state before requesting power.
                        // Require an observed pickup before lowering. Initial
                        // or repeated state-2 reports must not sleep the phone.
                        // Keep this baseline across our post-wake rearm, but
                        // clear it when the shared switch disables monitoring.
                        let action = sequence.observe(&pickup, value, ScreenState::read());
                        if action == PickupAction::None {
                            continue;
                        }
                        if !pickup.is_one_shot()
                            && enabled_at.elapsed()
                                < Duration::from_millis(self.config.arm_grace_ms)
                        {
                            debug!(
                                "Ignoring pickup state during sensor arm grace: {:.1}",
                                value
                            );
                            continue;
                        }

                        let now = Instant::now();
                        if now.duration_since(last_trigger)
                            < Duration::from_millis(self.config.debounce_ms)
                        {
                            continue;
                        }
                        last_trigger = now;
                        cycle_consumed = true;

                        let timestamp = now_ms();
                        let _ = self.event_tx.send(RaiseToWakeEvent { timestamp, value });
                        info!("Pickup sensor requested {action:?}");

                        let power_result = match action {
                            PickupAction::Wake => wake::request_power_wakeup(),
                            PickupAction::Sleep => wake::request_power_sleep(),
                            PickupAction::None => unreachable!(),
                        };
                        if let Err(error) = power_result {
                            warn!("Pickup {action:?} power request failed: {error}");
                            if fallback_injector.is_none() {
                                fallback_injector = WakeInjector::open("oplus-raise-to-wake").ok();
                            }
                            match fallback_injector.as_ref() {
                                Some(injector) => {
                                    let result = match action {
                                        PickupAction::Wake => injector.emit_wake(),
                                        PickupAction::Sleep => injector.emit_sleep(),
                                        PickupAction::None => unreachable!(),
                                    };
                                    if let Err(error) = result {
                                        warn!("Pickup {action:?} uinput fallback failed: {error}");
                                    }
                                }
                                None => warn!(
                                    "Pickup {action:?} power command failed and uinput is unavailable"
                                ),
                            }
                        }
                        // Match the Qualcomm reference daemon: explicitly
                        // finish this pickup cycle, then arm again only after
                        // checking the current screen and Settings state.
                        if sensor_enabled {
                            let result = unsafe { (api.disable_sensor)(queue, pickup.sensor) };
                            if result == 0 {
                                sensor_enabled = false;
                                last_arm_failure = None;
                            } else {
                                last_arm_failure = Some((false, Instant::now()));
                                warn!("Raise-to-wake sensor disable after pickup failed: {result}");
                            }
                        }
                    }
                }
            }

            if sensor_enabled {
                let _ = unsafe { (api.disable_sensor)(queue, pickup.sensor) };
            }
            unsafe { (api.destroy_event_queue)(manager, queue) };
            if self.running.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(500));
            }
        }
        info!("Raise-to-wake sensor loop stopped");
    }

    fn setting_enabled(&self) -> Result<bool, String> {
        if !self.config.require_setting {
            return Ok(true);
        }

        // Use the native `cmd` entry point instead of the `settings` shell
        // wrapper; the wrapper requires shell/app_process permissions that
        // a vendor/ODM daemon domain does not have.
        let output = Command::new("/system/bin/cmd")
            .args([
                "settings",
                "get",
                self.config.setting_namespace.as_str(),
                self.config.setting_key.as_str(),
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .output();
        match output {
            Ok(output) if output.status.success() => {
                let value = String::from_utf8_lossy(&output.stdout);
                match value.trim() {
                    "1" | "true" => Ok(true),
                    "0" | "false" | "null" | "" => Ok(false),
                    other => Err(format!("unexpected value {other:?}")),
                }
            }
            Ok(output) => Err(format!(
                "settings exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )),
            Err(error) => Err(format!("failed to run /system/bin/cmd settings: {error}")),
        }
    }
}

/// Enumerate the framework's sensors and print pickup events for on-device
/// troubleshooting. This is intentionally independent of the Settings gate and
/// screen state so it can answer whether the sensor itself is usable.
pub fn diagnose_sensors(duration_secs: u64) -> TouchResult<()> {
    let config = RaiseToWakeConfig::default();
    let duration_secs = duration_secs.clamp(5, 600);
    let api = AndroidApi::load()
        .ok_or_else(|| TouchError::RaiseToWake("Android sensor NDK API is unavailable".into()))?;
    let package = CString::new(config.sensor_package.as_str())
        .map_err(|_| TouchError::RaiseToWake("sensor package contains a NUL byte".into()))?;
    let manager = unsafe { (api.get_instance)(package.as_ptr()) };
    if manager.is_null() {
        return Err(TouchError::RaiseToWake(
            "ASensorManager_getInstanceForPackage returned null".into(),
        ));
    }

    println!(
        "Sensor package: {}; screen state: {:?}",
        config.sensor_package,
        ScreenState::read()
    );
    if config.require_setting {
        let output = Command::new("/system/bin/cmd")
            .args([
                "settings",
                "get",
                config.setting_namespace.as_str(),
                config.setting_key.as_str(),
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .output();
        match output {
            Ok(output) if output.status.success() => println!(
                "Setting {}.{}={}",
                config.setting_namespace,
                config.setting_key,
                String::from_utf8_lossy(&output.stdout).trim()
            ),
            Ok(output) => println!(
                "Setting read failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            Err(error) => println!("Setting read failed: {error}"),
        }
    } else {
        println!("Setting gate disabled");
    }

    let descriptors = enumerate_sensors(&api, manager);
    println!("Android sensors ({}):", descriptors.len());
    for sensor in &descriptors {
        println!(
            "  name='{}' string='{}' type={} handle={} wakeup={} reporting_mode={}",
            sensor.name,
            sensor.string_type,
            sensor.type_code,
            sensor.handle,
            sensor.wakeup,
            sensor.reporting_mode
        );
    }

    let pickup = select_pickup_sensor(&api, manager, &config, &descriptors).ok_or_else(|| {
        TouchError::RaiseToWake(format!(
            "no pickup sensor matched preferred '{}', Xiaomi/MediaTek type {}, or Android type {} ({})",
            config.sensor_type,
            PICKUP_TYPE_CODE,
            ANDROID_PICKUP_TYPE_CODE,
            summarize_sensors(&descriptors)
        ))
    })?;
    println!(
        "Selected name='{}' string='{}' type={} handle={} wakeup={} reporting_mode={} source={}",
        pickup.name,
        pickup.string_type,
        pickup.type_code,
        pickup.handle,
        pickup.wakeup,
        pickup.reporting_mode,
        pickup.source
    );

    let looper = unsafe { (api.looper_prepare)(ALOOPER_PREPARE_ALLOW_NON_CALLBACKS) };
    if looper.is_null() {
        return Err(TouchError::RaiseToWake("ALooper_prepare failed".into()));
    }
    let queue = unsafe { (api.create_event_queue)(manager, looper, 1, None, ptr::null_mut()) };
    if queue.is_null() {
        return Err(TouchError::RaiseToWake(
            "sensor event queue creation failed".into(),
        ));
    }
    let enable_result = unsafe { (api.enable_sensor)(queue, pickup.sensor) };
    if enable_result != 0 {
        unsafe { (api.destroy_event_queue)(manager, queue) };
        return Err(TouchError::RaiseToWake(format!(
            "ASensorEventQueue_enableSensor returned {enable_result}"
        )));
    }

    const PROBE_LOCK: &str = "oplus_touch_sensor_probe";
    wake::hold_wake_lock(PROBE_LOCK, Duration::from_secs(duration_secs + 5));
    println!(
        "Listening for {duration_secs}s. Keep the screen off, leave the phone still, then lift it."
    );

    let started = Instant::now();
    let mut event_count = 0usize;
    let mut rearm_error = None;
    while started.elapsed() < Duration::from_secs(duration_secs) {
        let poll = unsafe {
            (api.looper_poll_all)(
                POLL_TIMEOUT_MS,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if poll == ALOOPER_POLL_ERROR {
            println!("Sensor poll error");
            break;
        }
        if poll >= 0 {
            wake::hold_wake_lock(PROBE_LOCK, Duration::from_secs(1));
        }

        let mut needs_rearm = false;
        loop {
            let mut events: [ASensorEvent; EVENT_BATCH] = unsafe { std::mem::zeroed() };
            let count = unsafe { (api.get_events)(queue, events.as_mut_ptr(), EVENT_BATCH) };
            if count <= 0 {
                break;
            }
            for event in events.iter().take(count as usize) {
                if !pickup.matches_event(event) {
                    continue;
                }
                needs_rearm |= pickup.is_one_shot();
                event_count += 1;
                println!(
                    "event type={} value={:.3} label={} raw=[{:.3}, {:.3}, {:.3}, {:.3}]",
                    event.type_,
                    event.data[0],
                    pickup.value_label(event.data[0]),
                    event.data[0],
                    event.data[1],
                    event.data[2],
                    event.data[3]
                );
            }
        }
        if needs_rearm {
            let result = unsafe { (api.enable_sensor)(queue, pickup.sensor) };
            if result != 0 {
                rearm_error = Some(result);
                break;
            }
        }
    }

    unsafe { (api.disable_sensor)(queue, pickup.sensor) };
    unsafe { (api.destroy_event_queue)(manager, queue) };
    wake::release_wake_lock(PROBE_LOCK);
    println!("Sensor probe complete: {event_count} event(s)");

    if let Some(result) = rearm_error {
        return Err(TouchError::RaiseToWake(format!(
            "one-shot pickup sensor rearm failed: {result}"
        )));
    }
    if event_count == 0 {
        return Err(TouchError::RaiseToWake(
            "sensor enabled but delivered no events".into(),
        ));
    }
    Ok(())
}

fn enumerate_sensors(api: &AndroidApi, manager: *mut ASensorManager) -> Vec<SensorDescriptor> {
    let mut list: *const *const ASensor = ptr::null();
    let count = unsafe { (api.get_sensor_list)(manager, &mut list) };
    if count <= 0 || list.is_null() {
        return Vec::new();
    }

    let mut sensors = Vec::with_capacity(count as usize);
    for index in 0..count as usize {
        let sensor = unsafe { *list.add(index) };
        if sensor.is_null() {
            continue;
        }
        sensors.push(describe_sensor(api, sensor));
    }
    sensors
}

fn describe_sensor(api: &AndroidApi, sensor: *const ASensor) -> SensorDescriptor {
    let name = unsafe { (api.get_name)(sensor) };
    let string_type = unsafe { (api.get_string_type)(sensor) };
    SensorDescriptor {
        sensor,
        name: c_string(name),
        string_type: c_string(string_type),
        handle: unsafe { (api.get_handle)(sensor) },
        type_code: unsafe { (api.get_type)(sensor) },
        wakeup: unsafe { (api.is_wakeup_sensor)(sensor) != 0 },
        reporting_mode: unsafe { (api.get_reporting_mode)(sensor) },
    }
}

fn select_pickup_sensor(
    api: &AndroidApi,
    manager: *mut ASensorManager,
    config: &RaiseToWakeConfig,
    descriptors: &[SensorDescriptor],
) -> Option<PickupSensor> {
    if let Some(selected) = select_listed_pickup_sensor(config, descriptors) {
        return Some(selected);
    }

    // Some vendor sensor services hide the string type from third-party
    // callers but still resolve the numeric type. Standard pickup sensors
    // prefer wake-up delivery so they can report a lift during AP suspend.
    for (type_code, prefer_wakeup) in [
        (PICKUP_TYPE_CODE, config.prefer_wakeup_sensor),
        (ANDROID_PICKUP_TYPE_CODE, true),
    ] {
        for wakeup in [prefer_wakeup, !prefer_wakeup] {
            let sensor = unsafe { (api.get_default_sensor)(manager, type_code, wakeup) };
            if !sensor.is_null() {
                let descriptor = describe_sensor(api, sensor);
                if descriptor.type_code == type_code {
                    return Some(pickup_from(&descriptor, "default-sensor"));
                }
            }
        }
    }
    None
}

// Identity outranks wake-up preference: keep the proven Xiaomi selection
// order while adding verified MediaTek and standard Android fallbacks.
fn pickup_match(
    config: &RaiseToWakeConfig,
    descriptor: &SensorDescriptor,
) -> Option<(u8, bool, &'static str)> {
    if !config.sensor_type.is_empty() && descriptor.string_type == config.sensor_type {
        Some((0, config.prefer_wakeup_sensor, "string-type"))
    } else if descriptor.type_code == PICKUP_TYPE_CODE {
        Some((1, config.prefer_wakeup_sensor, "vendor-type"))
    } else if descriptor.string_type == MTK_PICKUP_STRING_TYPE {
        Some((2, true, "mediatek-string-type"))
    } else if descriptor.type_code == ANDROID_PICKUP_TYPE_CODE
        || descriptor.string_type == ANDROID_PICKUP_STRING_TYPE
    {
        Some((3, true, "android-pickup"))
    } else {
        None
    }
}

fn select_listed_pickup_sensor(
    config: &RaiseToWakeConfig,
    descriptors: &[SensorDescriptor],
) -> Option<PickupSensor> {
    descriptors
        .iter()
        .filter_map(|descriptor| {
            let (rank, prefer_wakeup, source) = pickup_match(config, descriptor)?;
            Some((
                (rank, descriptor.wakeup != prefer_wakeup),
                descriptor,
                source,
            ))
        })
        .min_by_key(|(priority, _, _)| *priority)
        .map(|(_, descriptor, source)| pickup_from(descriptor, source))
}

fn pickup_from(descriptor: &SensorDescriptor, source: &'static str) -> PickupSensor {
    PickupSensor {
        sensor: descriptor.sensor,
        name: descriptor.name.clone(),
        string_type: descriptor.string_type.clone(),
        handle: descriptor.handle,
        type_code: descriptor.type_code,
        wakeup: descriptor.wakeup,
        reporting_mode: descriptor.reporting_mode,
        source,
    }
}

fn summarize_sensors(descriptors: &[SensorDescriptor]) -> String {
    let mut candidates: Vec<_> = descriptors
        .iter()
        .filter(|sensor| {
            pickup_match(&RaiseToWakeConfig::default(), sensor).is_some()
                || ["pickup", "pick up", "pick_up", "raise"]
                    .iter()
                    .any(|text| {
                        sensor.string_type.to_ascii_lowercase().contains(text)
                            || sensor.name.to_ascii_lowercase().contains(text)
                    })
        })
        .collect();
    if candidates.is_empty() {
        candidates.extend(descriptors.iter().take(8));
    }

    let mut summary = format!("{} Android sensors", descriptors.len());
    for sensor in candidates.into_iter().take(8) {
        let _ = write!(
            summary,
            "; name='{}' string='{}' type={} handle={} wakeup={} reporting_mode={}",
            sensor.name,
            sensor.string_type,
            sensor.type_code,
            sensor.handle,
            sensor.wakeup,
            sensor.reporting_mode
        );
    }
    summary
}

fn is_approx(value: f32, expected: f32) -> bool {
    value.is_finite() && (value - expected).abs() <= f32::EPSILON
}

fn sensor_transition_due(
    enabled: bool,
    should_enable: bool,
    last_failure: Option<(bool, Instant)>,
    now: Instant,
) -> bool {
    enabled != should_enable
        && last_failure.is_none_or(|(failed_state, failed_at)| {
            failed_state != should_enable || now.duration_since(failed_at) >= Duration::from_secs(5)
        })
}

fn c_string(pointer: *const libc::c_char) -> String {
    if pointer.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned()
    }
}

fn hold_wake_lock() {
    wake::hold_wake_lock("oplus_hardware_touch_service_raise", Duration::from_secs(1));
}

unsafe fn symbol<T: Copy>(handle: *mut libc::c_void, name: &CStr) -> Option<T> {
    let pointer = unsafe { libc::dlsym(handle, name.as_ptr()) };
    if pointer.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy(&pointer) })
    }
}

unsafe fn required_symbol<T: Copy>(handle: *mut libc::c_void, name: &CStr) -> Option<T> {
    let value = unsafe { symbol(handle, name) };
    if value.is_none() {
        warn!(
            "Raise-to-wake: libandroid.so is missing {}",
            name.to_string_lossy()
        );
    }
    value
}

fn dlerror() -> String {
    let pointer = unsafe { libc::dlerror() };
    if pointer.is_null() {
        return "unknown dlopen error".to_string();
    }
    unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sensor(string_type: &str, type_code: i32, wakeup: bool, handle: i32) -> SensorDescriptor {
        SensorDescriptor {
            sensor: ptr::null(),
            name: "pickup".into(),
            string_type: string_type.into(),
            handle,
            type_code,
            wakeup,
            reporting_mode: 3,
        }
    }

    #[test]
    fn qualcomm_selection_prefers_wakeup_variant_by_default() {
        let sensors = [
            sensor(
                ANDROID_PICKUP_STRING_TYPE,
                ANDROID_PICKUP_TYPE_CODE,
                true,
                10,
            ),
            sensor("renamed vendor sensor", PICKUP_TYPE_CODE, false, 11),
            sensor("xiaomi.sensor.pickup", PICKUP_TYPE_CODE, true, 12),
            sensor("xiaomi.sensor.pickup", PICKUP_TYPE_CODE, false, 13),
        ];
        let mut config = RaiseToWakeConfig::default();
        assert!(config.prefer_wakeup_sensor);
        assert_eq!(
            select_listed_pickup_sensor(&config, &sensors)
                .unwrap()
                .handle,
            12
        );
        config.prefer_wakeup_sensor = false;
        assert_eq!(
            select_listed_pickup_sensor(&config, &sensors)
                .unwrap()
                .handle,
            13
        );
        // The vendor type still works when the exact string is hidden.
        assert_eq!(
            select_listed_pickup_sensor(&config, &sensors[..2])
                .unwrap()
                .handle,
            11
        );
    }

    #[test]
    fn mediatek_vendor_and_standard_pickup_sensors_are_discovered() {
        let config = RaiseToWakeConfig::default();
        let published_mtk = sensor(MTK_PICKUP_STRING_TYPE, PICKUP_TYPE_CODE, true, 0x01000019);
        let selected = select_listed_pickup_sensor(&config, &[published_mtk]).unwrap();
        assert_eq!(selected.handle, 0x01000019);
        assert!(selected.uses_inverted_values());
        assert!(!selected.is_one_shot());

        // Recognize the verified alias even if a port changes the vendor type.
        let aliases = [
            sensor(MTK_PICKUP_STRING_TYPE, 65550, false, 1),
            sensor(MTK_PICKUP_STRING_TYPE, 65550, true, 2),
        ];
        assert_eq!(
            select_listed_pickup_sensor(&config, &aliases)
                .unwrap()
                .handle,
            2
        );

        let standard = [
            sensor("", ANDROID_PICKUP_TYPE_CODE, false, 3),
            SensorDescriptor {
                reporting_mode: REPORTING_MODE_ONE_SHOT,
                ..sensor(
                    ANDROID_PICKUP_STRING_TYPE,
                    ANDROID_PICKUP_TYPE_CODE,
                    true,
                    4,
                )
            },
        ];
        let selected = select_listed_pickup_sensor(&config, &standard).unwrap();
        assert_eq!(selected.handle, 4);
        assert!(selected.is_one_shot());
        assert!(!selected.uses_inverted_values());
    }

    #[test]
    fn unrelated_motion_sensors_and_name_only_matches_are_rejected() {
        let sensors = [
            sensor("android.sensor.accelerometer", 1, true, 1),
            sensor("android.sensor.significant_motion", 17, true, 2),
            sensor("android.sensor.tilt_detector", 22, true, 3),
            sensor("android.sensor.wake_gesture", 23, true, 4),
            sensor("mtk.sensor.bringtosee", 63, true, 5),
        ];
        // All descriptors have the name "pickup"; names alone are insufficient.
        assert!(select_listed_pickup_sensor(&RaiseToWakeConfig::default(), &sensors).is_none());
    }

    #[test]
    fn configured_sensor_overrides_automatic_fallbacks() {
        let config = RaiseToWakeConfig {
            sensor_type: "custom.sensor.pickup".into(),
            ..RaiseToWakeConfig::default()
        };
        let sensors = [
            sensor("xiaomi.sensor.pickup", PICKUP_TYPE_CODE, true, 1),
            sensor("custom.sensor.pickup", 65550, false, 2),
        ];
        assert_eq!(
            select_listed_pickup_sensor(&config, &sensors)
                .unwrap()
                .handle,
            2
        );
    }

    #[test]
    fn pickup_events_must_match_both_sensor_handle_and_type() {
        let pickup = pickup_from(&sensor("", PICKUP_TYPE_CODE, true, 42), "test");
        let mut event: ASensorEvent = unsafe { std::mem::zeroed() };
        event.sensor = 42;
        event.type_ = PICKUP_TYPE_CODE;
        assert!(pickup.matches_event(&event));
        event.sensor = 43;
        assert!(!pickup.matches_event(&event));
        event.sensor = 42;
        event.type_ = 0;
        assert!(!pickup.matches_event(&event));
    }

    #[test]
    fn invalid_pickup_values_cannot_wake_the_device() {
        for string_type in ["xiaomi.sensor.pickup", MTK_PICKUP_STRING_TYPE] {
            let pickup = pickup_from(&sensor(string_type, PICKUP_TYPE_CODE, true, 42), "test");
            for value in [0.0, 3.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                assert_eq!(pickup.classify_value(value), PickupValue::Other);
                assert_eq!(pickup.action(value, ScreenState::Off), PickupAction::None);
                assert_eq!(pickup.action(value, ScreenState::On), PickupAction::None);
            }
        }
    }

    #[test]
    fn vendor_pickup_and_put_down_follow_the_current_screen_state() {
        for (string_type, pickup_value, put_down_value) in [
            ("xiaomi.sensor.pickup", 1.0, 2.0),
            (MTK_PICKUP_STRING_TYPE, 2.0, 1.0),
        ] {
            let pickup = pickup_from(&sensor(string_type, PICKUP_TYPE_CODE, true, 42), "test");
            assert!(pickup.supports_put_down());
            assert!(pickup.can_arm(ScreenState::On));
            assert_eq!(
                pickup.action(pickup_value, ScreenState::Off),
                PickupAction::Wake
            );
            assert_eq!(
                pickup.action(pickup_value, ScreenState::Doze),
                PickupAction::Wake
            );
            assert_eq!(
                pickup.action(put_down_value, ScreenState::On),
                PickupAction::Sleep
            );
            for state in [
                ScreenState::Off,
                ScreenState::Doze,
                ScreenState::DozeSuspend,
            ] {
                assert_eq!(pickup.action(put_down_value, state), PickupAction::None);
            }
            assert_eq!(
                pickup.action(pickup_value, ScreenState::On),
                PickupAction::None
            );
            assert!(!pickup.can_arm(ScreenState::Unknown));
            assert_eq!(
                pickup.action(put_down_value, ScreenState::Unknown),
                PickupAction::None
            );
        }
    }

    #[test]
    fn standard_and_unrecognized_sensors_never_gain_put_down_semantics() {
        for descriptor in [
            sensor(
                ANDROID_PICKUP_STRING_TYPE,
                ANDROID_PICKUP_TYPE_CODE,
                true,
                1,
            ),
            sensor("xiaomi.sensor.pickup", ANDROID_PICKUP_TYPE_CODE, true, 2),
            sensor(ANDROID_PICKUP_STRING_TYPE, PICKUP_TYPE_CODE, true, 3),
            sensor("custom.sensor.pickup", 65550, true, 4),
        ] {
            let pickup = pickup_from(&descriptor, "test");
            assert!(!pickup.supports_put_down());
            assert!(!pickup.can_arm(ScreenState::On));
            assert_eq!(pickup.action(2.0, ScreenState::On), PickupAction::None);
            assert_eq!(pickup.action(1.0, ScreenState::Off), PickupAction::Wake);
        }
    }

    #[test]
    fn put_down_requires_a_pickup_in_the_enabled_session() {
        let pickup = pickup_from(
            &sensor("xiaomi.sensor.pickup", PICKUP_TYPE_CODE, true, 42),
            "test",
        );
        let mut sequence = PickupSequenceState::default();
        assert_eq!(
            sequence.observe(&pickup, 2.0, ScreenState::On),
            PickupAction::None
        );
        assert_eq!(
            sequence.observe(&pickup, 1.0, ScreenState::On),
            PickupAction::None
        );
        assert_eq!(
            sequence.observe(&pickup, 2.0, ScreenState::On),
            PickupAction::Sleep
        );
        assert_eq!(
            sequence.observe(&pickup, 2.0, ScreenState::On),
            PickupAction::None
        );
        assert_eq!(
            sequence.observe(&pickup, 1.0, ScreenState::Off),
            PickupAction::Wake
        );
        assert_eq!(
            sequence.observe(&pickup, 2.0, ScreenState::On),
            PickupAction::Sleep
        );
        sequence.observe(&pickup, 1.0, ScreenState::On);
        sequence = PickupSequenceState::default(); // shared switch turned off
        assert_eq!(
            sequence.observe(&pickup, 2.0, ScreenState::On),
            PickupAction::None
        );
        sequence.observe(&pickup, 1.0, ScreenState::On);
        sequence.observe(&pickup, 2.0, ScreenState::Off);
        assert_eq!(
            sequence.observe(&pickup, 2.0, ScreenState::On),
            PickupAction::None
        );
    }

    #[test]
    fn mediatek_values_use_inverted_pickup_and_lowering_semantics() {
        let pickup = pickup_from(
            &sensor(MTK_PICKUP_STRING_TYPE, PICKUP_TYPE_CODE, true, 42),
            "test",
        );
        let mut sequence = PickupSequenceState::default();
        // 1.0 is the lowered state on this sensor and must never wake.
        assert_eq!(
            sequence.observe(&pickup, 1.0, ScreenState::Off),
            PickupAction::None
        );
        // 2.0 is the lift trigger and wakes from off/doze.
        assert_eq!(
            sequence.observe(&pickup, 2.0, ScreenState::Off),
            PickupAction::Wake
        );
        assert_eq!(pickup.value_label(2.0), "picked up");
        assert_eq!(pickup.value_label(1.0), "put down");
        // After a pickup in the enabled session, 1.0 lowers the screen.
        assert_eq!(
            sequence.observe(&pickup, 2.0, ScreenState::On),
            PickupAction::None
        );
        assert_eq!(
            sequence.observe(&pickup, 1.0, ScreenState::On),
            PickupAction::Sleep
        );
    }

    #[test]
    fn successful_sensor_transitions_allow_fast_off_on_cycles() {
        let now = Instant::now();
        assert!(sensor_transition_due(false, true, None, now));
        // Successful arming must not block disarming or the next lift cycle.
        assert!(sensor_transition_due(true, false, None, now));
        assert!(sensor_transition_due(false, true, None, now));
        assert!(!sensor_transition_due(true, true, None, now));
        assert!(!sensor_transition_due(false, false, None, now));
    }

    #[test]
    fn only_retries_for_the_failed_transition_are_delayed() {
        let now = Instant::now();
        let enable_failure = Some((true, now));
        assert!(!sensor_transition_due(false, true, enable_failure, now));
        assert!(sensor_transition_due(
            false,
            true,
            enable_failure,
            now + Duration::from_secs(5)
        ));
        let disable_failure = Some((false, now));
        assert!(!sensor_transition_due(true, false, disable_failure, now));
        assert!(sensor_transition_due(false, true, disable_failure, now));
    }

    #[test]
    fn pickup_values_match_xiaomi_hub_states() {
        let pickup = pickup_from(
            &sensor("xiaomi.sensor.pickup", PICKUP_TYPE_CODE, true, 42),
            "test",
        );
        assert_eq!(pickup.value_label(1.0), "picked up");
        assert_eq!(pickup.value_label(2.0), "put down");
        assert_eq!(pickup.value_label(0.0), "unknown state");
    }

    #[test]
    fn empty_sensor_list_has_useful_diagnostic() {
        assert_eq!(summarize_sensors(&[]), "0 Android sensors");
    }
}

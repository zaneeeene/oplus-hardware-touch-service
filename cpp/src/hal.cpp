#include "oplus_touch/hal.hpp"

#include "oplus_touch/common.hpp"
#include "oplus_touch/dt2w_settings.hpp"
#include "oplus_touch/evdev.hpp"

#include <utility>
#include <chrono>

namespace oplus::touch {

TouchHal::TouchHal(TouchConfig config)
    : config_(std::move(config)),
      xiaomi_touch_(std::make_shared<XiaomiTouch>(
          XiaomiTouch::open_optional(config_.xiaomi_touch_path))),
      sysfs_(std::make_shared<SysfsManager>(config_.sysfs)),
      procfs_(std::make_shared<ProcfsTouch>(config_.tp_gesture_path,
                                            "/proc/xiaomi-touch")),
      dt2w_enabled_(
          std::make_shared<std::atomic_bool>(config_.enable_dt2w &&
                                             config_.gestures.double_tap.enabled)) {
    log_message(LogLevel::Info,
                "Initializing Touch HAL for topaz (Redmi Note 12 4G)");
    if (!config_.aod_only) {
        sysfs_->initialize();
    }

    if (!xiaomi_touch_->is_available()) {
        log_message(LogLevel::Warn, "Continuing without /dev/xiaomi-touch");
    }
    if (!procfs_->tp_gesture_exists()) {
        log_message(LogLevel::Warn,
                    "tp_gesture not found at " + config_.tp_gesture_path);
    }
    if (!procfs_->xiaomi_touch_exists()) {
        log_message(LogLevel::Debug, "/proc/xiaomi-touch not present");
    }
}

TouchHal::~TouchHal() {
    stop_all();
}

bool TouchHal::start_all() {
    bool expected = false;
    if (!running_.compare_exchange_strong(expected, true,
                                          std::memory_order_acq_rel)) {
        return true;
    }

    log_message(LogLevel::Info, "Starting all touch services");

    // Read Settings before a gesture thread can arm DT2W or deliver a wake.
    if (!config_.aod_only) {
        refresh_dt2w_setting(true);
    }

    // Gestures are installed first so the AOD manager can consume the same
    // double-tap stream for music/activity expansion.
    if (config_.enable_gestures || config_.enable_dt2w) {
        if (!start_gestures()) {
            stop_all();
            return false;
        }
    }

    if (config_.enable_aod) {
        if (!start_aod()) {
            stop_all();
            return false;
        }
    }

    if (config_.enable_raise_to_wake) {
        if (!start_raise_to_wake()) {
            stop_all();
            return false;
        }
    }

    if (config_.enable_aod && !xiaomi_touch_->enable_aod(true)) {
        log_message(LogLevel::Warn,
                    "xiaomi-touch AOD setup skipped or rejected");
    }
    if (!config_.aod_only) {
        if (!xiaomi_touch_->enable_fod(true)) {
            log_message(LogLevel::Debug,
                        "xiaomi-touch FOD setup skipped or rejected");
        }
        if (!xiaomi_touch_->set_report_rate(60)) {
            log_message(LogLevel::Debug,
                        "xiaomi-touch report-rate setup skipped or rejected");
        }
        settings_thread_ = std::thread(&TouchHal::monitor_dt2w_settings, this);
    }

    log_message(LogLevel::Info, "All touch services started");
    return true;
}

void TouchHal::stop_all() {
    if (!running_.exchange(false, std::memory_order_acq_rel)) {
        return;
    }

    log_message(LogLevel::Info, "Stopping all touch services");
    settings_wait_.notify_all();
    if (settings_thread_.joinable()) {
        settings_thread_.join();
    }

    std::shared_ptr<RaiseToWakeManager> raise_to_wake;
    std::shared_ptr<AodManager> aod;
    std::shared_ptr<GestureHandler> gesture;
    {
        std::lock_guard<std::mutex> lock(components_mutex_);
        raise_to_wake = std::move(raise_to_wake_);
        aod = std::move(aod_manager_);
        gesture = std::move(gesture_handler_);
    }

    if (raise_to_wake) {
        raise_to_wake->stop();
    }
    if (aod) {
        aod->stop();
    }
    if (gesture) {
        gesture->set_event_callback({});
        gesture->stop();
    }
    if (!config_.aod_only) {
        (void)set_dt2w(false);
    }

    log_message(LogLevel::Info, "All touch services stopped");
}

bool TouchHal::start_gestures() {
    GestureConfig gestures = config_.gestures;
    if (!config_.enable_gestures) {
        gestures.single_tap.enabled = false;
        gestures.swipe_up.enabled = false;
        gestures.swipe_down.enabled = false;
        gestures.swipe_left.enabled = false;
        gestures.swipe_right.enabled = false;
        for (auto& entry : gestures.custom) {
            entry.enabled = false;
        }
    }
    if (!config_.enable_dt2w) {
        gestures.double_tap.enabled = false;
    }

    auto handler = std::make_shared<GestureHandler>(
        std::move(gestures), xiaomi_touch_, config_.touchscreen_path,
        config_.tp_gesture_path, config_.enable_uinput_wake, dt2w_enabled_);
    handler->set_event_callback(
        [this](const GestureEvent& event) { handle_gesture_event(event); });
    if (!handler->start()) {
        log_message(LogLevel::Error, "Could not start gesture handler");
        return false;
    }

    std::lock_guard<std::mutex> lock(components_mutex_);
    gesture_handler_ = std::move(handler);
    return true;
}

bool TouchHal::start_aod() {
    auto manager = std::make_shared<AodManager>(
        config_, xiaomi_touch_, sysfs_);
    if (!manager->start()) {
        log_message(LogLevel::Error, "Could not start AOD manager");
        return false;
    }
    std::lock_guard<std::mutex> lock(components_mutex_);
    aod_manager_ = std::move(manager);
    return true;
}

bool TouchHal::start_raise_to_wake() {
    auto manager =
        std::make_shared<RaiseToWakeManager>(config_.raise_to_wake, sysfs_);
    if (!manager->start()) {
        log_message(LogLevel::Error, "Could not start raise-to-wake");
        return false;
    }
    std::lock_guard<std::mutex> lock(components_mutex_);
    raise_to_wake_ = std::move(manager);
    return true;
}

void TouchHal::handle_gesture_event(const GestureEvent& event) {
    if (event.identity.type != GestureType::DoubleTap) {
        return;
    }

    std::shared_ptr<AodManager> aod;
    {
        std::lock_guard<std::mutex> lock(components_mutex_);
        aod = aod_manager_;
    }
    if (!aod || !aod->is_enabled()) {
        return;
    }

    (void)aod->on_music_double_tap(event.x, event.y);
    (void)aod_gesture_handler_.handle_aod_double_tap(event.x, event.y);
}

AodState TouchHal::aod_state() const {
    std::shared_ptr<AodManager> aod;
    {
        std::lock_guard<std::mutex> lock(components_mutex_);
        aod = aod_manager_;
    }
    return aod ? aod->state() : AodState::Off;
}

bool TouchHal::set_dt2w(bool enable) {
    std::lock_guard<std::mutex> lock(dt2w_mutex_);
    enable = enable && config_.enable_dt2w && config_.gestures.double_tap.enabled;
    dt2w_enabled_->store(enable, std::memory_order_release);
    const bool touch_success = xiaomi_touch_->enable_dt2w(enable);
    // tp_gesture is a shared boolean switch. Keep single-tap/swipe detection
    // armed while suppressing DT2W in the dedicated nodes and software gate.
    const bool keep_gestures = running_.load(std::memory_order_acquire) &&
                               other_kernel_gestures_enabled();
    const bool procfs_success = (enable || keep_gestures)
                                    ? procfs_->enable_dt2w()
                                    : procfs_->disable_dt2w();
    const bool input_success = set_input_dt2w(config_.dt2w_input_path, enable);
    const bool sysfs_success = write_dt2w_sysfs(config_.dt2w_sysfs_path, enable);
    const bool compatibility_success =
        sysfs_->exists("dt2w_enable") && sysfs_->write_bool("dt2w_enable", enable);
    const bool success = touch_success || procfs_success || input_success ||
                         sysfs_success || compatibility_success;
    dt2w_apply_pending_.store(!success, std::memory_order_release);
    return success;
}

bool TouchHal::other_kernel_gestures_enabled() const {
    if (!config_.enable_gestures) {
        return false;
    }
    const auto& gestures = config_.gestures;
    if (gestures.single_tap.enabled || gestures.swipe_up.enabled ||
        gestures.swipe_down.enabled || gestures.swipe_left.enabled ||
        gestures.swipe_right.enabled) {
        return true;
    }
    for (const auto& entry : gestures.custom) {
        if (entry.enabled) {
            return true;
        }
    }
    return false;
}

void TouchHal::refresh_dt2w_setting(bool initialize) {
    const auto snapshot = read_dt2w_settings();
    const bool compiled_default =
        config_.enable_dt2w && config_.gestures.double_tap.enabled;
    if (!snapshot) {
        if (initialize || dt2w_apply_pending_.load(std::memory_order_acquire)) {
            // Retry delayed kernel nodes without inventing a new Settings
            // decision when the framework snapshot itself is unavailable.
            (void)set_dt2w(initialize ? compiled_default
                                     : dt2w_enabled_->load(std::memory_order_acquire));
        }
        log_message(LogLevel::Debug,
                    "DT2W Settings snapshot unavailable; keeping current state");
        return;
    }
    const auto requested = resolve_dt2w_setting(*snapshot);
    const bool enabled = requested.value_or(compiled_default) && compiled_default;
    const std::string source = snapshot->gestures_disabled.value_or(false)
                                   ? "disable_gestures"
                                   : (snapshot->modern ? "double_touch_on"
                                                       : (snapshot->legacy ? "double_touch"
                                                                           : "compiled default"));
    const std::string signature =
        source + ":" + (enabled ? "1" : "0") + ":" +
        snapshot->double_touch_off.value_or("null") + ":" +
        snapshot->screen_off_gesture_state.value_or("null");
    if (initialize || dt2w_enabled_->load(std::memory_order_acquire) != enabled ||
        dt2w_apply_pending_.load(std::memory_order_acquire)) {
        (void)set_dt2w(enabled);
    }
    if (signature != dt2w_setting_signature_) {
        dt2w_setting_signature_ = signature;
        log_message(LogLevel::Info,
                    "DT2W " + std::string(enabled ? "enabled" : "disabled") +
                        " by " + source);
        log_message(LogLevel::Debug,
                    "DT2W observed double_touch_off=" +
                        snapshot->double_touch_off.value_or("null") +
                        " oplus_screen_off_gesture_state=" +
                        snapshot->screen_off_gesture_state.value_or("null") +
                        " (diagnostic only)");
    }
}

void TouchHal::monitor_dt2w_settings() {
    std::unique_lock<std::mutex> lock(settings_wait_mutex_);
    while (running_.load(std::memory_order_acquire)) {
        if (settings_wait_.wait_for(lock, std::chrono::seconds(2), [this] {
                return !running_.load(std::memory_order_acquire);
            })) {
            break;
        }
        lock.unlock();
        if (running_.load(std::memory_order_acquire)) {
            refresh_dt2w_setting();
        }
        lock.lock();
    }
}

bool TouchHal::set_aod(bool enable) {
    std::shared_ptr<AodManager> aod;
    {
        std::lock_guard<std::mutex> lock(components_mutex_);
        aod = aod_manager_;
    }
    if (!aod) {
        return false;
    }
    return enable ? aod->enable_aod() : aod->disable_aod();
}

bool TouchHal::set_aod_brightness(uint8_t brightness) {
    std::shared_ptr<AodManager> aod;
    {
        std::lock_guard<std::mutex> lock(components_mutex_);
        aod = aod_manager_;
    }
    return aod && aod->set_brightness(brightness);
}

bool TouchHal::set_full_screen_aod(bool enable) {
    std::shared_ptr<AodManager> aod;
    {
        std::lock_guard<std::mutex> lock(components_mutex_);
        aod = aod_manager_;
    }
    if (!aod) {
        return false;
    }
    return enable ? aod->enable_full_screen() : aod->disable_full_screen();
}

bool TouchHal::set_seamless_aod(bool enable) {
    std::shared_ptr<AodManager> aod;
    {
        std::lock_guard<std::mutex> lock(components_mutex_);
        aod = aod_manager_;
    }
    if (!aod) {
        return false;
    }
    return enable ? aod->enable_seamless() : aod->disable_seamless();
}

bool TouchHal::set_game_mode(bool enable) {
    const bool touch_success = xiaomi_touch_->set_game_mode(enable);
    const bool sysfs_success = sysfs_->set_game_mode(enable);
    return touch_success || sysfs_success;
}

bool TouchHal::set_report_rate(uint32_t rate) {
    const bool touch_success =
        xiaomi_touch_->set_report_rate(static_cast<int32_t>(rate));
    const bool sysfs_success = sysfs_->set_report_rate(rate);
    return touch_success || sysfs_success;
}

bool TouchHal::handle_kernel_gesture(uint8_t gesture_id) {
    if (gesture_id == gesture_ids::DoubleTap &&
        !dt2w_enabled_->load(std::memory_order_acquire)) {
        return false;
    }
    std::shared_ptr<GestureHandler> gesture;
    {
        std::lock_guard<std::mutex> lock(components_mutex_);
        gesture = gesture_handler_;
    }
    if (!gesture || !gesture->handle_kernel_gesture(gesture_id)) {
        return false;
    }
    if (gesture_id == gesture_ids::DoubleTap) {
        (void)aod_gesture_handler_.handle_aod_double_tap(0, 0);
    }
    return true;
}

bool TouchHal::handle_proximity(bool near) {
    std::shared_ptr<AodManager> aod;
    {
        std::lock_guard<std::mutex> lock(components_mutex_);
        aod = aod_manager_;
    }
    return aod && aod->on_proximity(near);
}

}  // namespace oplus::touch

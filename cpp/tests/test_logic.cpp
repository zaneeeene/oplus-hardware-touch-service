#include "oplus_touch/config.hpp"
#include "oplus_touch/doze.hpp"
#include "oplus_touch/evdev.hpp"
#include "oplus_touch/gesture.hpp"
#include "oplus_touch/panel_feature.hpp"
#include "oplus_touch/pickup_sensor.hpp"
#include "oplus_touch/procfs.hpp"
#include "oplus_touch/screen_state.hpp"
#include "oplus_touch/uinput.hpp"
#include "oplus_touch/xiaomi_touch.hpp"

#include <cstdint>
#include <cstdlib>
#include <fcntl.h>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <linux/input.h>
#include <limits>
#include <string>
#include <unistd.h>

namespace {

int g_failures = 0;

#define CHECK(condition)                                                       \
    do {                                                                       \
        if (!(condition)) {                                                    \
            std::cerr << __FILE__ << ":" << __LINE__ << ": CHECK failed: "    \
                      << #condition << "\n";                                   \
            ++g_failures;                                                      \
        }                                                                      \
    } while (false)

void test_config() {
    const oplus::touch::TouchConfig config;
    CHECK(config.xiaomi_touch_path == "/dev/xiaomi-touch");
    CHECK(config.tp_gesture_path == "/proc/tp_gesture");
    CHECK(config.dt2w_input_path == "/dev/input/event3");
    CHECK(config.enable_aod);
    CHECK(config.enable_dt2w);
    CHECK(config.enable_gestures);
    CHECK(config.enable_raise_to_wake);
    CHECK(config.enable_uinput_wake);
    CHECK(config.enable_full_screen_aod);
    CHECK(config.enable_seamless_aod);
    CHECK(config.aod_keepalive.enabled);
    CHECK(config.aod_defaults.enabled);
    CHECK(config.aod_panel_service.enabled);
    CHECK(config.aod_defaults.marker == "oplus_touch_hal_aod_defaults_v3");
    CHECK(config.gestures.double_tap.gesture_id == 0x22);
}

void test_screen_state() {
    using oplus::touch::ScreenState;
    using oplus::touch::resolve_screen_state;
    using oplus::touch::screen_is_doze;
    using oplus::touch::screen_is_off_or_doze;
    using oplus::touch::screen_state_from_raw;

    CHECK(screen_state_from_raw(1) == ScreenState::Off);
    CHECK(screen_state_from_raw(2) == ScreenState::On);
    CHECK(screen_state_from_raw(3) == ScreenState::Doze);
    CHECK(screen_state_from_raw(4) == ScreenState::DozeSuspend);
    CHECK(screen_state_from_raw(99) == ScreenState::Unknown);
    CHECK(screen_is_doze(ScreenState::Doze));
    CHECK(screen_is_doze(ScreenState::DozeSuspend));
    CHECK(screen_is_off_or_doze(ScreenState::Off));
    CHECK(!screen_is_off_or_doze(ScreenState::On));

    CHECK(resolve_screen_state(ScreenState::On, 0) == ScreenState::Off);
    CHECK(resolve_screen_state(ScreenState::On, 100) == ScreenState::On);
    CHECK(resolve_screen_state(ScreenState::Doze, 0) == ScreenState::Doze);
    CHECK(resolve_screen_state(std::nullopt, 100) == ScreenState::On);
    CHECK(resolve_screen_state(std::nullopt, std::nullopt) ==
          ScreenState::Unknown);
}

void test_taps() {
    using oplus::touch::TapOutcomeKind;
    using oplus::touch::TapState;

    TapState awake;
    awake.note_down(1000, false);
    CHECK(awake.finish(1100, true, true).kind == TapOutcomeKind::None);
    awake.note_down(1200, false);
    CHECK(awake.second_tap_started);
    CHECK(awake.finish(1300, true, true).kind == TapOutcomeKind::None);

    TapState asleep;
    asleep.x = 540;
    asleep.y = 1200;
    asleep.note_down(1000, true);
    const auto first = asleep.finish(1100, true, true);
    CHECK(first.kind == TapOutcomeKind::Single);
    asleep.note_down(1200, true);
    CHECK(asleep.second_tap_started);
    const auto second = asleep.finish(1300, true, true);
    CHECK(second.kind == TapOutcomeKind::Double);
    CHECK(second.x == 540);
    CHECK(second.y == 1200);

    TapState slow;
    slow.note_down(1000, true);
    const auto first_single = slow.finish(1100, true, true);
    CHECK(first_single.kind == TapOutcomeKind::Single);
    slow.note_down(1500, true);
    CHECK(!slow.second_tap_started);
    CHECK(slow.sequence_id != first_single.sequence_id);
}

void test_procfs() {
    using namespace oplus::touch;
    const std::string path =
        (std::filesystem::temp_directory_path() /
         ("oplus-touch-cpp-test-" + std::to_string(getpid())))
            .string();
    {
        std::ofstream stream(path, std::ios::trunc);
        stream << "0\n";
    }

    ProcfsTouch procfs(path, "/nonexistent");
    CHECK(procfs.set_gesture_mask(uint64_t{1} << gesture_ids::DoubleTap));
    CHECK(procfs.read_gesture().value_or("") == "1");
    CHECK(procfs.set_gesture_mask(0));
    CHECK(procfs.read_gesture().value_or("") == "0");

    const auto parsed = procfs.parse_gesture_info("34 540 1200 99");
    CHECK(parsed.has_value());
    if (parsed) {
        CHECK(parsed->gesture_id == 34);
        CHECK(parsed->x == 540);
        CHECK(parsed->y == 1200);
        CHECK(parsed->timestamp == 99);
    }

    const uint8_t ids[] = {gesture_ids::DoubleTap, gesture_ids::FodRelease};
    CHECK(create_gesture_mask(ids, 2) ==
          ((uint64_t{1} << gesture_ids::DoubleTap) |
           (uint64_t{1} << gesture_ids::FodRelease)));
    std::filesystem::remove(path);
}

void test_input_dt2w() {
    using namespace oplus::touch;
    const std::string path =
        (std::filesystem::temp_directory_path() /
         ("oplus-touch-cpp-evdev-" + std::to_string(getpid())))
            .string();
    CHECK(!set_input_dt2w(path, true));
    CHECK(!std::filesystem::exists(path));
    {
        std::ofstream stream(path, std::ios::binary);
    }
    for (bool enable : {true, false}) {
        CHECK(set_input_dt2w(path, enable));
        CHECK(std::filesystem::file_size(path) == sizeof(struct input_event));
        struct input_event event{};
        std::ifstream stream(path, std::ios::binary);
        stream.read(reinterpret_cast<char*>(&event), sizeof(event));
        CHECK(stream.gcount() == static_cast<std::streamsize>(sizeof(event)));
        CHECK(event.time.tv_sec == 0);
        CHECK(event.time.tv_usec == 0);
        CHECK(event.type == EV_SYN);
        CHECK(event.code == SYN_CONFIG);
        CHECK(event.value == (enable ? 5 : 4));
    }
    std::filesystem::remove(path);
}

void test_xiaomi_abi() {
    using namespace oplus::touch;
    CHECK(XiaomiTouch::ioctl_request(XiaomiTouchCmd::SetCurValue) == 0x5400UL);
    CHECK(XiaomiTouch::ioctl_request(XiaomiTouchCmd::SetLongValue) == 0x5407UL);
    CHECK(static_cast<uint32_t>(XiaomiTouchMode::AodEnable) == 11);
    CHECK(static_cast<uint32_t>(XiaomiTouchMode::DoubletapMode) == 14);
    CHECK(static_cast<uint32_t>(XiaomiTouchMode::ModeNum) == 16);
}

void test_doze_logic() {
    using namespace oplus::touch;
    CHECK(parse_dbv("0x03 ,0x28") == 808);
    CHECK(parse_dbv("noise 0x00 ,0x10 trailing") == 16);
    CHECK(!parse_dbv("busy"));

    CHECK(permits_doze_level(ScreenState::On, 0));
    CHECK(permits_doze_level(ScreenState::Doze, 1));
    CHECK(permits_doze_level(ScreenState::DozeSuspend, 2));
    CHECK(!permits_doze_level(ScreenState::On, 1));
    CHECK(!permits_doze_level(ScreenState::Off, 0));
    CHECK(!permits_doze_level(ScreenState::Doze, 0));
    CHECK(!permits_doze_level(std::nullopt, 1));

    CHECK(!should_write_dbv(15, 808, 15, false));
    CHECK(should_write_dbv(15, 808, 15, true));
    CHECK(should_write_dbv(42, 808, 5, false));
    CHECK(!should_write_dbv(808, 808, 15, true));
    CHECK(!should_write_dbv(-1, 808, 15, true));
    CHECK(!should_write_dbv_fallback(false, true, false));
    CHECK(!should_write_dbv_fallback(true, false, false));
    CHECK(should_write_dbv_fallback(true, true, false));
    CHECK(!should_write_dbv_fallback(true, true, true));
    CHECK(should_reclassify_fade(true, true, 8));
    CHECK(should_reclassify_fade(true, true, 0));
    CHECK(!should_reclassify_fade(true, true, 40));
    CHECK(!should_reclassify_fade(true, false, 8));
    CHECK(!should_reclassify_fade(false, true, 8));
    CHECK(!should_reclassify_fade(true, true, -1));

    AodKeepaliveConfig config;
    auto [level, dbv] = classic_aod_target(config);
    CHECK(level == 1);
    CHECK(dbv == 808);
    config.classic_doze_level = 99;
    config.classic_dbv = 1;
    auto [clamped_level, clamped_dbv] = classic_aod_target(config);
    CHECK(clamped_level == 2);
    CHECK(clamped_dbv == 16);

    CHECK(should_retry_awake_cleanup(ScreenState::On, -1));
    CHECK(should_retry_awake_cleanup(ScreenState::On, 1));
    CHECK(!should_retry_awake_cleanup(ScreenState::On, 0));
    CHECK(!should_retry_awake_cleanup(ScreenState::Doze, -1));
    CHECK(!should_retry_awake_cleanup(std::nullopt, -1));
}

void test_panel_feature() {
    using namespace oplus::touch;
    CHECK(kPanelAodCapabilities == 15);
    CHECK(kPanelUdfpsLocalHbm == 16);
    CHECK(kPanelTransactionGetFeatureValue == 1);
    CHECK(kPanelTransactionSetFeatureValue == 2);
    CHECK(kPanelTransactionGetInfo == 3);
    CHECK(kPanelTransactionGetInterfaceVersion == 16'777'215);
    CHECK(kPanelTransactionGetInterfaceHash == 16'777'214);
    CHECK(panel_feature_value(kPanelFeatureAodCaps) == 15);
    CHECK(panel_feature_value(kPanelFeatureUdfpsType) == 16);
    CHECK(!panel_feature_value(999));
}

void test_pickup_sensors() {
    using namespace oplus::touch;
    using namespace oplus::touch::detail;
    auto sensor = [](const std::string& string_type, int32_t type, bool wakeup) {
        SensorDescriptor result;
        result.name = "Pickup Gesture";
        result.string_type = string_type;
        result.type_code = type;
        result.wakeup = wakeup;
        return result;
    };
    RaiseToWakeConfig config;
    CHECK(config.prefer_wakeup_sensor);
    std::vector<SensorDescriptor> sensors{
        sensor("android.sensor.pick_up_gesture", 25, true),
        sensor("xiaomi pick up sensor", 123456, true),
        sensor("renamed.vendor.pickup", 33171036, true),
        sensor("xiaomi.sensor.pickup", 33171036, true),
        sensor("xiaomi.sensor.pickup", 33171036, false),
    };
    // Default must choose the wake-up variant: non-wakeup sensors do not
    // deliver events while the AP is suspended.
    CHECK(select_pickup_sensor_index(sensors, config) == 3);
    config.prefer_wakeup_sensor = false;
    CHECK(select_pickup_sensor_index(sensors, config) == 4);
    config.prefer_wakeup_sensor = true;

    // The proven Xiaomi path stays ahead of automatic fallbacks.
    sensors.resize(3);
    CHECK(select_pickup_sensor_index(sensors, config) == 2);
    config.prefer_wakeup_sensor = false;
    sensors.push_back(sensor("renamed.vendor.pickup", 33171036, false));
    CHECK(select_pickup_sensor_index(sensors, config) == 3);
    config.prefer_wakeup_sensor = true;

    // MediaTek and standard Android fallbacks favor wake-up delivery even
    // when the original Xiaomi configuration prefers its non-wake-up sensor.
    sensors = {sensor("xiaomi pick up sensor", 123456, false),
               sensor("xiaomi pick up sensor", 123456, true),
               sensor("android.sensor.pick_up_gesture", 25, true)};
    CHECK(select_pickup_sensor_index(sensors, config) == 1);
    sensors = {sensor("renamed", 25, false),
               sensor("android.sensor.pick_up_gesture", 123456, true)};
    CHECK(select_pickup_sensor_index(sensors, config) == 1);
    sensors.resize(1);
    CHECK(select_pickup_sensor_index(sensors, config) == 0);

    config.sensor_type = "custom.pickup";
    sensors.push_back(sensor("custom.pickup", 654321, false));
    CHECK(select_pickup_sensor_index(sensors, config) == 1);
    config.sensor_type.clear();
    sensors = {sensor("", 22, true),
               sensor("android.sensor.tilt_detector", 22, true),
               sensor("android.sensor.accelerometer", 1, true),
               sensor("vendor.motion.pickup", 654321, true)};
    CHECK(!select_pickup_sensor_index(sensors, config));

    auto selected = sensor("xiaomi pick up sensor", 33171036, true);
    selected.handle = 56;
    CHECK(pickup_event_matches(selected, 33171036, 56));
    CHECK(!pickup_event_matches(selected, 33171036, 57));
    CHECK(!pickup_event_matches(selected, 25, 56));
    selected.reporting_mode = 2;
    CHECK(pickup_sensor_is_one_shot(selected));
    selected.reporting_mode = 3;
    CHECK(!pickup_sensor_is_one_shot(selected));
    selected.reporting_mode = 1;
    CHECK(!pickup_sensor_is_one_shot(selected));

    SensorDescriptor standard;
    standard.string_type = "xiaomi.sensor.pickup";
    standard.type_code = 33171036;
    CHECK(!pickup_uses_inverted_values(standard));
    CHECK(pickup_value_is_trigger(standard, 1.0F));
    CHECK(pickup_value_is_trigger(standard, 1.0F + std::numeric_limits<float>::epsilon()));
    CHECK(!pickup_value_is_trigger(
        standard, 1.0F + 2.0F * std::numeric_limits<float>::epsilon()));
    CHECK(!pickup_value_is_trigger(standard, 0.0F));
    CHECK(!pickup_value_is_trigger(standard, 2.0F));
    CHECK(pickup_value_is_put_down(standard, 2.0F));
    CHECK(!pickup_value_is_put_down(standard, 1.0F));
    for (const float invalid : {std::numeric_limits<float>::quiet_NaN(),
                                std::numeric_limits<float>::infinity(),
                                -std::numeric_limits<float>::infinity()}) {
        CHECK(!pickup_value_is_trigger(standard, invalid));
        CHECK(!pickup_value_is_put_down(standard, invalid));
    }

    SensorDescriptor mediatek;
    mediatek.string_type = "xiaomi pick up sensor";
    mediatek.type_code = 33171036;
    CHECK(pickup_uses_inverted_values(mediatek));
    CHECK(pickup_value_is_trigger(mediatek, 2.0F));
    CHECK(!pickup_value_is_trigger(mediatek, 1.0F));
    CHECK(pickup_value_is_put_down(mediatek, 1.0F));
    CHECK(!pickup_value_is_put_down(mediatek, 2.0F));
}

void test_pickup_activation() {
    using oplus::touch::detail::PickupActivationState;
    PickupActivationState state;
    CHECK(state.transition_due(true, 100));
    state.complete_transition(true, 0, 100);
    CHECK(state.enabled);
    CHECK(!state.transition_due(true, 101));
    CHECK(state.transition_due(false, 101));
    state.complete_transition(false, 0, 101);
    CHECK(!state.enabled);
    CHECK(state.transition_due(true, 102));

    // Failed operations retry after five seconds, while successful state
    // transitions never delay a quick screen-on/screen-off sequence.
    state.complete_transition(true, -1, 102);
    CHECK(!state.enabled);
    CHECK(!state.transition_due(true, 5101));
    CHECK(state.transition_due(true, 5102));
    state.complete_transition(true, 0, 5102);
    state.complete_transition(false, -1, 5103);
    CHECK(state.enabled);
    CHECK(!state.transition_due(false, 5104));
    CHECK(state.transition_due(false, 10103));
    state.complete_transition(false, 0, 10103);
    CHECK(!state.enabled);
    CHECK(state.transition_due(true, 10104));

    // A failure for the opposite target does not block the new target.
    state.enabled = true;
    state.last_failure = std::pair{true, uint64_t{10104}};
    CHECK(state.transition_due(false, 10105));

    // A failed post-pickup disable must complete before another arm cycle,
    // even if the wake command failed and the display remains off.
    bool cycle_consumed = true;
    const bool screen_off_and_setting_enabled = true;
    state.complete_transition(false, -1, 10105);
    CHECK(state.enabled);
    CHECK(!state.transition_due(screen_off_and_setting_enabled && !cycle_consumed,
                                10106));
    CHECK(state.transition_due(screen_off_and_setting_enabled && !cycle_consumed,
                               15105));
    state.complete_transition(false, 0, 15105);
    if (!state.enabled) {
        cycle_consumed = false;
    }
    CHECK(state.transition_due(screen_off_and_setting_enabled && !cycle_consumed,
                               15106));
}

void test_pickup_power_actions() {
    using namespace oplus::touch;
    using namespace oplus::touch::detail;
    SensorDescriptor vendor;
    vendor.type_code = kXiaomiPickupType;
    vendor.string_type = "xiaomi.sensor.pickup";
    CHECK(pickup_supports_put_down(vendor));
    CHECK(pickup_should_monitor(vendor, ScreenState::On));
    CHECK(pickup_should_monitor(vendor, ScreenState::Off));
    CHECK(pickup_should_monitor(vendor, ScreenState::Doze));
    CHECK(pickup_should_monitor(vendor, ScreenState::DozeSuspend));
    CHECK(!pickup_should_monitor(vendor, ScreenState::Unknown));
    CHECK(pickup_action_for_state(vendor, 1.0F, ScreenState::Off) ==
          PickupAction::Wake);
    CHECK(pickup_action_for_state(vendor, 1.0F, ScreenState::Doze) ==
          PickupAction::Wake);
    CHECK(pickup_action_for_state(vendor, 1.0F, ScreenState::DozeSuspend) ==
          PickupAction::Wake);
    CHECK(pickup_action_for_state(vendor, 1.0F, ScreenState::On) ==
          PickupAction::None);
    CHECK(pickup_action_for_state(vendor, 2.0F, ScreenState::On) ==
          PickupAction::Sleep);
    for (const ScreenState state : {ScreenState::Off, ScreenState::Doze,
                                    ScreenState::DozeSuspend, ScreenState::Unknown}) {
        CHECK(pickup_action_for_state(vendor, 2.0F, state) == PickupAction::None);
    }
    for (const float invalid : {0.0F, 3.0F,
                                std::numeric_limits<float>::quiet_NaN(),
                                std::numeric_limits<float>::infinity(),
                                -std::numeric_limits<float>::infinity()}) {
        CHECK(pickup_action_for_state(vendor, invalid, ScreenState::On) ==
              PickupAction::None);
    }
    vendor.type_code = 123456;
    vendor.string_type = "xiaomi pick up sensor";
    CHECK(pickup_supports_put_down(vendor));
    // MediaTek values are inverted: 2.0 wakes, 1.0 lowers.
    CHECK(pickup_action_for_state(vendor, 2.0F, ScreenState::Off) ==
          PickupAction::Wake);
    CHECK(pickup_action_for_state(vendor, 1.0F, ScreenState::Off) ==
          PickupAction::None);
    CHECK(pickup_action_for_state(vendor, 1.0F, ScreenState::On) ==
          PickupAction::Sleep);
    CHECK(pickup_action_for_state(vendor, 2.0F, ScreenState::On) ==
          PickupAction::None);
    vendor.string_type = "custom.pickup";
    CHECK(!pickup_supports_put_down(vendor));
    CHECK(!pickup_should_monitor(vendor, ScreenState::On));
    CHECK(pickup_action_for_state(vendor, 2.0F, ScreenState::On) ==
          PickupAction::None);

    // Standard Android pickup metadata takes precedence over vendor aliases.
    vendor.type_code = kAndroidPickupType;
    vendor.string_type = "xiaomi.sensor.pickup";
    CHECK(!pickup_supports_put_down(vendor));
    CHECK(!pickup_should_monitor(vendor, ScreenState::On));
    CHECK(pickup_action_for_state(vendor, 2.0F, ScreenState::On) ==
          PickupAction::None);
    vendor.type_code = kXiaomiPickupType;
    vendor.string_type = "android.sensor.pick_up_gesture";
    CHECK(!pickup_supports_put_down(vendor));
    CHECK(pickup_action_for_state(vendor, 2.0F, ScreenState::On) ==
          PickupAction::None);

    // The fallback emits a sleep-specific key, never a power toggle.
    const auto path = std::filesystem::temp_directory_path() /
                      ("oplus-touch-sleep-" + std::to_string(getpid()));
    const int fd = ::open(path.c_str(), O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    CHECK(fd >= 0);
    if (fd >= 0) {
        WakeInjector injector(fd);
        CHECK(injector.emit_sleep());
    }
    std::ifstream stream(path, std::ios::binary);
    struct input_event events[4]{};
    stream.read(reinterpret_cast<char*>(events), sizeof(events));
    CHECK(stream.gcount() == static_cast<std::streamsize>(sizeof(events)));
    CHECK(events[0].type == EV_KEY && events[0].code == KEY_SLEEP &&
          events[0].value == 1);
    CHECK(events[1].type == EV_SYN && events[1].code == SYN_REPORT);
    CHECK(events[2].type == EV_KEY && events[2].code == KEY_SLEEP &&
          events[2].value == 0);
    CHECK(events[3].type == EV_SYN && events[3].code == SYN_REPORT);
    std::filesystem::remove(path);
}

void test_pickup_sequence() {
    using namespace oplus::touch;
    using namespace oplus::touch::detail;
    SensorDescriptor vendor;
    vendor.type_code = kXiaomiPickupType;
    vendor.string_type = "xiaomi.sensor.pickup";
    PickupSequenceState sequence;

    // A delayed initial state or repeated table report cannot turn off an
    // already-on display without an observed pickup in this enabled session.
    CHECK(sequence.observe(vendor, 2.0F, ScreenState::On) == PickupAction::None);
    CHECK(sequence.observe(vendor, 2.0F, ScreenState::On) == PickupAction::None);
    CHECK(sequence.observe(vendor, 1.0F, ScreenState::On) == PickupAction::None);
    CHECK(sequence.saw_pickup);
    CHECK(sequence.observe(vendor, 2.0F, ScreenState::On) == PickupAction::Sleep);
    CHECK(!sequence.saw_pickup);
    CHECK(sequence.observe(vendor, 2.0F, ScreenState::On) == PickupAction::None);

    // An intentional post-wake sensor rearm preserves this sequence so
    // lowering the phone after it wakes still turns the display off.
    CHECK(sequence.observe(vendor, 1.0F, ScreenState::Off) == PickupAction::Wake);
    CHECK(sequence.observe(vendor, 2.0F, ScreenState::On) == PickupAction::Sleep);
    CHECK(sequence.observe(vendor, 1.0F, ScreenState::On) == PickupAction::None);
    CHECK(sequence.observe(vendor, 2.0F, ScreenState::Off) == PickupAction::None);
    CHECK(sequence.observe(vendor, 2.0F, ScreenState::On) == PickupAction::None);

    // Disabling the shared Settings toggle or losing screen state clears
    // the held baseline; a new pickup is required before sleeping again.
    (void)sequence.observe(vendor, 1.0F, ScreenState::On);
    sequence.reset();
    CHECK(sequence.observe(vendor, 2.0F, ScreenState::On) == PickupAction::None);
    (void)sequence.observe(vendor, 1.0F, ScreenState::On);
    CHECK(sequence.observe(vendor, 1.0F, ScreenState::Unknown) == PickupAction::None);
    CHECK(sequence.observe(vendor, 2.0F, ScreenState::On) == PickupAction::None);

    vendor.type_code = kAndroidPickupType;
    CHECK(sequence.observe(vendor, 1.0F, ScreenState::Off) == PickupAction::Wake);
    CHECK(!sequence.saw_pickup);
    CHECK(sequence.observe(vendor, 2.0F, ScreenState::On) == PickupAction::None);

    // MediaTek alias uses inverted values: 2.0 picks up, 1.0 puts down.
    SensorDescriptor mediatek;
    mediatek.type_code = kXiaomiPickupType;
    mediatek.string_type = "xiaomi pick up sensor";
    PickupSequenceState mtk_sequence;
    CHECK(mtk_sequence.observe(mediatek, 1.0F, ScreenState::Off) ==
          PickupAction::None);
    CHECK(mtk_sequence.observe(mediatek, 2.0F, ScreenState::Off) ==
          PickupAction::Wake);
    CHECK(mtk_sequence.observe(mediatek, 2.0F, ScreenState::On) ==
          PickupAction::None);
    CHECK(mtk_sequence.saw_pickup);
    CHECK(mtk_sequence.observe(mediatek, 1.0F, ScreenState::On) ==
          PickupAction::Sleep);
    CHECK(!mtk_sequence.saw_pickup);
}

}  // namespace

int main() {
    test_config();
    test_screen_state();
    test_taps();
    test_procfs();
    test_input_dt2w();
    test_xiaomi_abi();
    test_doze_logic();
    test_panel_feature();
    test_pickup_sensors();
    test_pickup_activation();
    test_pickup_power_actions();
    test_pickup_sequence();
    if (g_failures != 0) {
        std::cerr << g_failures << " test assertion(s) failed\n";
        return 1;
    }
    std::cout << "C++ logic tests passed\n";
    return 0;
}

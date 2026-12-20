#include "oplus_touch/common.hpp"
#include "oplus_touch/dt2w_settings.hpp"
#include "oplus_touch/hal.hpp"

#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <unistd.h>

namespace {

int failures = 0;

#define CHECK(condition)                                                  \
    do {                                                                  \
        if (!(condition)) {                                               \
            std::cerr << __FILE__ << ":" << __LINE__ << ": " << #condition \
                      << " failed\n";                                    \
            ++failures;                                                   \
        }                                                                 \
    } while (false)

void test_setting_resolution() {
    using namespace oplus::touch;
    CHECK(!resolve_dt2w_setting(Dt2wSettingsSnapshot{}));
    Dt2wSettingsSnapshot snapshot;
    snapshot.legacy = true;
    CHECK(resolve_dt2w_setting(snapshot) == true);
    snapshot.modern = false;
    CHECK(resolve_dt2w_setting(snapshot) == false);
    snapshot.modern = true;
    snapshot.legacy = false;
    CHECK(resolve_dt2w_setting(snapshot) == true);
    snapshot.gestures_disabled = true;
    CHECK(resolve_dt2w_setting(snapshot) == false);
    snapshot = {};
    snapshot.gestures_disabled = true;
    CHECK(resolve_dt2w_setting(snapshot) == false);
}

void test_setting_snapshot_parser() {
    using namespace oplus::touch;
    const auto missing = parse_dt2w_settings("unrelated_secret=private\n");
    CHECK(missing);
    CHECK(!resolve_dt2w_setting(*missing));
    const auto modern = parse_dt2w_settings(
        "oplus_customize_gesture_double_touch_on=0\n"
        "oplus_customize_gesture_double_touch=1\n"
        "oplus_customize_gesture_double_touch_off=1\n"
        "oplus_screen_off_gesture_state=512\n");
    CHECK(modern);
    CHECK(resolve_dt2w_setting(*modern) == false);
    CHECK(modern->double_touch_off == "1");
    CHECK(modern->screen_off_gesture_state == "512");
    const auto legacy = parse_dt2w_settings(
        "oplus_customize_gesture_double_touch_on=-1\n"
        "oplus_customize_gesture_double_touch= true \n");
    CHECK(legacy);
    CHECK(resolve_dt2w_setting(*legacy) == true);
    const auto empty = parse_dt2w_settings(
        "oplus_customize_gesture_double_touch_on=null\n"
        "oplus_customize_gesture_double_touch=\n");
    CHECK(empty);
    CHECK(!resolve_dt2w_setting(*empty));
    CHECK(!parse_dt2w_settings("oplus_customize_gesture_double_touch_on=garbage\n"));
    CHECK(!parse_dt2w_settings("oplus_customize_gesture_double_touch=-1\n"));
    CHECK(!parse_dt2w_settings("disable_gestures=-1\n"));
    CHECK(!parse_dt2w_settings("oplus_customize_gesture_double_touch_on=1\n"
                               "oplus_customize_gesture_double_touch_on=0\n"));
    const auto diagnostic = parse_dt2w_settings(
        "oplus_customize_gesture_double_touch_off=unrecognized\n"
        "oplus_screen_off_gesture_state=65535\n");
    CHECK(diagnostic);
    CHECK(!resolve_dt2w_setting(*diagnostic));
    CHECK(!parse_dt2w_settings("disable_gestures=2\n"));
}

void test_sysfs_backend_and_independent_failures() {
    using namespace oplus::touch;
    const auto directory = std::filesystem::temp_directory_path() /
                           ("oplus-dt2w-test-" + std::to_string(getpid()));
    std::filesystem::create_directories(directory);
    const auto node = directory / "double_tap";
    {
        std::ofstream output(node);
        output << "0\n";
    }
    CHECK(write_dt2w_sysfs(node.string(), true));
    CHECK(read_file(node.string()) == "1\n");
    CHECK(write_dt2w_sysfs(node.string(), false));
    CHECK(read_file(node.string()) == "0\n");
    const auto missing = directory / "missing";
    CHECK(!write_dt2w_sysfs(missing.string(), true));
    CHECK(!std::filesystem::exists(missing));

    TouchConfig config;
    config.xiaomi_touch_path = missing.string();
    config.tp_gesture_path = missing.string();
    config.dt2w_input_path = missing.string();
    config.dt2w_sysfs_path = node.string();
    config.enable_gestures = false;
    config.sysfs.touch_mode_path = missing.string();
    config.sysfs.gesture_enable_path = missing.string();
    config.sysfs.fod_enable_path = missing.string();
    config.sysfs.report_rate_path = missing.string();
    config.sysfs.panel_vendor_path = missing.string();
    config.sysfs.dt2w_enable_path = missing.string();
    {
        TouchHal hal(config);
        CHECK(hal.set_dt2w(true));
        CHECK(read_file(node.string()) == "1\n");
        CHECK(hal.set_dt2w(false));
        CHECK(read_file(node.string()) == "0\n");
    }
    config.enable_dt2w = false;
    {
        TouchHal hal(config);
        CHECK(hal.set_dt2w(true));
        CHECK(read_file(node.string()) == "0\n");
    }

    const auto proc = directory / "tp_gesture";
    {
        std::ofstream output(proc);
        output << "0\n";
    }
    config.enable_dt2w = true;
    config.tp_gesture_path = proc.string();
    config.dt2w_sysfs_path = missing.string();
    {
        TouchHal hal(config);
        CHECK(hal.set_dt2w(true));
        CHECK(read_file(proc.string()) == "1\n");
        CHECK(hal.set_dt2w(false));
        CHECK(read_file(proc.string()) == "0\n");
    }
    CHECK(!std::filesystem::exists(missing));
    std::filesystem::remove_all(directory);
}

void test_run_command_capture_and_timeout() {
    using namespace oplus::touch;
    const char* shell = access("/system/bin/sh", X_OK) == 0 ? "/system/bin/sh" : "/bin/sh";
    const auto captured = run_command({shell, "-c", "printf 'a=1\\n'"}, true, false, 1000);
    CHECK(captured.started);
    CHECK(captured.exit_code == 0);
    CHECK(captured.output == "a=1\n");

    const auto timed_out = run_command({shell, "-c", "sleep 2"}, false, false, 100);
    CHECK(timed_out.started);
    CHECK(timed_out.exit_code == -1);
    CHECK(timed_out.error == "command timed out");
}

}  // namespace

int main() {
    test_setting_resolution();
    test_setting_snapshot_parser();
    test_sysfs_backend_and_independent_failures();
    test_run_command_capture_and_timeout();
    if (failures != 0) {
        return 1;
    }
    std::cout << "C++ DT2W settings tests passed\n";
    return 0;
}

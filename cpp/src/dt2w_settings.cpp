#include "oplus_touch/dt2w_settings.hpp"

#include "oplus_touch/common.hpp"

#include <array>

namespace oplus::touch {
namespace {

std::optional<std::string> read_settings_listing() {
    // Use the native `cmd settings` entry point instead of the `settings`
    // shell wrapper, which is not executable from a vendor/ODM domain.
    const auto result = run_command(
        {"/system/bin/cmd", "settings", "--user", "current", "list", "secure"},
        true, false, 1500);
    if (!result.started || result.exit_code != 0) {
        return std::nullopt;
    }
    return result.output;
}

}  // namespace

bool parse_dt2w_setting(std::string_view text, std::optional<bool>* value) {
    const auto content = trim(text);
    if (content == "null" || content.empty()) {
        value->reset();
        return true;
    }
    if (content == "0" || content == "1" || content == "true" || content == "false") {
        *value = content == "1" || content == "true";
        return true;
    }
    return false;
}

std::optional<bool> resolve_dt2w_setting(const Dt2wSettingsSnapshot& snapshot) {
    if (snapshot.gestures_disabled.value_or(false)) {
        return false;
    }
    return snapshot.modern ? snapshot.modern : snapshot.legacy;
}

std::optional<Dt2wSettingsSnapshot> parse_dt2w_settings(std::string_view listing) {
    Dt2wSettingsSnapshot snapshot;
    const std::array<std::pair<std::string_view, std::optional<bool>*>, 3> keys = {{
        {"oplus_customize_gesture_double_touch_on", &snapshot.modern},
        {"oplus_customize_gesture_double_touch", &snapshot.legacy},
        {"disable_gestures", &snapshot.gestures_disabled},
    }};
    std::array<bool, 3> seen{};
    while (!listing.empty()) {
        const auto end = listing.find('\n');
        const auto line = listing.substr(0, end);
        const auto equals = line.find('=');
        if (equals != std::string_view::npos) {
            const auto key = line.substr(0, equals);
            const auto value = line.substr(equals + 1);
            for (size_t index = 0; index < keys.size(); ++index) {
                if (key == keys[index].first) {
                    if (seen[index]) {
                        return std::nullopt;
                    }
                    if (index == 0 && trim(value) == "-1") {
                        keys[index].second->reset();
                    } else if (!parse_dt2w_setting(value, keys[index].second)) {
                        return std::nullopt;
                    }
                    seen[index] = true;
                }
            }
            if (key == "oplus_customize_gesture_double_touch_off") {
                snapshot.double_touch_off = trim(value);
            } else if (key == "oplus_screen_off_gesture_state") {
                snapshot.screen_off_gesture_state = trim(value);
            }
        }
        if (end == std::string_view::npos) {
            break;
        }
        listing.remove_prefix(end + 1);
    }
    return snapshot;
}

std::optional<Dt2wSettingsSnapshot> read_dt2w_settings() {
    const auto listing = read_settings_listing();
    return listing ? parse_dt2w_settings(*listing) : std::nullopt;
}

bool write_dt2w_sysfs(const std::string& path, bool enable) {
    if (path.empty()) {
        return false;
    }
    return write_file(path, enable ? "1\n" : "0\n");
}

}  // namespace oplus::touch

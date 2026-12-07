#pragma once

#include <optional>
#include <string>
#include <string_view>

namespace oplus::touch {

struct Dt2wSettingsSnapshot {
    std::optional<bool> modern;
    std::optional<bool> legacy;
    std::optional<bool> gestures_disabled;
    // These keys are observed for port diagnostics, never interpreted as DT2W.
    std::optional<std::string> double_touch_off;
    std::optional<std::string> screen_off_gesture_state;
};

// Missing keys remain unset. Malformed values and command errors reject the
// snapshot, preserving the last known state rather than silently disabling it.
bool parse_dt2w_setting(std::string_view text, std::optional<bool>* value);
std::optional<Dt2wSettingsSnapshot> parse_dt2w_settings(std::string_view listing);
std::optional<bool> resolve_dt2w_setting(const Dt2wSettingsSnapshot& snapshot);
std::optional<Dt2wSettingsSnapshot> read_dt2w_settings();

// Existing nodes only: never create a missing kernel interface.
bool write_dt2w_sysfs(const std::string& path, bool enable);

}  // namespace oplus::touch

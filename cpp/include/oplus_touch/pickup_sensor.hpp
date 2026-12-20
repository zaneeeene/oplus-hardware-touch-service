#pragma once

#include "oplus_touch/config.hpp"
#include "oplus_touch/screen_state.hpp"

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <utility>
#include <vector>

namespace oplus::touch::detail {

constexpr int32_t kXiaomiPickupType = 33171036;
constexpr int32_t kAndroidPickupType = 25;
constexpr int32_t kOneShotReportingMode = 2;

struct SensorDescriptor {
    const void* sensor = nullptr;
    std::string name;
    std::string string_type;
    int32_t handle = 0;
    int32_t type_code = 0;
    bool wakeup = false;
    int32_t reporting_mode = 0;
};

struct PickupMatch {
    int rank = 0;
    bool prefer_wakeup = false;
    const char* source = "";
};

struct PickupActivationState {
    bool enabled = false;
    std::optional<std::pair<bool, uint64_t>> last_failure;

    bool transition_due(bool should_enable, uint64_t now) const;
    void complete_transition(bool should_enable, int32_t result, uint64_t now);
};

enum class PickupAction { None, Wake, Sleep };

struct PickupSequenceState {
    bool saw_pickup = false;

    void reset() { saw_pickup = false; }
    PickupAction observe(const SensorDescriptor& sensor, float value,
                         ScreenState screen);
};

std::optional<PickupMatch> pickup_sensor_match(const SensorDescriptor& sensor,
                                              const RaiseToWakeConfig& config);
std::optional<size_t> select_pickup_sensor_index(
    const std::vector<SensorDescriptor>& sensors, const RaiseToWakeConfig& config);
bool pickup_event_matches(const SensorDescriptor& sensor, int32_t type,
                          int32_t handle);
bool pickup_uses_inverted_values(const SensorDescriptor& sensor);
bool pickup_value_is_trigger(const SensorDescriptor& sensor, float value);
bool pickup_value_is_put_down(const SensorDescriptor& sensor, float value);
bool pickup_sensor_is_one_shot(const SensorDescriptor& sensor);
bool pickup_supports_put_down(const SensorDescriptor& sensor);
bool pickup_should_monitor(const SensorDescriptor& sensor, ScreenState screen);
PickupAction pickup_action_for_state(const SensorDescriptor& sensor, float value,
                                     ScreenState screen);

}  // namespace oplus::touch::detail

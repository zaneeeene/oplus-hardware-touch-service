#include "oplus_touch/dt2w_settings.hpp"

#include "oplus_touch/common.hpp"

#include <array>
#include <cerrno>
#include <chrono>
#include <csignal>
#include <fcntl.h>
#include <poll.h>
#include <sys/wait.h>
#include <unistd.h>

namespace oplus::touch {
namespace {

std::optional<std::string> read_settings_listing() {
    int pipe_fds[2];
    if (pipe2(pipe_fds, O_CLOEXEC | O_NONBLOCK) != 0) {
        return std::nullopt;
    }
    const pid_t child = fork();
    if (child < 0) {
        close(pipe_fds[0]);
        close(pipe_fds[1]);
        return std::nullopt;
    }
    if (child == 0) {
        // Only the reader is nonblocking. Settings must be able to emit a
        // listing larger than the pipe capacity without losing any keys.
        const int pipe_flags = fcntl(pipe_fds[1], F_GETFL);
        if (pipe_flags < 0 || fcntl(pipe_fds[1], F_SETFL, pipe_flags & ~O_NONBLOCK) < 0) {
            _exit(127);
        }
        const int null_fd = open("/dev/null", O_RDWR | O_CLOEXEC);
        if (null_fd < 0 || dup2(null_fd, STDIN_FILENO) < 0 ||
            dup2(null_fd, STDERR_FILENO) < 0 ||
            dup2(pipe_fds[1], STDOUT_FILENO) < 0) {
            _exit(127);
        }
        if (null_fd > STDERR_FILENO) {
            close(null_fd);
        }
        close(pipe_fds[0]);
        close(pipe_fds[1]);
        execl("/system/bin/settings", "settings", "--user", "current", "list",
              "secure", static_cast<char*>(nullptr));
        _exit(127);
    }

    close(pipe_fds[1]);
    const auto deadline = std::chrono::steady_clock::now() +
                          std::chrono::milliseconds(1500);
    std::string output;
    int status = 0;
    bool finished = false;
    bool failed = false;
    for (;;) {
        char buffer[4096];
        ssize_t count;
        while ((count = read(pipe_fds[0], buffer, sizeof(buffer))) > 0) {
            output.append(buffer, static_cast<size_t>(count));
            if (output.size() > 256 * 1024) {
                failed = true;
                break;
            }
        }
        if (count < 0 && errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) {
            failed = true;
        }
        const pid_t waited = waitpid(child, &status, WNOHANG);
        if (waited == child) {
            finished = true;
            // A final read captures output written between read and waitpid.
            while ((count = read(pipe_fds[0], buffer, sizeof(buffer))) > 0) {
                output.append(buffer, static_cast<size_t>(count));
                if (output.size() > 256 * 1024) {
                    failed = true;
                    break;
                }
            }
            failed = failed || output.size() > 256 * 1024;
            break;
        }
        if ((waited < 0 && errno != EINTR) || failed ||
            std::chrono::steady_clock::now() >= deadline) {
            break;
        }
        pollfd fd{pipe_fds[0], POLLIN, 0};
        (void)poll(&fd, 1, 25);
        if ((fd.revents & POLLHUP) != 0) {
            const timespec pause{0, 25000000};
            (void)nanosleep(&pause, nullptr);
        }
    }
    close(pipe_fds[0]);
    if (!finished) {
        (void)kill(child, SIGKILL);
        while (waitpid(child, &status, 0) < 0 && errno == EINTR) {
        }
        return std::nullopt;
    }
    if (failed || !WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        return std::nullopt;
    }
    return output;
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

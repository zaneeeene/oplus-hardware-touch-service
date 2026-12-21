cmake_minimum_required(VERSION 3.24)

project(oplus_hardware_touch_service_cpp
    VERSION 1.0.0
    DESCRIPTION "C++20 OPlus touch HAL for topaz/SM6225"
    LANGUAGES CXX)

# Deprecated no-op: the FTS/backlight gesture behavior is always enabled.
option(OPLUS_TOUCH_BACKLIGHT
    "Deprecated compatibility option; backlight gesture features are always enabled" OFF)
option(OPLUS_TOUCH_BUILD_TESTS
    "Build host-side logic tests" ON)
option(OPLUS_TOUCH_ANDROID
    "Cross-compile for Android/bionic" OFF)

if(DEFINED ANDROID_API_LEVEL)
    set(OPLUS_TOUCH_ANDROID_API "${ANDROID_API_LEVEL}")
else()
    set(OPLUS_TOUCH_ANDROID_API "30")
endif()

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

if(NOT OPLUS_TOUCH_ANDROID)
    find_package(Threads REQUIRED)
endif()

set(OPLUS_TOUCH_CORE_SOURCES
    src/aod.cpp
    src/aod_defaults.cpp
    src/common.cpp
    src/config.cpp
    src/doze.cpp
    src/dt2w_settings.cpp
    src/evdev.cpp
    src/gesture.cpp
    src/hal.cpp
    src/panel_feature.cpp
    src/procfs.cpp
    src/raise_to_wake.cpp
    src/screen_state.cpp
    src/sysfs.cpp
    src/uinput.cpp
    src/wake.cpp
    src/xiaomi_touch.cpp)

add_library(oplus_touch_core STATIC ${OPLUS_TOUCH_CORE_SOURCES})
target_include_directories(oplus_touch_core PUBLIC include)
target_link_libraries(oplus_touch_core PUBLIC ${CMAKE_DL_LIBS})
if(NOT OPLUS_TOUCH_ANDROID)
    target_link_libraries(oplus_touch_core PUBLIC Threads::Threads)
endif()
target_compile_options(oplus_touch_core PRIVATE
    -Wall
    -Wextra
    -Wpedantic)

if(OPLUS_TOUCH_ANDROID)
    target_link_libraries(oplus_touch_core PUBLIC log)
    target_compile_options(oplus_touch_core PUBLIC
        --target=aarch64-linux-android${OPLUS_TOUCH_ANDROID_API}
        -fPIE)

    # Link the NDK's static libc++ runtime explicitly. This keeps the vendor
    # binary independent of libc++_shared.so and works with host clang drivers
    # (including Termux clang) that otherwise default to -lc++_shared.
    set(_android_lib_dir
        "${CMAKE_SYSROOT}/usr/lib/aarch64-linux-android")
    file(GLOB _unwind_candidates
        "${CMAKE_SYSROOT}/../lib/clang/*/lib/linux/aarch64/libunwind.a")
    list(GET _unwind_candidates 0 _android_libunwind)
    if(NOT EXISTS "${_android_lib_dir}/libc++_static.a" OR
       NOT EXISTS "${_android_lib_dir}/libc++abi.a" OR
       NOT _android_libunwind OR NOT EXISTS "${_android_libunwind}")
        message(FATAL_ERROR "Android NDK static libc++ runtime not found")
    endif()
    get_filename_component(_android_clang_lib_dir "${_android_libunwind}" DIRECTORY)
    target_link_directories(oplus_touch_core PUBLIC "${_android_clang_lib_dir}")
    target_link_options(oplus_touch_core PUBLIC
        --target=aarch64-linux-android${OPLUS_TOUCH_ANDROID_API}
        -fPIE
        -pie
        -nostdlib++
        -Wl,-z,max-page-size=65536)
    target_link_libraries(oplus_touch_core PUBLIC
        "$<LINK_GROUP:RESCAN,${_android_lib_dir}/libc++_static.a,${_android_lib_dir}/libc++abi.a,${_android_libunwind}>")
endif()

add_executable(oplus_hardware_touch_service src/main.cpp)
set_target_properties(oplus_hardware_touch_service PROPERTIES
    OUTPUT_NAME "vendor.oplus.hardware.touch-V2-service"
    RUNTIME_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/bin")
target_link_libraries(oplus_hardware_touch_service PRIVATE oplus_touch_core)

if(OPLUS_TOUCH_BUILD_TESTS AND NOT OPLUS_TOUCH_ANDROID)
    enable_testing()
    add_executable(oplus_touch_cpp_tests tests/test_logic.cpp)
    target_link_libraries(oplus_touch_cpp_tests PRIVATE oplus_touch_core)
    add_test(NAME oplus_touch_cpp_logic COMMAND oplus_touch_cpp_tests)
    add_executable(oplus_touch_dt2w_tests tests/test_dt2w.cpp)
    target_link_libraries(oplus_touch_dt2w_tests PRIVATE oplus_touch_core)
    add_test(NAME oplus_touch_dt2w_settings COMMAND oplus_touch_dt2w_tests)
endif()

install(TARGETS oplus_hardware_touch_service
    RUNTIME DESTINATION bin)

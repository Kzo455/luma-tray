cmake_minimum_required(VERSION 3.24)
project(LumaTray VERSION 1.0.0 LANGUAGES CXX RC)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

add_library(luma_core STATIC
    src/audio/audio_controller.cpp
    src/core/config.cpp
    src/core/elevation.cpp
    src/core/sync_engine.cpp
    src/display/display_topology.cpp
    src/display/wmi_backend.cpp
    src/display/ddcci_backend.cpp
    src/display/hdr_backend.cpp
    src/display/monitor_manager.cpp
    src/input/hid_listener.cpp
    src/input/mouse_chord.cpp
    src/input/power_listener.cpp
)

target_include_directories(luma_core PUBLIC
    ${CMAKE_CURRENT_SOURCE_DIR}/src
)

target_compile_definitions(luma_core PUBLIC
    UNICODE
    _UNICODE
    NOMINMAX
    WIN32_LEAN_AND_MEAN
    _WIN32_WINNT=0x0A00
)

target_compile_options(luma_core PRIVATE
    -Wall
    -Wextra
    -Wpedantic
    $<$<CONFIG:Release,MinSizeRel>:-Os -ffunction-sections -fdata-sections>
)

target_link_libraries(luma_core PUBLIC
    ole32
    oleaut32
    wbemuuid
    dxva2
    hid
    user32
    gdi32
    advapi32
    shell32
)

set_source_files_properties(resources/app.rc PROPERTIES
    OBJECT_DEPENDS "${CMAKE_CURRENT_SOURCE_DIR}/resources/app.manifest;${CMAKE_CURRENT_SOURCE_DIR}/resources/icon_dark.ico;${CMAKE_CURRENT_SOURCE_DIR}/resources/icon_light.ico;${CMAKE_CURRENT_SOURCE_DIR}/resources/resource.h"
)

add_executable(luma-tray WIN32
    src/main.cpp
    src/ui/tray_icon.cpp
    src/ui/flyout_window.cpp
    src/ui/osd_window.cpp
    src/ui/startup.cpp
    resources/app.rc
)

target_include_directories(luma-tray PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src
    ${CMAKE_CURRENT_SOURCE_DIR}/resources
)

target_compile_options(luma-tray PRIVATE
    -Wall
    -Wextra
    -Wpedantic
    -municode
    $<$<CONFIG:Release,MinSizeRel>:-Os -ffunction-sections -fdata-sections>
)

target_link_options(luma-tray PRIVATE
    -municode
    -static
    $<$<CONFIG:Release,MinSizeRel>:-Wl,--gc-sections -s>
)

target_link_libraries(luma-tray PRIVATE
    luma_core
    d2d1
    dwrite
    dwmapi
    taskschd
    shell32
    user32
    gdi32
    advapi32
)

enable_testing()

add_executable(luma_tests
    tests/test_main.cpp
    src/ui/flyout_window.cpp
    src/ui/osd_window.cpp
    src/ui/startup.cpp
    src/ui/tray_icon.cpp
)

target_include_directories(luma_tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/resources
)

target_link_libraries(luma_tests PRIVATE
    luma_core
    d2d1
    dwrite
    dwmapi
    taskschd
)

target_link_options(luma_tests PRIVATE
    -static
)

add_test(NAME LumaTrayUnitTests COMMAND luma_tests)

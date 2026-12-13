cmake_minimum_required(VERSION 3.24)
project(ZDesk LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

find_package(Qt6 6.5 REQUIRED COMPONENTS Widgets QuickWidgets QuickControls2)
find_package(PkgConfig REQUIRED)
pkg_check_modules(GST REQUIRED IMPORTED_TARGET
    gstreamer-1.0>=1.22 gstreamer-app-1.0>=1.22 gstreamer-video-1.0>=1.22)

set(ZDESK_CORE_LIBRARY "" CACHE FILEPATH "Path to the compiled Rust client library")
set(ZDESK_CORE_IMPLIB "" CACHE FILEPATH "Path to the Rust import library on Windows")
if(NOT EXISTS "${ZDESK_CORE_LIBRARY}")
    message(FATAL_ERROR "Set ZDESK_CORE_LIBRARY to the compiled zdesk-client library")
endif()
add_library(zdesk_core SHARED IMPORTED)
set_target_properties(zdesk_core PROPERTIES IMPORTED_LOCATION "${ZDESK_CORE_LIBRARY}")
if(WIN32)
    if(NOT EXISTS "${ZDESK_CORE_IMPLIB}")
        message(FATAL_ERROR "Set ZDESK_CORE_IMPLIB to the Rust DLL import library")
    endif()
    set_target_properties(zdesk_core PROPERTIES IMPORTED_IMPLIB "${ZDESK_CORE_IMPLIB}")
elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    set_target_properties(zdesk_core PROPERTIES IMPORTED_NO_SONAME TRUE)
endif()

qt_add_executable(zdesk-desktop WIN32
    src/audio_playback.cpp src/audio_playback.hpp
    src/connection_report.cpp src/connection_report.hpp
    src/main.cpp
    src/session_window.cpp src/session_window.hpp
    src/video_surface.cpp src/video_surface.hpp
    src/workspace.cpp src/workspace.hpp
    src/workspace_transfer.cpp src/workspace_transfer.hpp
)
qt_add_resources(zdesk-desktop "application_qml" PREFIX "/" FILES qml/Connect.qml)
set(ZDESK_ASSETS "${CMAKE_CURRENT_SOURCE_DIR}/../../assets/brand/drawable-nodpi")
qt_add_resources(zdesk-desktop "brand" PREFIX "/brand" BASE "${ZDESK_ASSETS}"
    FILES "${ZDESK_ASSETS}/zdesk_icon.png")
target_compile_definitions(zdesk-desktop PRIVATE QT_NO_KEYWORDS)
target_link_libraries(zdesk-desktop PRIVATE Qt6::Widgets Qt6::QuickWidgets Qt6::QuickControls2 PkgConfig::GST zdesk_core)
if(WIN32)
    add_custom_command(TARGET zdesk-desktop POST_BUILD
        COMMAND ${CMAKE_COMMAND} -E copy_if_different
            "${ZDESK_CORE_LIBRARY}" "$<TARGET_FILE_DIR:zdesk-desktop>")
elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    include(GNUInstallDirs)
    set_target_properties(zdesk-desktop PROPERTIES
        INSTALL_RPATH "$ORIGIN/../${CMAKE_INSTALL_LIBDIR}/zdesk")
    install(TARGETS zdesk-desktop RUNTIME DESTINATION "${CMAKE_INSTALL_BINDIR}")
    install(FILES "${ZDESK_CORE_LIBRARY}" DESTINATION "${CMAKE_INSTALL_LIBDIR}/zdesk")
    install(FILES "${ZDESK_ASSETS}/zdesk_icon.png"
        DESTINATION "${CMAKE_INSTALL_DATADIR}/icons/hicolor/scalable/apps"
        RENAME com.zerobits.zdesk.png)
    add_subdirectory(dashboard)
endif()

cmake_minimum_required(VERSION 3.16)
project(fcitx5-voxflow VERSION 0.1.12 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(Fcitx5Core REQUIRED)
find_package(Fcitx5Utils REQUIRED)

add_library(voxflow-fcitx5 SHARED
    src/voxflow_engine.cpp
)

set_target_properties(voxflow-fcitx5 PROPERTIES
    PREFIX "lib"
    OUTPUT_NAME "voxflow-fcitx5"
    LIBRARY_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}"
    CXX_VISIBILITY_PRESET hidden
    VISIBILITY_INLINES_HIDDEN ON
)

target_include_directories(voxflow-fcitx5 PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/src"
    "${CMAKE_CURRENT_SOURCE_DIR}/../../../include"
)

target_compile_options(voxflow-fcitx5 PRIVATE
    -Wall
    -Wextra
    -Werror
)

target_link_libraries(voxflow-fcitx5 PRIVATE
    Fcitx5::Core
    Fcitx5::Utils
)

configure_file(
    "${CMAKE_CURRENT_SOURCE_DIR}/voxflow.conf"
    "${CMAKE_BINARY_DIR}/voxflow.conf"
    COPYONLY
)
configure_file(
    "${CMAKE_CURRENT_SOURCE_DIR}/voxflow-addon.conf"
    "${CMAKE_BINARY_DIR}/voxflow-addon.conf"
    COPYONLY
)

include(GNUInstallDirs)
install(TARGETS voxflow-fcitx5
    LIBRARY DESTINATION "${CMAKE_INSTALL_LIBDIR}/fcitx5"
)
install(FILES "${CMAKE_CURRENT_SOURCE_DIR}/voxflow-addon.conf"
    DESTINATION "${CMAKE_INSTALL_DATADIR}/fcitx5/addon"
    RENAME "voxflow.conf"
)
install(FILES "${CMAKE_CURRENT_SOURCE_DIR}/voxflow.conf"
    DESTINATION "${CMAKE_INSTALL_DATADIR}/fcitx5/inputmethod"
)

cmake_minimum_required(VERSION 3.16)
project(ibus-voxflow VERSION 0.1.11 LANGUAGES C)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS ON)

find_package(PkgConfig REQUIRED)
pkg_check_modules(IBUS REQUIRED IMPORTED_TARGET ibus-1.0 glib-2.0 gobject-2.0 gio-2.0)

include(GNUInstallDirs)
if(NOT DEFINED IBUS_LIBEXECDIR)
    set(IBUS_LIBEXECDIR "${CMAKE_INSTALL_FULL_LIBEXECDIR}")
endif()

add_executable(ibus-engine-voxflow
    src/ibus_voxflow_engine.c
)

set_target_properties(ibus-engine-voxflow PROPERTIES
    RUNTIME_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}"
)

target_include_directories(ibus-engine-voxflow PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/../../../include"
)

target_compile_definitions(ibus-engine-voxflow PRIVATE
    VOXFLOW_IBUS_EXEC_PATH="${IBUS_LIBEXECDIR}/ibus-engine-voxflow --ibus"
    VOXFLOW_VERSION="${PROJECT_VERSION}"
)

target_compile_options(ibus-engine-voxflow PRIVATE
    -Wall
    -Wextra
    -Werror
)

target_link_libraries(ibus-engine-voxflow PRIVATE
    PkgConfig::IBUS
)

configure_file(
    "${CMAKE_CURRENT_SOURCE_DIR}/voxflow.xml.in"
    "${CMAKE_BINARY_DIR}/voxflow.xml"
    @ONLY
)

install(TARGETS ibus-engine-voxflow
    RUNTIME DESTINATION "${CMAKE_INSTALL_LIBEXECDIR}"
)
install(FILES "${CMAKE_BINARY_DIR}/voxflow.xml"
    DESTINATION "${CMAKE_INSTALL_DATADIR}/ibus/component"
)

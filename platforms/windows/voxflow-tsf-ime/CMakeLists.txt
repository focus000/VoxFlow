cmake_minimum_required(VERSION 3.16)
project(voxflow_tsf_ime LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

add_library(voxflow_tsf SHARED
    src/tsf_dll.cpp
    src/ipc_client.cpp
    src/text_service.cpp
    src/composition.cpp
    src/edit_sink.cpp
    voxflow_tsf.def
)

target_include_directories(voxflow_tsf PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/src")

target_compile_definitions(voxflow_tsf PRIVATE
    UNICODE
    _UNICODE
    WIN32_LEAN_AND_MEAN
    NOMINMAX
    _WIN32_WINNT=0x0A00
)

if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(voxflow_tsf PRIVATE
        -Os
        -Wall
        -Wextra
        -Werror
        -fno-exceptions
        -fno-rtti
        -ffunction-sections
        -fdata-sections
        -fvisibility=hidden
    )
    target_link_options(voxflow_tsf PRIVATE
        -static
        -static-libgcc
        -static-libstdc++
        -Wl,--gc-sections
        -Wl,--strip-all
        -Wl,--enable-stdcall-fixup
    )
endif()

target_link_libraries(voxflow_tsf PRIVATE
    ole32
    oleaut32
    uuid
    advapi32
    user32
    kernel32
)

set_target_properties(voxflow_tsf PROPERTIES
    PREFIX ""
    OUTPUT_NAME "voxflow_tsf"
    SUFFIX ".dll"
)

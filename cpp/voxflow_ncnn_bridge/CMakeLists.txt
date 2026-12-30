cmake_minimum_required(VERSION 3.16)
project(voxflow_ncnn_bridge LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)

if(NOT DEFINED VOXFLOW_ROOT_DIR)
    get_filename_component(VOXFLOW_ROOT_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../.." ABSOLUTE)
endif()

set(KNF_ROOT_DIR "${VOXFLOW_ROOT_DIR}/third_party/kaldi-native-fbank-src")

set(BRIDGE_SOURCES
    "${CMAKE_CURRENT_SOURCE_DIR}/src/error_state.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/src/fbank_rfft.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/src/hw_probe.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/src/vad_runner.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/src/asr_runner.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/src/qwen35_layers.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/src/qwen3_asr_runner.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/src/slm_runner.cpp"
    "${KNF_ROOT_DIR}/kaldi-native-fbank/csrc/feature-fbank.cc"
    "${KNF_ROOT_DIR}/kaldi-native-fbank/csrc/feature-functions.cc"
    "${KNF_ROOT_DIR}/kaldi-native-fbank/csrc/feature-mfcc.cc"
    "${KNF_ROOT_DIR}/kaldi-native-fbank/csrc/feature-raw-audio-samples.cc"
    "${KNF_ROOT_DIR}/kaldi-native-fbank/csrc/feature-window.cc"
    "${KNF_ROOT_DIR}/kaldi-native-fbank/csrc/kaldi-math.cc"
    "${KNF_ROOT_DIR}/kaldi-native-fbank/csrc/mel-computations.cc"
    "${KNF_ROOT_DIR}/kaldi-native-fbank/csrc/online-feature.cc"
    "${KNF_ROOT_DIR}/kaldi-native-fbank/csrc/whisper-feature.cc"
)

add_library(voxflow_ncnn_bridge STATIC ${BRIDGE_SOURCES})

if(NOT DEFINED NCNN_INCLUDE_DIR)
    message(FATAL_ERROR "NCNN_INCLUDE_DIR must be provided to voxflow_ncnn_bridge")
endif()

target_include_directories(voxflow_ncnn_bridge
    PUBLIC
        "${CMAKE_CURRENT_SOURCE_DIR}/include"
    PRIVATE
        "${CMAKE_CURRENT_SOURCE_DIR}/src"
        "${KNF_ROOT_DIR}"
        "${NCNN_INCLUDE_DIR}"
)

if(DEFINED NCNN_EXTRA_INCLUDE_DIR AND NOT "${NCNN_EXTRA_INCLUDE_DIR}" STREQUAL "")
    target_include_directories(voxflow_ncnn_bridge PRIVATE "${NCNN_EXTRA_INCLUDE_DIR}")
endif()

if(WIN32)
    target_compile_definitions(voxflow_ncnn_bridge PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
endif()

if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(voxflow_ncnn_bridge PRIVATE -O3 -Wall -Wextra -Wno-unused-parameter)
endif()

if(NOT APPLE)
    find_package(OpenMP QUIET)
    if(OpenMP_CXX_FOUND)
        target_link_libraries(voxflow_ncnn_bridge PRIVATE OpenMP::OpenMP_CXX)
    endif()
else()
    target_compile_options(voxflow_ncnn_bridge PRIVATE -Wno-unknown-pragmas)
endif()

set_target_properties(voxflow_ncnn_bridge PROPERTIES
    ARCHIVE_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/lib"
    OUTPUT_NAME "voxflow_ncnn_bridge"
)

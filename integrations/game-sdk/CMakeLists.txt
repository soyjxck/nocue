# SPDX-License-Identifier: GPL-3.0-or-later
cmake_minimum_required(VERSION 3.20)
project(nocue_game_sdk LANGUAGES CXX)
if(NOT WIN32)
    message(FATAL_ERROR "The noCUE game adapter needs Windows and Winsock 2.")
endif()

add_library(nocue_game_sdk STATIC src/lighting.cpp src/openrgb.cpp)
target_compile_features(nocue_game_sdk PUBLIC cxx_std_17)
target_include_directories(nocue_game_sdk PUBLIC include)
target_link_libraries(nocue_game_sdk PRIVATE ws2_32)

set(NOCUE_ICUE_INCLUDE_DIR "" CACHE PATH "Optional directory of the game's iCUE SDK headers")
if(NOCUE_ICUE_INCLUDE_DIR)
    target_compile_definitions(nocue_game_sdk PUBLIC NOCUE_USE_ICUE_TYPES=1)
    target_include_directories(nocue_game_sdk SYSTEM PUBLIC "${NOCUE_ICUE_INCLUDE_DIR}")
endif()

if(CMAKE_SOURCE_DIR STREQUAL CMAKE_CURRENT_SOURCE_DIR)
    add_executable(health_bar examples/health_bar.cpp)
    target_link_libraries(health_bar PRIVATE nocue_game_sdk)

    enable_testing()
    add_executable(simulated_server tests/simulated_server.cpp)
    target_link_libraries(simulated_server PRIVATE nocue_game_sdk ws2_32)
    add_test(NAME simulated_server COMMAND simulated_server)
    set_tests_properties(simulated_server PROPERTIES TIMEOUT 20)
endif()

cmake_minimum_required(VERSION 3.21)

project(IGMMDisabler VERSION 1.0.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(${PROJECT_NAME} SHARED src/main.cpp)

option(IGMM_RE_LOGGER "Build the runtime RE stack-logger extension" OFF)
if(IGMM_RE_LOGGER)
    target_sources(${PROJECT_NAME} PRIVATE src/Relogger.cpp)
    target_compile_definitions(${PROJECT_NAME} PRIVATE IGMM_RE_LOGGER=1)
endif()

target_link_libraries(${PROJECT_NAME} PRIVATE kernel32)

if(MSVC)
    target_compile_options(${PROJECT_NAME} PRIVATE
        /MP /W0 /WX /permissive-
        /Zc:preprocessor /Zc:__cplusplus /Zc:strictStrings /Zc:threadSafeInit
        /wd4200
    )
endif()

set_property(TARGET ${PROJECT_NAME} PROPERTY
    MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")

# Optional dev convenience: copy the built DLL into the game directory after
# build, but only when it exists. Skipped on machines without the game so the
# distributed source builds cleanly anywhere.
set(GAME_BIN "C:/Program Files (x86)/Steam/steamapps/common/Baldurs Gate 3/bin" CACHE PATH
    "BG3 bin directory to auto-install the built DLL into")
if(EXISTS "${GAME_BIN}")
    add_custom_command(TARGET ${PROJECT_NAME} POST_BUILD
        COMMAND ${CMAKE_COMMAND} -E copy_if_different
            "$<TARGET_FILE:${PROJECT_NAME}>"
            "${GAME_BIN}/NativeMods/${PROJECT_NAME}.dll"
        COMMAND ${CMAKE_COMMAND} -E copy_if_different
            "$<TARGET_FILE:${PROJECT_NAME}>"
            "${GAME_BIN}/${PROJECT_NAME}.asi"
    )
endif()
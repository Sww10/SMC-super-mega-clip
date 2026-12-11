cmake_minimum_required(VERSION 3.20)
project(smc_audio_sources LANGUAGES CXX)

# Static CRT: friends without the VC++ redistributable must still load the DLL.
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded")
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

# Must match the OBS version bundled in _engine/obs (see README_FRIENDS: 33.x).
#   -DOBS_SOURCE_DIR=C:/src/obs-studio      (git checkout of the SAME tag as your bundled OBS)
#   -DOBS_LIB=C:/src/obs-lib/obs.lib        (made by make_obs_lib.bat from your obs.dll)
set(OBS_SOURCE_DIR "" CACHE PATH "obs-studio source tree (same version as bundled OBS)")
set(OBS_LIB "" CACHE FILEPATH "obs.lib import library generated from obs.dll")

if(NOT OBS_SOURCE_DIR OR NOT OBS_LIB)
  message(FATAL_ERROR "Set OBS_SOURCE_DIR and OBS_LIB (see README.md)")
endif()

add_library(smc-audio-sources MODULE smc-audio-sources.cpp)
target_include_directories(smc-audio-sources PRIVATE
  "${OBS_SOURCE_DIR}/libobs"
  "${CMAKE_CURRENT_SOURCE_DIR}/stub")   # empty obsconfig.h if your libobs checkout needs it
target_compile_definitions(smc-audio-sources PRIVATE UNICODE _UNICODE WIN32_LEAN_AND_MEAN)
target_link_libraries(smc-audio-sources PRIVATE
  "${OBS_LIB}" mmdevapi ole32 avrt winmm runtimeobject)
set_target_properties(smc-audio-sources PROPERTIES PREFIX "")
if(MSVC)
  target_compile_options(smc-audio-sources PRIVATE /W3 /permissive- /utf-8)
endif()

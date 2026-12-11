cmake_minimum_required(VERSION 3.20)
project(smc_audio LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_executable(smc_audio_probe smc_audio_probe.cpp)
target_compile_definitions(smc_audio_probe PRIVATE UNICODE _UNICODE WIN32_LEAN_AND_MEAN)
target_link_libraries(smc_audio_probe PRIVATE mmdevapi ole32 oleaut32 runtimeobject)
if(MSVC)
  target_compile_options(smc_audio_probe PRIVATE /W4 /permissive-)
endif()

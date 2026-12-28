# Android CMake toolchain for the Rust `cmake` crate (CMAKE_TOOLCHAIN_FILE_aarch64_linux_android
# in .cargo/config.toml). CMake reads no environment variable for the build program and the NDK
# toolchain defaults ANDROID_ABI to armeabi-v7a, so both are pinned here for aarch64-linux-android.
# LANGAME_ANDROID_NDK and LANGAME_NINJA come from the environment (scripts/lunet-cargo.ps1 sets them).
foreach(variable IN ITEMS LANGAME_ANDROID_NDK LANGAME_NINJA)
  if(NOT DEFINED ENV{${variable}} OR "$ENV{${variable}}" STREQUAL "")
    message(FATAL_ERROR "${variable} is not set; run cargo for Android through scripts/lunet-cargo.ps1 or set it to the NDK / ninja.exe path")
  endif()
endforeach()
set(_langame_ndk_toolchain "$ENV{LANGAME_ANDROID_NDK}/build/cmake/android.toolchain.cmake")
if(NOT EXISTS "${_langame_ndk_toolchain}")
  message(FATAL_ERROR "LANGAME_ANDROID_NDK has no build/cmake/android.toolchain.cmake: $ENV{LANGAME_ANDROID_NDK}")
endif()
if(NOT EXISTS "$ENV{LANGAME_NINJA}")
  message(FATAL_ERROR "LANGAME_NINJA does not exist: $ENV{LANGAME_NINJA}")
endif()
set(ANDROID_ABI "arm64-v8a" CACHE STRING "" FORCE)
set(ANDROID_PLATFORM "android-29" CACHE STRING "" FORCE)
set(CMAKE_MAKE_PROGRAM "$ENV{LANGAME_NINJA}" CACHE FILEPATH "" FORCE)
include("${_langame_ndk_toolchain}")
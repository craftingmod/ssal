cmake_minimum_required(VERSION 3.22.1)
project(ssal_presenter LANGUAGES CXX)

add_library(ssal_presenter SHARED
    presenter_jni.cpp
    microphone_jni.cpp
    camera_jni.cpp
)

target_compile_features(ssal_presenter PRIVATE cxx_std_17)
target_compile_options(ssal_presenter PRIVATE -Wall -Wextra -Werror)

find_library(android-lib android REQUIRED)
find_library(egl-lib EGL REQUIRED)
find_library(gles3-lib GLESv3 REQUIRED)
find_library(log-lib log REQUIRED)
find_library(aaudio-lib aaudio REQUIRED)

target_link_libraries(ssal_presenter
    ${android-lib}
    ${egl-lib}
    ${gles3-lib}
    ${log-lib}
    ${aaudio-lib}
    dl
)

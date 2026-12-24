cmake_minimum_required(VERSION 3.25)
project(stophium LANGUAGES CXX)

set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_EXPORT_COMPILE_COMMANDS ON)
option(STOPHIUM_SANITIZE "Enable AddressSanitizer and UndefinedBehaviorSanitizer" OFF)

add_executable(stophium src/main.cc)
target_compile_features(stophium PRIVATE cxx_std_20)
target_compile_options(stophium PRIVATE
  -Wall -Wextra -Wpedantic -Werror -Wconversion -Wsign-conversion
  -Wshadow -Wformat=2 -Wundef -Wnull-dereference
)
set(STOPHIUM_NATIVE "" CACHE FILEPATH "Patched ungoogled-chromium executable")
if(STOPHIUM_NATIVE)
  target_compile_definitions(stophium PRIVATE STOPHIUM_NATIVE STOPHIUM_BROWSER="${STOPHIUM_NATIVE}")
else()
  target_sources(stophium PRIVATE src/page.cc)
  target_include_directories(stophium SYSTEM PRIVATE "${CMAKE_SOURCE_DIR}/.tools/include")
  target_link_libraries(stophium PRIVATE "${CMAKE_SOURCE_DIR}/filter/target/release/libstophium_filter.so")
  target_compile_definitions(stophium PRIVATE STOPHIUM_BROWSER="${CMAKE_SOURCE_DIR}/.tools/browser/current/chrome")
endif()
if(STOPHIUM_SANITIZE)
  target_compile_options(stophium PRIVATE -fsanitize=address,undefined -fno-omit-frame-pointer -fno-sanitize-recover=all)
  target_link_options(stophium PRIVATE -fsanitize=address,undefined)
endif()

include(CTest)
if(BUILD_TESTING)
  find_package(Python3 REQUIRED COMPONENTS Interpreter)
  add_test(NAME browser COMMAND "${Python3_EXECUTABLE}" "${CMAKE_SOURCE_DIR}/tests/browser.py" $<TARGET_FILE:stophium>)
  set_tests_properties(browser PROPERTIES TIMEOUT 30)
endif()

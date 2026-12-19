# Builds the Cargo workspace as part of the CMake build (stack standard §1.1).
#
# Cargo runs on every build (it is incremental), with the pinned MSVC compiler and linker, into
# build/<preset>/cargo. It produces mix2do_bridge.lib, imported here as `mix2do_bridge`, and the Rust
# CLI, copied into bin/ as mix2do-cli.exe.

find_program(CARGO_EXECUTABLE cargo REQUIRED HINTS "$ENV{CARGO_HOME}/bin" "$ENV{USERPROFILE}/.cargo/bin")

file(READ "${PROJECT_SOURCE_DIR}/Cargo.toml" _cargo_manifest)
string(REGEX MATCH "\\[workspace\\.package\\][^[]*\nversion = \"([^\"]+)\"" _ "${_cargo_manifest}")
if(NOT CMAKE_MATCH_1 STREQUAL PROJECT_VERSION)
    message(FATAL_ERROR "Cargo.toml's workspace version (${CMAKE_MATCH_1}) must equal the project version (${PROJECT_VERSION}).")
endif()

if(NOT EXISTS "${PROJECT_SOURCE_DIR}/third_party/ffmpeg/ffmpeg.exe")
    message(FATAL_ERROR "ffmpeg is missing. Run tools\\build-ffmpeg.ps1 once.")
endif()

set(MIX2DO_CARGO_TARGET_DIR "${CMAKE_BINARY_DIR}/cargo")
if(CMAKE_BUILD_TYPE STREQUAL "Debug")
    set(MIX2DO_CARGO_PROFILE_FLAG "")
    set(_cargo_profile_dir debug)
else()
    set(MIX2DO_CARGO_PROFILE_FLAG "--release")
    set(_cargo_profile_dir release)
endif()

# Cargo and the C and C++ code it compiles (libFLAC and SQLite) use the same pinned toolchain as CMake. The
# variables override any machine-wide CARGO_TARGET_DIR.
set(MIX2DO_CARGO_ENV
    "CARGO_TARGET_DIR=${MIX2DO_CARGO_TARGET_DIR}"
    "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=${CMAKE_LINKER}"
    "CC=${CMAKE_C_COMPILER}"
    "CXX=${CMAKE_CXX_COMPILER}"
)
# Debug C++ uses the debug C runtime (/MDd), and the C++ compiled into the core (libFLAC and SQLite) must match it
# or the link fails on _ITERATOR_DEBUG_LEVEL. cc appends CFLAGS and CXXFLAGS after its own -MD, and
# Rust executables (the CLI, cargo test) link the debug runtime in place of msvcrt.lib.
if(CMAKE_BUILD_TYPE STREQUAL "Debug")
    list(APPEND MIX2DO_CARGO_ENV
        "CFLAGS=-MDd"
        "CXXFLAGS=-MDd"
        "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS=-Clink-arg=/NODEFAULTLIB:msvcrt.lib -Clink-arg=msvcrtd.lib"
    )
endif()
set(MIX2DO_CARGO ${CMAKE_COMMAND} -E env ${MIX2DO_CARGO_ENV} ${CARGO_EXECUTABLE})

set(_cargo_out "${MIX2DO_CARGO_TARGET_DIR}/${_cargo_profile_dir}")
set(MIX2DO_BRIDGE_LIB "${_cargo_out}/mix2do_bridge.lib")
set(MIX2DO_RUST_CLI "${CMAKE_RUNTIME_OUTPUT_DIRECTORY}/mix2do-cli.exe")

add_custom_target(cargo_build ALL
    COMMAND ${MIX2DO_CARGO} build --locked ${MIX2DO_CARGO_PROFILE_FLAG} -p mix2do_bridge -p mix2do-cli
    COMMAND ${CMAKE_COMMAND} -E make_directory "${CMAKE_RUNTIME_OUTPUT_DIRECTORY}"
    COMMAND ${CMAKE_COMMAND} -E copy_if_different "${_cargo_out}/mix2do-cli.exe" "${MIX2DO_RUST_CLI}"
    COMMAND ${CMAKE_COMMAND} -E copy_directory_if_different "${PROJECT_SOURCE_DIR}/third_party/ffmpeg" "${CMAKE_RUNTIME_OUTPUT_DIRECTORY}/ffmpeg"
    BYPRODUCTS "${MIX2DO_BRIDGE_LIB}" "${MIX2DO_RUST_CLI}"
    WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}"
    COMMENT "Building the Rust core with Cargo"
    USES_TERMINAL
    VERBATIM
)

add_library(mix2do_bridge STATIC IMPORTED GLOBAL)
set_target_properties(mix2do_bridge PROPERTIES IMPORTED_LOCATION "${MIX2DO_BRIDGE_LIB}")
add_dependencies(mix2do_bridge cargo_build)
# From `cargo rustc -p mix2do_bridge --crate-type staticlib -- --print native-static-libs`.
# Windows libraries the core's crates load through windows-sys and cpal are among them.
target_link_libraries(mix2do_bridge INTERFACE
    legacy_stdio_definitions kernel32 ntdll userenv ws2_32 dbghelp ole32 oleaut32 advapi32 bcrypt)
# Rust links the release C runtime; Debug C++ targets use the debug one in its place.
target_link_options(mix2do_bridge INTERFACE "$<$<CONFIG:Debug>:/NODEFAULTLIB:msvcrt.lib>")

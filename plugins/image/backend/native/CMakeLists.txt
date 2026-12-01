# Builds the vendored stable-diffusion.cpp (../vendor/stable-diffusion.cpp, see ../vendor/REVISION
# and PATCHES.md) with ggml for one graphics backend, statically, into one shared library: `ccsd`.
# Its only exports are the shim's `ccsd_*` functions (shim.c), a flat C layer over the public
# header (`include/stable-diffusion.h`) and ggml's device list. build.rs runs this once per backend
# (CCSD_BACKEND: metal on macOS; cuda and vulkan on Linux) and copies each result beside the
# executable; the backend opens the first that loads on the machine. Nothing is downloaded.
cmake_minimum_required(VERSION 3.16)
project(ccsd C CXX)

set(SD_ROOT ${CMAKE_CURRENT_SOURCE_DIR}/../vendor/stable-diffusion.cpp)
set(CCSD_BACKEND "metal" CACHE STRING "The graphics backend: metal, cuda or vulkan")

# Everything static, position independent, inside the one shared library.
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
set(BUILD_SHARED_LIBS           OFF CACHE BOOL "" FORCE)
set(SD_BUILD_SHARED_LIBS        OFF CACHE BOOL "" FORCE)
set(SD_BUILD_SHARED_GGML_LIB    OFF CACHE BOOL "" FORCE)
set(SD_BUILD_EXAMPLES           OFF CACHE BOOL "" FORCE)
set(SD_USE_SYSTEM_GGML          OFF CACHE BOOL "" FORCE)
set(SD_WEBP                     OFF CACHE BOOL "" FORCE)
set(SD_WEBM                     OFF CACHE BOOL "" FORCE)
set(SD_CUDA_CUTLASS_PATH        ""  CACHE PATH "" FORCE)
# Portable code: the library must run on every supported machine, not only the build machine.
set(GGML_NATIVE                 OFF CACHE BOOL "" FORCE)
set(GGML_OPENMP                 OFF CACHE BOOL "" FORCE)
set(GGML_CCACHE                 OFF CACHE BOOL "" FORCE)
set(GGML_BUILD_TESTS            OFF CACHE BOOL "" FORCE)
set(GGML_BUILD_EXAMPLES         OFF CACHE BOOL "" FORCE)
# The vendored tree has no git metadata; asked inside this repository, git would describe
# CortexCode instead. The commit is in ../vendor/REVISION.
set(GIT_EXE "GIT_EXE-NOTFOUND" CACHE FILEPATH "" FORCE)
find_program(CCSD_TRUE NAMES true)
if(CCSD_TRUE)
    set(GIT_EXE "${CCSD_TRUE}" CACHE FILEPATH "" FORCE)
endif()

if(CCSD_BACKEND STREQUAL "metal")
    set(SD_METAL                 ON CACHE BOOL "" FORCE)
    # Kernel sources are embedded and compiled for the running GPU at load time.
    set(GGML_METAL_EMBED_LIBRARY ON CACHE BOOL "" FORCE)
elseif(CCSD_BACKEND STREQUAL "cuda")
    set(SD_CUDA                  ON CACHE BOOL "" FORCE)
    set(GGML_CUDA_NCCL          OFF CACHE BOOL "" FORCE)
elseif(CCSD_BACKEND STREQUAL "vulkan")
    set(SD_VULKAN                ON CACHE BOOL "" FORCE)
else()
    message(FATAL_ERROR "CCSD_BACKEND must be metal, cuda or vulkan, not ${CCSD_BACKEND}")
endif()

add_subdirectory(${SD_ROOT} stable-diffusion)

add_library(ccsd SHARED shim.c)
target_link_libraries(ccsd PRIVATE stable-diffusion)
target_include_directories(ccsd PRIVATE ${SD_ROOT}/include ${SD_ROOT}/ggml/include)
target_compile_definitions(ccsd PRIVATE CCSD_BACKEND_NAME="${CCSD_BACKEND}")
set_target_properties(ccsd PROPERTIES
    LINKER_LANGUAGE CXX
    C_VISIBILITY_PRESET hidden)
if(APPLE)
    set_target_properties(ccsd PROPERTIES INSTALL_NAME_DIR "@rpath" BUILD_WITH_INSTALL_NAME_DIR ON)
else()
    # The CUDA runtime libraries are copied beside it (build.rs).
    set_target_properties(ccsd PROPERTIES BUILD_WITH_INSTALL_RPATH ON INSTALL_RPATH "$ORIGIN")
endif()

cmake_minimum_required(VERSION 3.20)
project(BattlefieldRespawn VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_EXPORT_COMPILE_COMMANDS ON)

find_package(ZLIB REQUIRED)

if(MSVC)
  add_compile_options(/W4)
else()
  add_compile_options(-Wall -Wextra -Wpedantic)
endif()

add_library(respawn_core
  src/core/Log.cpp
  src/core/Lzo.cpp
  src/core/Path.cpp
  src/core/RfaArchive.cpp
  src/core/Vfs.cpp
  src/core/ZipArchive.cpp
  src/image/Image.cpp
  src/model/MeshExport.cpp
  src/model/StandardMesh.cpp
  src/world/World.cpp
  src/script/ConInterpreter.cpp
  src/script/ObjectTemplate.cpp
)
target_include_directories(respawn_core PUBLIC src)
target_link_libraries(respawn_core PUBLIC ZLIB::ZLIB)

add_executable(respawn-con tools/respawn_con.cpp)
target_link_libraries(respawn-con PRIVATE respawn_core)

add_executable(respawn-archive tools/respawn_archive.cpp)
target_link_libraries(respawn-archive PRIVATE respawn_core)

add_executable(respawn-map tools/respawn_map.cpp)
target_link_libraries(respawn-map PRIVATE respawn_core)

add_executable(respawn-mesh tools/respawn_mesh.cpp)
target_link_libraries(respawn-mesh PRIVATE respawn_core)

enable_testing()
add_executable(respawn_tests tests/tests.cpp)
target_link_libraries(respawn_tests PRIVATE respawn_core)
target_compile_definitions(respawn_tests PRIVATE RESPAWN_GAMEDATA="${CMAKE_CURRENT_SOURCE_DIR}/../../gamedata")
add_test(NAME respawn_tests COMMAND respawn_tests)

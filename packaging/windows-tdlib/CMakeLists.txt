cmake_minimum_required(VERSION 3.28)
project(GramwaveTdlib LANGUAGES C CXX)

find_package(OpenSSL REQUIRED)
find_package(ZLIB REQUIRED)
list(PREPEND CMAKE_PROGRAM_PATH
  "${VCPKG_INSTALLED_DIR}/${VCPKG_HOST_TRIPLET}/tools/gperf"
)

include(FetchContent)
FetchContent_Declare(tdlib
  URL https://github.com/tdlib/td/archive/6d509061574d684117f74133056aa43df89022fc.tar.gz
  URL_HASH SHA256=72ec4d4a0a575a7e836941cc6a7e70c5c770aea4a782739f7c803625b9c04722
  EXCLUDE_FROM_ALL
)
FetchContent_MakeAvailable(tdlib)

add_custom_target(gramwave_tdlib ALL DEPENDS tdjson_static)

# Rust links the TDLib archives directly, so install its transitive archives too.
install(TARGETS
  tdjson_static tdjson_private tdclient tdcore tdapi tdmtproto
  tdnet tddb tdactor tdsqlite tde2e tdutils
  ARCHIVE DESTINATION lib
)
install(FILES
  "$<TARGET_FILE:OpenSSL::SSL>"
  "$<TARGET_FILE:OpenSSL::Crypto>"
  "$<TARGET_FILE:ZLIB::ZLIB>"
  DESTINATION lib
)

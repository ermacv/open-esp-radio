cmake_minimum_required(VERSION 3.22)

# The configuration of the program of speed, the one difference, then the fragment `cargo fw idf build`
# renders from the chip's facts (the module's flash size) and names in
# OER_SDKCONFIG_FACTS; a later file overrides an earlier one.
set(SDKCONFIG_DEFAULTS "${CMAKE_CURRENT_LIST_DIR}/../esp32s31-wifi-speed/sdkconfig.defaults"
    "${CMAKE_CURRENT_LIST_DIR}/sdkconfig.defaults" "$ENV{OER_SDKCONFIG_FACTS}")
include($ENV{IDF_PATH}/tools/cmake/project.cmake)
idf_build_set_property(MINIMAL_BUILD ON)
# A fixed version keeps the repository commit out of the image, so its
# digest depends only on the sources; the board journal records the commit.
set(PROJECT_VER "1")
project(oer_wifi_speed_32_peer)

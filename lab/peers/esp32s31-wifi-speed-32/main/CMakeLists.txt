# The source of the program of speed, built with a window of 32.
idf_component_register(
    SRCS "../../esp32s31-wifi-speed/main/speed.c" "../../esp32s31-wifi-udp-rx/main/station.c"
         "../../esp32s31-wifi-udp-rx/main/link.c"
    INCLUDE_DIRS "../../esp32s31-wifi-udp-rx/main"
    PRIV_REQUIRES esp_wifi esp_event esp_netif nvs_flash esp_hw_support esp_timer
                  esp_driver_usb_serial_jtag vfs lwip log esp_phy
)

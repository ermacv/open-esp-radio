idf_component_register(SRCS "main.c" PRIV_REQUIRES esp_psram esp_hw_support esp_sleep esp_timer esp_hal_wdt log esp_driver_usb_serial_jtag vfs soc esp_rom)
target_link_options(${COMPONENT_LIB} INTERFACE "-Wl,--wrap=pmu_sleep_start")

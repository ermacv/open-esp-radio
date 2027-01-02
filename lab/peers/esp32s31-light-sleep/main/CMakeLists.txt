idf_component_register(SRCS "main.c" PRIV_REQUIRES esp_hw_support esp_sleep esp_timer log esp_driver_usb_serial_jtag soc esp_rom)
target_link_options(${COMPONENT_LIB} INTERFACE "-Wl,--wrap=pmu_sleep_start")

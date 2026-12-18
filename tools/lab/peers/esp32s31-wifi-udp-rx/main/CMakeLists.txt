idf_component_register(
    SRCS "udp_rx.c" "link.c" "split.c"
    INCLUDE_DIRS "." "../../../../../hil/services/radio-pair/src"
    PRIV_REQUIRES esp_wifi esp_event esp_netif nvs_flash esp_hw_support esp_timer
                  esp_driver_usb_serial_jtag vfs lwip log esp_phy
)

# The tracking pass by its procedures (split.c): each wrapped symbol's
# calls from the image's objects reach its counting wrapper.
foreach(symbol phy_dcode_cal_init phy_set_rx_gain_table phy_txdc_cal_pwdet_init
               phy_wifi_set_tx_gain_new phy_pbus_force_test phy_rxdc_est_min
               phy_i2c_readReg phy_i2c_writeReg phy_i2c_readReg_Mask phy_i2c_writeReg_Mask
               phy_write_gain_mem)
    target_link_options(${COMPONENT_LIB} INTERFACE "-Wl,--wrap=${symbol}")
endforeach()

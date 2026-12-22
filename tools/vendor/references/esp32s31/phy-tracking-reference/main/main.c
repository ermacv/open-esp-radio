/*
 * An ESP32-S31 ESP-IDF image that no board runs: Blobray reads its image,
 * its bootloader and the component archives of its build as pinned inputs
 * (soc/espressif/esp32s31/vendor/artifacts.toml).
 *
 * A station that initializes the network interface, enables the PHY and
 * starts Wi-Fi keeps the PHY, Wi-Fi, network-stack and logging code in the
 * image.
 */
#include "esp_event.h"
#include "esp_netif.h"
#include "esp_wifi.h"

void app_main(void)
{
    ESP_ERROR_CHECK(esp_netif_init());
    ESP_ERROR_CHECK(esp_event_loop_create_default());
    esp_netif_create_default_wifi_sta();
    wifi_init_config_t wifi = WIFI_INIT_CONFIG_DEFAULT();
    ESP_ERROR_CHECK(esp_wifi_init(&wifi));
    ESP_ERROR_CHECK(esp_wifi_set_mode(WIFI_MODE_STA));
    ESP_ERROR_CHECK(esp_wifi_start());
}

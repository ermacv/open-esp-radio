/*
 * What the vendor's programs of the stand have in common: a station of the vendor's that joins the network a run
 * generated, and the console whose lines ask it to. See station.h.
 */

#include "station.h"

#include <inttypes.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "driver/usb_serial_jtag.h"
#include "driver/usb_serial_jtag_vfs.h"
#include "esp_event.h"
#include "esp_mac.h"
#include "esp_netif.h"
#include "esp_private/esp_wifi_he_private.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "esp_wifi_he.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/task.h"
#include "nvs_flash.h"

#define LINE_CAPACITY 192
#define WORDS 7
#define JOIN_TIMEOUT_MS 30000
#define LINK_EVENTS 32

static esp_netif_t *s_netif;
bool s_started;
/* The link's state: only the console task touches it. */
link_t s_link;
/* Link events from the Wi-Fi and IP handlers to the console task, in the
 * event loop's order; a handler that cannot post one raises the overflow,
 * which the console takes as a lost event. */
static QueueHandle_t s_link_events;
static atomic_bool s_link_overflow;

void reply_error(const char *command, const char *reason)
{
    printf("@ERR %s %s\n", command, reason);
    fflush(stdout);
}

void reply_esp_error(const char *command, const char *call, esp_err_t error)
{
    printf("@ERR %s %s=0x%x\n", command, call, (unsigned)error);
    fflush(stdout);
}

void reply_ok(const char *command)
{
    printf("@OK %s\n", command);
    fflush(stdout);
}

bool parse_unsigned(const char *text, unsigned long maximum, unsigned long *value)
{
    char *end = NULL;
    unsigned long parsed = strtoul(text, &end, 10);
    if (end == text || *end != '\0' || parsed > maximum) {
        return false;
    }
    *value = parsed;
    return true;
}

/* Runs in the event loop task: post the event to the link's owner. */
static void post_link_event(link_event_kind_t kind, int32_t reason)
{
    link_event_t event = { .kind = kind, .reason = reason };
    if (xQueueSend(s_link_events, &event, 0) != pdTRUE) {
        atomic_store(&s_link_overflow, true);
    }
}

static void on_event(void *argument, esp_event_base_t base, int32_t id, void *data)
{
    (void)argument;
    if (base == WIFI_EVENT && id == WIFI_EVENT_STA_CONNECTED) {
        post_link_event(LINK_EVENT_CONNECTED, 0);
    } else if (base == WIFI_EVENT && id == WIFI_EVENT_STA_DISCONNECTED) {
        const wifi_event_sta_disconnected_t *event = data;
        post_link_event(LINK_EVENT_DISCONNECTED, event != NULL ? (int32_t)event->reason : -1);
    } else if (base == IP_EVENT && id == IP_EVENT_STA_GOT_IP) {
        post_link_event(LINK_EVENT_GOT_IP, 0);
    } else if (base == IP_EVENT && id == IP_EVENT_STA_LOST_IP) {
        post_link_event(LINK_EVENT_LOST_IP, 0);
    }
}

const char *link_state_name(link_state_t state)
{
    switch (state) {
    case LINK_IDLE:
        return "idle";
    case LINK_JOINING:
        return "joining";
    case LINK_UP:
        return "up";
    case LINK_DOWN:
        return "down";
    case LINK_FAULTED:
        return "faulted";
    }
    return "unknown";
}

/* The console's side of the link events (link.h). */
static bool next_link_event(void *context, link_event_t *event)
{
    (void)context;
    if (xQueueReceive(s_link_events, event, 0) == pdTRUE) {
        return true;
    }
    if (atomic_exchange(&s_link_overflow, false)) {
        event->kind = LINK_EVENT_OVERFLOW;
        event->reason = 0;
        return true;
    }
    return false;
}

/* The last reconnect the driver refused, for the JOIN refusal. */
static esp_err_t s_connect_error = ESP_OK;

static bool act_on_link(void *context, link_action_t action)
{
    (void)context;
    if (action == LINK_ACT_RECONNECT) {
        s_connect_error = esp_wifi_connect();
        return s_connect_error == ESP_OK;
    }
    if (action == LINK_ACT_REPORT_LOST) {
        printf("@LOST state=%s reason=%" PRId32 " disconnects=%" PRIu32 "\n",
               link_state_name(s_link.state), s_link.last_reason, s_link.disconnects);
        fflush(stdout);
    }
    return true;
}

/* Apply every pending link event. */
void drain_link(void)
{
    link_drain(&s_link, next_link_event, act_on_link, NULL);
}

/* What the station says of itself in its request, by the name a JOIN gives it. */
typedef struct {
    const char *name;
    uint8_t protocols;
    wifi_bandwidth_t width;
    /* HE-MCS 8 and 9, which the vendor leaves out unless it is asked. */
    bool he_mcs9;
    /* The reception of STBC in HE, which the vendor says unless it is told not to. */
    bool he_stbc;
} format_t;

#define UP_TO_HT (WIFI_PROTOCOL_11B | WIFI_PROTOCOL_11G | WIFI_PROTOCOL_11N)
static const format_t FORMATS[] = {
    { .name = "ht40", .protocols = UP_TO_HT, .width = WIFI_BW40, .he_stbc = true },
    { .name = "ht20", .protocols = UP_TO_HT, .width = WIFI_BW20, .he_stbc = true },
    /* As the open station says it: HE-MCS 0 to 9 and no STBC. */
    { .name = "he20", .protocols = UP_TO_HT | WIFI_PROTOCOL_11AX, .width = WIFI_BW20,
      .he_mcs9 = true, .he_stbc = false },
    { .name = "he20-stbc", .protocols = UP_TO_HT | WIFI_PROTOCOL_11AX, .width = WIFI_BW20,
      .he_mcs9 = true, .he_stbc = true },
};

static const format_t *format_named(const char *name)
{
    for (size_t index = 0; index < sizeof(FORMATS) / sizeof(FORMATS[0]); index++) {
        if (strcmp(FORMATS[index].name, name) == 0) {
            return &FORMATS[index];
        }
    }
    return NULL;
}

/* The joined link's facts, read while confirming the join. */
typedef struct {
    wifi_ap_record_t ap;
    wifi_phy_mode_t phymode;
    esp_netif_ip_info_t ip;
    const char *failed;
    esp_err_t error;
} join_facts_t;

static bool read_join_facts(void *context)
{
    join_facts_t *facts = context;
    facts->failed = NULL;
    if ((facts->error = esp_wifi_sta_get_ap_info(&facts->ap)) != ESP_OK) {
        facts->failed = "get_ap_info";
    } else if ((facts->error = esp_wifi_sta_get_negotiated_phymode(&facts->phymode)) != ESP_OK) {
        facts->failed = "get_negotiated_phymode";
    } else if ((facts->error = esp_netif_get_ip_info(s_netif, &facts->ip)) != ESP_OK) {
        facts->failed = "get_ip_info";
    } else if (facts->ip.ip.addr == 0) {
        facts->failed = "get_ip_info";
        facts->error = ESP_ERR_INVALID_STATE;
    }
    return facts->failed == NULL;
}

/* The JOIN refusal for a failed vendor call: the join is over. */
static void join_failed(const char *call, esp_err_t error)
{
    link_fail(&s_link);
    reply_esp_error("JOIN", call, error);
}

/* The least and the most that `esp_wifi_set_max_tx_power` takes, in quarters of a dBm. */
#define LEAST_POWER 8
#define MOST_POWER 84

/* `JOIN <channel> <format> <power> <ssid> <passphrase>`: join the run's network of WPA2 or
 * WPA3 by `format`, sending nothing above `power` quarters of a dBm, power save off, and wait for the link to be up: associated, addressed and
 * read back, with no later event taking either. By channel 0 every channel is looked at. */
void command_join(char **argv, int argc)
{
    unsigned long channel;
    unsigned long power;
    if (argc != 6 || !parse_unsigned(argv[1], 13, &channel) ||
        !parse_unsigned(argv[3], MOST_POWER, &power) || power < LEAST_POWER ||
        strlen(argv[4]) > 32 || strlen(argv[5]) < 8 || strlen(argv[5]) > 63) {
        reply_error("JOIN", "invalid");
        return;
    }
    const format_t *format = format_named(argv[2]);
    if (format == NULL) {
        reply_error("JOIN", "format");
        return;
    }
    drain_link();
    if (s_started || !link_begin_join(&s_link)) {
        reply_error("JOIN", "joined-before");
        return;
    }
    wifi_config_t config = { 0 };
    memcpy(config.sta.ssid, argv[4], strlen(argv[4]));
    memcpy(config.sta.password, argv[5], strlen(argv[5]));
    config.sta.channel = (uint8_t)channel;
    config.sta.scan_method = channel == 0 ? WIFI_ALL_CHANNEL_SCAN : WIFI_FAST_SCAN;
    /* The least: a network of WPA3 is joined by SAE, whichever way it makes its element. */
    config.sta.threshold.authmode = WIFI_AUTH_WPA2_PSK;
    config.sta.sae_pwe_h2e = WPA3_SAE_PWE_BOTH;
    config.sta.he_mcs9_enabled = format->he_mcs9;
    esp_wifi_enable_rx_stbc(format->he_stbc);
    esp_err_t error = esp_wifi_set_config(WIFI_IF_STA, &config);
    memset(&config, 0, sizeof(config));
    if (error != ESP_OK) {
        join_failed("set_config", error);
        return;
    }
    if ((error = esp_wifi_start()) != ESP_OK) {
        join_failed("start", error);
        return;
    }
    s_started = true;
    if ((error = esp_wifi_set_protocol(WIFI_IF_STA, format->protocols)) != ESP_OK) {
        join_failed("set_protocol", error);
        return;
    }
    if ((error = esp_wifi_set_bandwidth(WIFI_IF_STA, format->width)) != ESP_OK) {
        join_failed("set_bandwidth", error);
        return;
    }
    if ((error = esp_wifi_set_ps(WIFI_PS_NONE)) != ESP_OK) {
        join_failed("set_ps", error);
        return;
    }
    if ((error = esp_wifi_set_max_tx_power((int8_t)power)) != ESP_OK) {
        join_failed("set_max_tx_power", error);
        return;
    }
    /* The step that the vendor took of it. */
    int8_t took = 0;
    if ((error = esp_wifi_get_max_tx_power(&took)) != ESP_OK) {
        join_failed("get_max_tx_power", error);
        return;
    }
    if ((error = esp_wifi_enable_rx_statistics(true, false)) != ESP_OK) {
        join_failed("enable_rx_statistics", error);
        return;
    }
    int64_t asked = esp_timer_get_time();
    if ((error = esp_wifi_connect()) != ESP_OK) {
        join_failed("connect", error);
        return;
    }
    int64_t deadline = esp_timer_get_time() + (int64_t)JOIN_TIMEOUT_MS * 1000;
    join_facts_t facts = { 0 };
    for (;;) {
        int64_t remaining_ms = (deadline - esp_timer_get_time()) / 1000;
        if (remaining_ms <= 0) {
            link_fail(&s_link);
            printf("@ERR JOIN timeout disconnects=%" PRIu32 " reason=%" PRId32 "\n",
                   s_link.disconnects, s_link.last_reason);
            fflush(stdout);
            return;
        }
        link_event_t event;
        if (xQueueReceive(s_link_events, &event, pdMS_TO_TICKS(remaining_ms > 100 ? 100
                                                                                  : remaining_ms)) ==
            pdTRUE) {
            link_action_t action = link_apply(&s_link, &event);
            if (action != LINK_ACT_NONE && !act_on_link(NULL, action)) {
                join_failed("connect", s_connect_error);
                return;
            }
        }
        if (atomic_load(&s_link_overflow) || link_candidate(&s_link)) {
            link_confirm_t confirmed =
                link_confirm(&s_link, next_link_event, act_on_link, read_join_facts, &facts);
            if (confirmed == LINK_CONFIRM_UP) {
                break;
            }
            if (confirmed == LINK_CONFIRM_FAULTED) {
                reply_error("JOIN", "events-lost");
                return;
            }
            if (confirmed == LINK_CONFIRM_FAILED) {
                if (facts.failed != NULL) {
                    reply_esp_error("JOIN", facts.failed, facts.error);
                } else {
                    reply_esp_error("JOIN", "connect", s_connect_error);
                }
                return;
            }
        }
    }
    printf("@JOINED format=%s channel=%u second=%d rssi=%d phymode=%d ip=" IPSTR
           " power=%d disconnects=%" PRIu32 " took_ms=%" PRId64 "\n",
           format->name, facts.ap.primary, (int)facts.ap.second, facts.ap.rssi, (int)facts.phymode,
           IP2STR(&facts.ip.ip), took, s_link.disconnects,
           (esp_timer_get_time() - asked) / 1000);
    reply_ok("JOIN");
}

/* `LEVEL`: the level at which the joined access point's beacons come now. */
void command_level(void)
{
    wifi_ap_record_t ap = { 0 };
    esp_err_t error = esp_wifi_sta_get_ap_info(&ap);
    if (error != ESP_OK) {
        reply_esp_error("LEVEL", "sta_get_ap_info", error);
        return;
    }
    printf("@LEVEL rssi=%d\n", ap.rssi);
    reply_ok("LEVEL");
}

void print_address(void)
{
    uint8_t mac[6] = { 0 };
    if (esp_read_mac(mac, ESP_MAC_WIFI_STA) == ESP_OK) {
        printf("@ADDR %02x:%02x:%02x:%02x:%02x:%02x\n", mac[0], mac[1], mac[2], mac[3], mac[4],
               mac[5]);
    }
}

void station_begin(void)
{
    usb_serial_jtag_driver_config_t console = USB_SERIAL_JTAG_DRIVER_CONFIG_DEFAULT();
    ESP_ERROR_CHECK(usb_serial_jtag_driver_install(&console));
    usb_serial_jtag_vfs_use_driver();
    setvbuf(stdin, NULL, _IONBF, 0);

    esp_err_t error = nvs_flash_init();
    if (error == ESP_ERR_NVS_NO_FREE_PAGES || error == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        ESP_ERROR_CHECK(nvs_flash_erase());
        error = nvs_flash_init();
    }
    ESP_ERROR_CHECK(error);
    link_init(&s_link);
    s_link_events = xQueueCreate(LINK_EVENTS, sizeof(link_event_t));
    ESP_ERROR_CHECK(s_link_events != NULL ? ESP_OK : ESP_ERR_NO_MEM);
    ESP_ERROR_CHECK(esp_netif_init());
    ESP_ERROR_CHECK(esp_event_loop_create_default());
    s_netif = esp_netif_create_default_wifi_sta();
    wifi_init_config_t init = WIFI_INIT_CONFIG_DEFAULT();
    ESP_ERROR_CHECK(esp_wifi_init(&init));
    ESP_ERROR_CHECK(esp_wifi_set_storage(WIFI_STORAGE_RAM));
    ESP_ERROR_CHECK(esp_wifi_set_mode(WIFI_MODE_STA));
    /* Channels 1 to 13. */
    ESP_ERROR_CHECK(esp_wifi_set_country_code("DE", false));
    ESP_ERROR_CHECK(esp_event_handler_register(WIFI_EVENT, ESP_EVENT_ANY_ID, on_event, NULL));
    ESP_ERROR_CHECK(esp_event_handler_register(IP_EVENT, IP_EVENT_STA_GOT_IP, on_event, NULL));
    ESP_ERROR_CHECK(esp_event_handler_register(IP_EVENT, IP_EVENT_STA_LOST_IP, on_event, NULL));
}

void station_serve(station_dispatch_t dispatch)
{
    static char line[LINE_CAPACITY];
    size_t length = 0;
    for (;;) {
        drain_link();
        int character = getchar();
        if (character == EOF) {
            vTaskDelay(1);
            continue;
        }
        if (character == '\r') {
            continue;
        }
        if (character == '\n') {
            line[length] = '\0';
            char *argv[WORDS];
            int argc = 0;
            for (char *word = strtok(line, " "); word != NULL && argc < WORDS;
                 word = strtok(NULL, " ")) {
                argv[argc++] = word;
            }
            if (argc > 0) {
                dispatch(argv, argc);
            }
            /* A JOIN line holds the network's passphrase. */
            memset(line, 0, sizeof(line));
            length = 0;
            continue;
        }
        if (length + 1 < sizeof(line)) {
            line[length++] = (char)character;
        } else {
            memset(line, 0, sizeof(line));
            length = 0;
            reply_error("LINE", "overflow");
        }
    }
}

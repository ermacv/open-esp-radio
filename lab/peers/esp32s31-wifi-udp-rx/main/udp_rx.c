/*
 * Vendor UDP load receiver for the open-esp-radio stand.
 *
 * The vendor Wi-Fi station and IP stack join the stand's access point with
 * the network a run generated and count the host's UDP load by its load
 * header (run, sequence; the load service is at the tag
 * legacy-unbuilt-2026-12-08), so the host's
 * load levels run against the vendor driver on the same board as against the
 * open station. A line protocol on the console drives it; every protocol
 * line starts with '@' and the host ignores any other output. The network's
 * name and passphrase arrive in one JOIN line, stay in RAM and are never
 * printed. See README.md.
 *
 * Two consumers count the load. The `socket` variant reads a BSD socket in
 * a receiver task, which copies each datagram out of the IP stack. The
 * `fast` variant (OER_UDP_RX_FAST) counts in lwIP's own thread through the
 * raw UDP API and frees each received buffer there, so the driver gets its
 * buffers back without the socket queue, the task switch and the copy.
 */

#include <errno.h>
#include <inttypes.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "driver/usb_serial_jtag.h"
#include "driver/usb_serial_jtag_vfs.h"
#include "esp_err.h"
#include "esp_event.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "esp_phy_init.h"
#include "esp_private/phy.h"
#include "esp_netif.h"
#include "esp_private/esp_wifi_he_private.h"
#include "esp_cpu.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "esp_wifi_he.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/task.h"
#include "link.h"
#include "lwip/priv/tcpip_priv.h"
#include "lwip/sockets.h"
#include "lwip/stats.h"
#include "nvs.h"
#include "nvs_flash.h"
#include "sdkconfig.h"
#include "soc/soc.h"

#if defined(OER_UDP_RX_FAST)
#include "lwip/pbuf.h"
#include "lwip/udp.h"
#define VARIANT "fast"
/* The library's PHY is linked as it is, with nothing around its procedures: no split of a pass. */
#define split_clear() ((void)0)
#define split_print() ((void)0)
#else
#include "split.h"
#define VARIANT "socket"
#endif

#define PROTOCOL_VERSION 5
#define LINE_CAPACITY 192
#define JOIN_TIMEOUT_MS 30000
/* The load header: run and sequence, big-endian. */
#define HEADER_LEN 28
#define FLAG_ECHO_REQUEST 1
#define FLAG_ECHO_REPLY 2
/* 2^18 sequences: a 20 s run at 100 Mbit/s of 1472-byte datagrams sends
 * about 170 000. A sequence at or past it counts as untracked. */
#define TALLY_WORDS 4096
#define TALLY_CAPACITY ((uint64_t)TALLY_WORDS * 64)
#define DATAGRAM_CAPACITY 2048
#define MAX_PHASE_MS 600000
#define TASK_PRIORITY 10
#define STACK 4096
/* How long after its end a run's counting may take to confirm it stopped. */
#define STOP_CONFIRM_MS 2000
/* The run task samples lwIP's 16-bit counters this often and adds their
 * differences up in 64 bits: far fewer than 2^16 datagrams arrive between
 * two samples. */
#define LWIP_SAMPLE_MS 100
#define LINK_EVENTS 32

static const char *TAG = "udp-rx";

static esp_netif_t *s_netif;
static bool s_started;
/* The link's state: only the console task touches it. */
static link_t s_link;
/* Link events from the Wi-Fi and IP handlers to the console task, in the
 * event loop's order; a handler that cannot post one raises the overflow,
 * which the console takes as a lost event. */
static QueueHandle_t s_link_events;
static atomic_bool s_link_overflow;

/* One run's count. Written only by its counter (the socket receiver task, or
 * lwIP's thread in the fast variant) while the run counts; read by the
 * console only after the run's completion named that run. */
typedef struct {
    uint64_t datagrams, bytes, window_datagrams, window_bytes;
    uint64_t reordered, duplicates, untracked, foreign;
    uint64_t echoed, echo_refused, receive_errors;
    bool any;
    uint64_t highest;
    int64_t first_us, last_us;
} counts_t;

/* lwIP's counters as its thread holds them (16 bits each). */
typedef struct {
    STAT_COUNTER link_recv, link_drop, ip_recv, ip_drop, udp_recv, udp_drop, udp_memerr;
} lwip_counts_t;

/* lwIP's counters added up over a run, in 64 bits. */
typedef struct {
    uint64_t link_recv, link_drop, ip_recv, ip_drop, udp_recv, udp_drop, udp_memerr;
} lwip_totals_t;

/* The vendor's counters at one moment of a run. */
typedef struct {
    int64_t at_us;
    lwip_totals_t lwip;
    /* Every lwIP sample up to this moment was taken through lwIP's thread. */
    bool lwip_ok;
    esp_test_rx_statistics_t rx;
    esp_err_t rx_error;
} snapshot_t;

enum { SNAP_RUN_START, SNAP_WINDOW_START, SNAP_WINDOW_END, SNAP_RUN_END, SNAPS };

/* What the run task reports when a run ended. */
typedef enum {
    /* The counter confirmed that it stopped: the run's state is final. */
    END_CONFIRMED,
    /* The counter did not confirm its stop: it may still write the state. */
    END_UNCONFIRMED,
} end_t;

typedef struct {
    uint32_t run;
    end_t end;
} completion_t;

/* The console's view of the last run; only the console task touches it. */
typedef enum {
    RUN_NONE,
    /* Started; its completion has not been taken yet. */
    RUN_ACTIVE,
    /* Its completion named it and confirmed the stop. */
    RUN_ENDED,
    /* Its counter did not confirm its stop: no run starts again. */
    RUN_FAULTED,
} run_state_t;

static run_state_t s_state = RUN_NONE;
static uint32_t s_run;

static uint64_t s_seen[TALLY_WORDS];
static counts_t s_counts;
/* Set by the console before a run's tasks start; read-only while it runs. */
static int64_t s_start_us, s_window_start_us, s_window_end_us, s_end_us;
/* Written by the run task, read by the console after the completion. */
static snapshot_t s_snaps[SNAPS];
static esp_test_hw_rx_statistics_t s_hw;
static esp_err_t s_hw_error;
/* The run task's completions, each naming its run. */
static QueueHandle_t s_completions;
/* The run's lwIP sampling: set by the console before the run task starts,
 * then the run task's alone. */
static lwip_counts_t s_lwip_last;
static lwip_totals_t s_lwip_totals;
static bool s_lwip_ok;

static void reply_error(const char *command, const char *reason)
{
    printf("@ERR %s %s\n", command, reason);
    fflush(stdout);
}

static void reply_esp_error(const char *command, const char *call, esp_err_t error)
{
    printf("@ERR %s %s=0x%x\n", command, call, (unsigned)error);
    fflush(stdout);
}

static void reply_ok(const char *command)
{
    printf("@OK %s\n", command);
    fflush(stdout);
}

static void print_ready(void)
{
    uint8_t mac[6] = { 0 };
    printf("@READY protocol=%d target=%s app=wifi-udp-rx variant=%s\n", PROTOCOL_VERSION,
           CONFIG_IDF_TARGET, VARIANT);
    if (esp_read_mac(mac, ESP_MAC_WIFI_STA) == ESP_OK) {
        printf("@ADDR %02x:%02x:%02x:%02x:%02x:%02x\n", mac[0], mac[1], mac[2], mac[3], mac[4],
               mac[5]);
    }
}

static bool parse_unsigned(const char *text, unsigned long maximum, unsigned long *value)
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

static const char *link_state_name(link_state_t state)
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
static void drain_link(void)
{
    link_drain(&s_link, next_link_event, act_on_link, NULL);
}

static uint32_t be32(const uint8_t *bytes)
{
    return ((uint32_t)bytes[0] << 24) | ((uint32_t)bytes[1] << 16) | ((uint32_t)bytes[2] << 8) |
           bytes[3];
}

static uint64_t be64(const uint8_t *bytes)
{
    return ((uint64_t)be32(bytes) << 32) | be32(bytes + 4);
}

/* The header of `payload`: false when it holds none (the same refusals as
 * Header::read). */
static bool read_header(const uint8_t *payload, size_t length, uint8_t *flags, uint32_t *run,
                        uint64_t *sequence)
{
    if (length < HEADER_LEN || memcmp(payload, "OERL", 4) != 0) {
        return false;
    }
    if ((payload[4] & ~(FLAG_ECHO_REQUEST | FLAG_ECHO_REPLY)) != 0 || payload[5] != 0 ||
        payload[6] != 0 || payload[7] != 0) {
        return false;
    }
    *flags = payload[4];
    *run = be32(payload + 8);
    *sequence = be64(payload + 12);
    return true;
}

/* Count the arrival of `sequence` in the run's tally. */
static void count(uint64_t sequence, size_t length, int64_t now)
{
    counts_t *counts = &s_counts;
    if (sequence >= TALLY_CAPACITY) {
        counts->untracked++;
        return;
    }
    uint64_t bit = (uint64_t)1 << (sequence % 64);
    uint64_t *word = &s_seen[sequence / 64];
    if (*word & bit) {
        counts->duplicates++;
        return;
    }
    *word |= bit;
    counts->datagrams++;
    counts->bytes += length;
    if (now >= s_window_start_us && now < s_window_end_us) {
        counts->window_datagrams++;
        counts->window_bytes += length;
    }
    if (counts->first_us < 0) {
        counts->first_us = now - s_start_us;
    }
    counts->last_us = now - s_start_us;
    if (counts->any && sequence < counts->highest) {
        counts->reordered++;
    } else {
        counts->highest = sequence;
        counts->any = true;
    }
}

typedef struct {
    struct tcpip_api_call_data base;
    lwip_counts_t counts;
} lwip_read_t;

/* Runs in lwIP's thread, the owner of its counters. */
static err_t read_lwip(struct tcpip_api_call_data *data)
{
    lwip_counts_t *counts = &((lwip_read_t *)data)->counts;
    counts->link_recv = lwip_stats.link.recv;
    counts->link_drop = lwip_stats.link.drop;
    counts->ip_recv = lwip_stats.ip.recv;
    counts->ip_drop = lwip_stats.ip.drop;
    counts->udp_recv = lwip_stats.udp.recv;
    counts->udp_drop = lwip_stats.udp.drop;
    counts->udp_memerr = lwip_stats.udp.memerr;
    return ERR_OK;
}

/* lwIP's counters, read in lwIP's thread. */
static bool lwip_sample(lwip_counts_t *counts)
{
    lwip_read_t read = { 0 };
    if (tcpip_api_call(read_lwip, &read.base) != ERR_OK) {
        return false;
    }
    *counts = read.counts;
    return true;
}

/* Add what lwIP counted since the last sample to the run's totals. */
static void lwip_advance(void)
{
    lwip_counts_t now;
    if (!lwip_sample(&now)) {
        s_lwip_ok = false;
        return;
    }
    lwip_counts_t *last = &s_lwip_last;
    lwip_totals_t *totals = &s_lwip_totals;
    totals->link_recv += (STAT_COUNTER)(now.link_recv - last->link_recv);
    totals->link_drop += (STAT_COUNTER)(now.link_drop - last->link_drop);
    totals->ip_recv += (STAT_COUNTER)(now.ip_recv - last->ip_recv);
    totals->ip_drop += (STAT_COUNTER)(now.ip_drop - last->ip_drop);
    totals->udp_recv += (STAT_COUNTER)(now.udp_recv - last->udp_recv);
    totals->udp_drop += (STAT_COUNTER)(now.udp_drop - last->udp_drop);
    totals->udp_memerr += (STAT_COUNTER)(now.udp_memerr - last->udp_memerr);
    *last = now;
}

/* The run's counters now; the run task takes it, after a final lwIP
 * sample. */
static void snapshot(snapshot_t *snap)
{
    lwip_advance();
    snap->at_us = esp_timer_get_time();
    snap->lwip = s_lwip_totals;
    snap->lwip_ok = s_lwip_ok;
    memset(&snap->rx, 0, sizeof(snap->rx));
    snap->rx_error = esp_wifi_get_rx_statistics(0, &snap->rx);
}

/* Wait for `at_us`, sampling lwIP's counters on the way. */
static void wait_until(int64_t at_us)
{
    for (;;) {
        int64_t remaining = at_us - esp_timer_get_time();
        if (remaining <= 0) {
            return;
        }
        int64_t step_ms = remaining / 1000 < LWIP_SAMPLE_MS ? remaining / 1000 : LWIP_SAMPLE_MS;
        TickType_t ticks = pdMS_TO_TICKS(step_ms);
        vTaskDelay(ticks > 0 ? ticks : 1);
        lwip_advance();
    }
}

#if defined(OER_UDP_RX_FAST)

/* lwIP's thread alone touches these. */
static struct udp_pcb *s_pcb;
static uint16_t s_pcb_port;
static bool s_counting;
static uint32_t s_counting_run;

/* Runs in lwIP's thread: count one datagram and free its buffer at once. */
static void on_datagram(void *argument, struct udp_pcb *pcb, struct pbuf *datagram,
                        const ip_addr_t *from, u16_t port)
{
    (void)argument;
    int64_t now = esp_timer_get_time();
    if (!s_counting || now >= s_end_us) {
        pbuf_free(datagram);
        return;
    }
    uint8_t header[HEADER_LEN];
    uint16_t length = datagram->tot_len;
    uint8_t flags = 0;
    uint32_t run = 0;
    uint64_t sequence = 0;
    if (pbuf_copy_partial(datagram, header, HEADER_LEN, 0) != HEADER_LEN ||
        !read_header(header, length, &flags, &run, &sequence)) {
        s_counts.foreign++;
    } else if (flags & FLAG_ECHO_REQUEST) {
        /* A probe of any run goes back as its echo (the image's echo). */
        struct pbuf *echo = pbuf_alloc(PBUF_TRANSPORT, length, PBUF_RAM);
        if (echo != NULL && pbuf_copy_partial(datagram, echo->payload, length, 0) == length) {
            ((uint8_t *)echo->payload)[4] = FLAG_ECHO_REPLY;
            if (udp_sendto(pcb, echo, from, port) == ERR_OK) {
                s_counts.echoed++;
            } else {
                s_counts.echo_refused++;
            }
        } else {
            s_counts.echo_refused++;
        }
        if (echo != NULL) {
            pbuf_free(echo);
        }
    } else if (run == s_counting_run && !(flags & FLAG_ECHO_REPLY)) {
        count(sequence, length, now);
    } else {
        s_counts.foreign++;
    }
    pbuf_free(datagram);
}

typedef struct {
    struct tcpip_api_call_data base;
    bool attach;
    uint32_t run;
    uint16_t port;
} counting_call_t;

/* Runs in lwIP's thread: start counting `run` on `port`, or stop counting it. */
static err_t counting_call(struct tcpip_api_call_data *data)
{
    counting_call_t *call = (counting_call_t *)data;
    if (!call->attach) {
        if (!s_counting || s_counting_run != call->run) {
            return ERR_VAL;
        }
        s_counting = false;
        return ERR_OK;
    }
    if (s_pcb != NULL && s_pcb_port != call->port) {
        udp_remove(s_pcb);
        s_pcb = NULL;
    }
    if (s_pcb == NULL) {
        struct udp_pcb *pcb = udp_new();
        if (pcb == NULL) {
            return ERR_MEM;
        }
        err_t error = udp_bind(pcb, IP_ANY_TYPE, call->port);
        if (error != ERR_OK) {
            udp_remove(pcb);
            return error;
        }
        udp_recv(pcb, on_datagram, NULL);
        s_pcb = pcb;
        s_pcb_port = call->port;
    }
    s_counting_run = call->run;
    s_counting = true;
    return ERR_OK;
}

static bool start_counting(uint32_t run, uint16_t port)
{
    counting_call_t call = { .attach = true, .run = run, .port = port };
    return tcpip_api_call(counting_call, &call.base) == ERR_OK;
}

/* Called by the run task once the run ended; true when lwIP's thread
 * confirmed that it stopped counting `run`. */
static bool stop_counting(uint32_t run)
{
    counting_call_t call = { .attach = false, .run = run };
    return tcpip_api_call(counting_call, &call.base) == ERR_OK;
}

#else

static int s_socket = -1;
static uint16_t s_port;
/* The receiver task's ends, each naming its run. */
static QueueHandle_t s_receiver_ends;

static void receiver(void *argument)
{
    uint32_t run = (uint32_t)(uintptr_t)argument;
    static uint8_t buffer[DATAGRAM_CAPACITY];
    while (esp_timer_get_time() < s_end_us) {
        struct sockaddr_in from;
        socklen_t from_length = sizeof(from);
        int length = recvfrom(s_socket, buffer, sizeof(buffer), 0, (struct sockaddr *)&from,
                              &from_length);
        int64_t now = esp_timer_get_time();
        if (length < 0) {
            if (errno != EAGAIN && errno != EWOULDBLOCK) {
                s_counts.receive_errors++;
                vTaskDelay(1);
            }
            continue;
        }
        uint8_t flags = 0;
        uint32_t datagram_run = 0;
        uint64_t sequence = 0;
        if (!read_header(buffer, (size_t)length, &flags, &datagram_run, &sequence)) {
            s_counts.foreign++;
        } else if (flags & FLAG_ECHO_REQUEST) {
            /* A probe of any run goes back as its echo (the image's echo). */
            buffer[4] = FLAG_ECHO_REPLY;
            if (sendto(s_socket, buffer, (size_t)length, 0, (struct sockaddr *)&from,
                       from_length) == length) {
                s_counts.echoed++;
            } else {
                s_counts.echo_refused++;
            }
        } else if (datagram_run == run && !(flags & FLAG_ECHO_REPLY) && now < s_end_us) {
            count(sequence, (size_t)length, now);
        } else {
            s_counts.foreign++;
        }
    }
    xQueueSend(s_receiver_ends, &run, portMAX_DELAY);
    vTaskDelete(NULL);
}

static bool open_socket(uint16_t port)
{
    if (s_socket >= 0 && s_port != port) {
        close(s_socket);
        s_socket = -1;
    }
    if (s_socket >= 0) {
        return true;
    }
    int socket_fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (socket_fd < 0) {
        return false;
    }
    struct sockaddr_in local = {
        .sin_family = AF_INET,
        .sin_port = htons(port),
        .sin_addr.s_addr = htonl(INADDR_ANY),
    };
    struct timeval timeout = { .tv_sec = 0, .tv_usec = 50000 };
    if (bind(socket_fd, (struct sockaddr *)&local, sizeof(local)) != 0 ||
        setsockopt(socket_fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) != 0) {
        close(socket_fd);
        return false;
    }
    s_socket = socket_fd;
    s_port = port;
    return true;
}

static bool start_counting(uint32_t run, uint16_t port)
{
    if (!open_socket(port)) {
        return false;
    }
    /* Whatever an earlier run left queued on the socket is not this run's. */
    static uint8_t stale[DATAGRAM_CAPACITY];
    while (recv(s_socket, stale, sizeof(stale), MSG_DONTWAIT) >= 0) {
    }
    return xTaskCreate(receiver, "udp-rx", STACK, (void *)(uintptr_t)run, TASK_PRIORITY,
                       NULL) == pdPASS;
}

/* Called by the run task once the run ended; true when the receiver task
 * of `run` said it ended. */
static bool stop_counting(uint32_t run)
{
    uint32_t ended = 0;
    return xQueueReceive(s_receiver_ends, &ended, pdMS_TO_TICKS(STOP_CONFIRM_MS)) == pdTRUE &&
           ended == run;
}

#endif

/* One run's phases: the counters at the window's start and end and at the
 * run's end, then its completion. The hardware counters are cleared at the
 * window's start and read at its end. */
static void run_task(void *argument)
{
    uint32_t run = (uint32_t)(uintptr_t)argument;
    wait_until(s_window_start_us);
    snapshot(&s_snaps[SNAP_WINDOW_START]);
    esp_test_clr_hw_statistics();
    wait_until(s_window_end_us);
    snapshot(&s_snaps[SNAP_WINDOW_END]);
    memset(&s_hw, 0, sizeof(s_hw));
    s_hw_error = esp_test_get_hw_rx_statistics(&s_hw);
    wait_until(s_end_us);
    completion_t completion = {
        .run = run,
        .end = stop_counting(run) ? END_CONFIRMED : END_UNCONFIRMED,
    };
    snapshot(&s_snaps[SNAP_RUN_END]);
    xQueueSend(s_completions, &completion, portMAX_DELAY);
    vTaskDelete(NULL);
}

/* Take the active run's completion within `ticks`: true once the run ended
 * and its state is final. A completion naming another run, or a stop its
 * counter did not confirm, faults the receiver for good. */
static bool take_completion(TickType_t ticks)
{
    completion_t completion;
    if (xQueueReceive(s_completions, &completion, ticks) != pdTRUE) {
        return false;
    }
    if (completion.run != s_run || completion.end != END_CONFIRMED) {
        s_state = RUN_FAULTED;
        return false;
    }
    s_state = RUN_ENDED;
    return true;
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
 * read back, with no later event taking either. */
static void command_join(char **argv, int argc)
{
    unsigned long channel;
    unsigned long power;
    if (argc != 6 || !parse_unsigned(argv[1], 13, &channel) || channel == 0 ||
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
    config.sta.scan_method = WIFI_FAST_SCAN;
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
           " power=%d disconnects=%" PRIu32 "\n",
           format->name, facts.ap.primary, (int)facts.ap.second, facts.ap.rssi, (int)facts.phymode,
           IP2STR(&facts.ip.ip), took, s_link.disconnects);
    reply_ok("JOIN");
}

/* `LEVEL`: the level at which the joined access point's beacons come now. */
static void command_level(void)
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

/* `RX <run> <port> <delay_ms> <window_ms> <drain_ms>`: count run `run`'s
 * datagrams on `port` until the drain ends, those within the window apart,
 * and echo every probe. Answers once counting started. */
static void command_rx(char **argv, int argc)
{
    unsigned long run, port, delay, window, drain;
    if (argc != 6 || !parse_unsigned(argv[1], UINT32_MAX, &run) ||
        !parse_unsigned(argv[2], 65535, &port) || port == 0 ||
        !parse_unsigned(argv[3], MAX_PHASE_MS, &delay) ||
        !parse_unsigned(argv[4], MAX_PHASE_MS, &window) ||
        !parse_unsigned(argv[5], MAX_PHASE_MS, &drain)) {
        reply_error("RX", "invalid");
        return;
    }
    drain_link();
    if (s_link.state != LINK_UP) {
        reply_error("RX", "no-link");
        return;
    }
    if (s_state == RUN_ACTIVE) {
        take_completion(0);
    }
    if (s_state == RUN_ACTIVE) {
        reply_error("RX", "running");
        return;
    }
    if (s_state == RUN_FAULTED) {
        reply_error("RX", "counter-unconfirmed");
        return;
    }
    /* No counter runs: the last run's completion confirmed its stop. */
    memset(s_seen, 0, sizeof(s_seen));
    memset(&s_counts, 0, sizeof(s_counts));
    memset(s_snaps, 0, sizeof(s_snaps));
    s_counts.first_us = -1;
    s_counts.last_us = -1;
    s_run = (uint32_t)run;
    esp_wifi_clr_rx_statistics(8);
    esp_test_clr_hw_statistics();
    memset(&s_lwip_totals, 0, sizeof(s_lwip_totals));
    if (!lwip_sample(&s_lwip_last)) {
        reply_error("RX", "lwip");
        return;
    }
    s_lwip_ok = true;
    snapshot(&s_snaps[SNAP_RUN_START]);
    s_start_us = s_snaps[SNAP_RUN_START].at_us;
    s_window_start_us = s_start_us + (int64_t)delay * 1000;
    s_window_end_us = s_window_start_us + (int64_t)window * 1000;
    s_end_us = s_window_end_us + (int64_t)drain * 1000;
    if (!start_counting(s_run, (uint16_t)port)) {
        s_state = RUN_NONE;
        reply_error("RX", "start");
        return;
    }
    if (xTaskCreate(run_task, "udp-rx-run", STACK, (void *)(uintptr_t)s_run,
                    TASK_PRIORITY + 1, NULL) != pdPASS) {
        /* The counter runs to the run's end with nobody to confirm it. */
        s_state = RUN_FAULTED;
        reply_error("RX", "task");
        return;
    }
    s_state = RUN_ACTIVE;
    reply_ok("RX");
}

static void print_lwip(const char *span, const snapshot_t *from, const snapshot_t *to)
{
    if (!from->lwip_ok || !to->lwip_ok) {
        printf("@LWIP run=%" PRIu32 " span=%s error=sample\n", s_run, span);
        return;
    }
    const lwip_totals_t *a = &from->lwip, *b = &to->lwip;
    printf("@LWIP run=%" PRIu32 " span=%s link_recv=%" PRIu64 " link_drop=%" PRIu64
           " ip_recv=%" PRIu64 " ip_drop=%" PRIu64 " udp_recv=%" PRIu64 " udp_drop=%" PRIu64
           " udp_memerr=%" PRIu64 "\n",
           s_run, span, b->link_recv - a->link_recv, b->link_drop - a->link_drop,
           b->ip_recv - a->ip_recv, b->ip_drop - a->ip_drop, b->udp_recv - a->udp_recv,
           b->udp_drop - a->udp_drop, b->udp_memerr - a->udp_memerr);
}

static void print_wifi_rx(const char *span, const snapshot_t *from, const snapshot_t *to)
{
    if (from->rx_error != ESP_OK || to->rx_error != ESP_OK) {
        printf("@WIFIRX run=%" PRIu32 " span=%s error=0x%x\n", s_run, span,
               (unsigned)(from->rx_error != ESP_OK ? from->rx_error : to->rx_error));
        return;
    }
    const esp_test_rx_statistics_t *a = &from->rx, *b = &to->rx;
    printf("@WIFIRX run=%" PRIu32 " span=%s tid=0 legacy=%" PRIu32 " legacy_noeb=%" PRIu32
           " ht=%" PRIu32 " ht_noeb=%" PRIu32 " ht_stbc=%" PRIu32 " ht_retry=%" PRIu32
           " su=%" PRIu32 " su_noeb=%" PRIu32 " su_stbc=%" PRIu32 " su_txbf=%" PRIu32
           " su_retry=%" PRIu32 " mu=%" PRIu32 " rx_isr=%" PRIu32 " rx_nblks=%" PRIu32
           " rx_reset_rxbase_cnt=%" PRIu32 " rx_base_null_cnt=%" PRIu32 "\n",
           s_run, span, b->legacy - a->legacy, b->legacy_noeb - a->legacy_noeb, b->ht - a->ht,
           b->ht_noeb - a->ht_noeb, b->ht_stbc - a->ht_stbc, b->ht_retry - a->ht_retry,
           b->su - a->su, b->su_noeb - a->su_noeb, b->su_stbc - a->su_stbc,
           b->su_txbf - a->su_txbf, b->su_retry - a->su_retry, b->mu - a->mu, b->rx_isr - a->rx_isr,
           b->rx_nblks - a->rx_nblks, b->rx_reset_rxbase_cnt - a->rx_reset_rxbase_cnt,
           b->rx_base_null_cnt - a->rx_base_null_cnt);
}

/* The levels of what was received since the run began, which cleared them: the vendor's four of
 * each, whose meaning no header states. The means are in tenths of a dBm. */
static void print_levels(const snapshot_t *at)
{
    if (at->rx_error != ESP_OK) {
        printf("@LEVEL run=%" PRIu32 " span=run error=0x%x\n", s_run, (unsigned)at->rx_error);
        return;
    }
    const esp_test_rx_statistics_t *rx = &at->rx;
    printf("@LEVEL run=%" PRIu32 " span=run tid=0", s_run);
    for (size_t index = 0; index < sizeof(rx->rx_min_rssi); index++) {
        printf(" least%u=%d most%u=%d mean%u=%d", (unsigned)index, rx->rx_min_rssi[index],
               (unsigned)index, rx->rx_max_rssi[index], (unsigned)index,
               (int)(rx->avg_rx_rssi[index] * 10));
    }
    printf("\n");
}

static void print_hw_statistics(void)
{
    const esp_test_hw_rx_statistics_t *hw = &s_hw;
    if (s_hw_error != ESP_OK) {
        printf("@HWRX run=%" PRIu32 " span=window error=0x%x\n", s_run, (unsigned)s_hw_error);
        return;
    }
    printf("@HWRX run=%" PRIu32 " span=window rx_fcs_err=%u rx_abort=%u rx_abort_fcs_pass=%u "
           "nrx_err_pwrdrop=%u rx_samebm_errcnt=%u rx_mpdu=%u rx_end_cnt=%u rx_datasuc=%u "
           "rx_cfo_hz=%d rx_sf=%u rx_other_ucast=%u rx_buf_fullcnt=%u rx_fifo_ovfcnt=%u "
           "rx_tkip_errcnt=%u rx_btblock_err=%u rx_freqhop_err=%u rx_lastunmatch_err=%u "
           "rx_ack_int_cnt=%u rx_rts_int_cnt=%u brx_err_agc=%u brx_err=%u nrx_err=%u "
           "nrx_err_abort=%u nrx_err_agcexit=%u nrx_err_bboff=%u nrx_err_fdm_wdg=%u "
           "nrx_err_restart=%u nrx_err_serv=%u nrx_err_txover=%u nrx_err_unsupport=%u "
           "nrx_htsig_err=%u rxhung_statis=%u txhung_statis=%u rxtxhung=%" PRIu32
           " rxtxpanic=%" PRIu32 "\n",
           s_run, hw->rx_fcs_err, hw->rx_abort, hw->rx_abort_fcs_pass, hw->nrx_err_pwrdrop,
           hw->rx_samebm_errcnt, hw->rx_mpdu, hw->rx_end_cnt, hw->rx_datasuc, hw->rx_cfo_hz,
           hw->rx_sf, hw->rx_other_ucast, hw->rx_buf_fullcnt, hw->rx_fifo_ovfcnt,
           hw->rx_tkip_errcnt, hw->rx_btblock_err, hw->rx_freqhop_err, hw->rx_lastunmatch_err,
           hw->rx_ack_int_cnt, hw->rx_rts_int_cnt, hw->brx_err_agc, hw->brx_err, hw->nrx_err,
           hw->nrx_err_abort, hw->nrx_err_agcexit, hw->nrx_err_bboff, hw->nrx_err_fdm_wdg,
           hw->nrx_err_restart, hw->nrx_err_serv, hw->nrx_err_txover, hw->nrx_err_unsupport,
           hw->nrx_htsig_err, hw->rxhung_statis, hw->txhung_statis, hw->rxtxhung,
           hw->rxtxpanic);
}

/* `REPORT <run>`: once run `run`'s completion confirmed its end, print its
 * counts and the vendor's counters over its window and over the run. */
static void command_report(char **argv, int argc)
{
    unsigned long run;
    if (argc != 2 || !parse_unsigned(argv[1], UINT32_MAX, &run)) {
        reply_error("REPORT", "invalid");
        return;
    }
    if (s_state == RUN_NONE || run != s_run) {
        reply_error("REPORT", "unknown-run");
        return;
    }
    if (s_state == RUN_ACTIVE) {
        int64_t remaining_ms =
            (s_end_us - esp_timer_get_time()) / 1000 + STOP_CONFIRM_MS + 1000;
        take_completion(pdMS_TO_TICKS(remaining_ms > 0 ? remaining_ms : 1));
    }
    if (s_state == RUN_ACTIVE) {
        reply_error("REPORT", "running");
        return;
    }
    if (s_state == RUN_FAULTED) {
        reply_error("REPORT", "counter-unconfirmed");
        return;
    }
    const counts_t *counts = &s_counts;
    uint64_t lost = 0;
    if (counts->any) {
        uint64_t below = counts->highest + 1 < TALLY_CAPACITY ? counts->highest + 1
                                                              : TALLY_CAPACITY;
        lost = below > counts->datagrams ? below - counts->datagrams : 0;
    }
    printf("@RX run=%" PRIu32 " datagrams=%" PRIu64 " bytes=%" PRIu64
           " window_datagrams=%" PRIu64 " window_bytes=%" PRIu64 " lost=%" PRIu64
           " reordered=%" PRIu64 " duplicates=%" PRIu64 " untracked=%" PRIu64 " highest=%" PRId64
           " foreign=%" PRIu64 " echoed=%" PRIu64 " echo_refused=%" PRIu64
           " receive_errors=%" PRIu64 " first_us=%" PRId64 " last_us=%" PRId64
           " window_us=%" PRId64 "\n",
           s_run, counts->datagrams, counts->bytes, counts->window_datagrams,
           counts->window_bytes, lost, counts->reordered, counts->duplicates, counts->untracked,
           counts->any ? (int64_t)counts->highest : (int64_t)-1, counts->foreign, counts->echoed,
           counts->echo_refused, counts->receive_errors, counts->first_us, counts->last_us,
           s_window_end_us - s_window_start_us);
    printf("@SPAN run=%" PRIu32 " window_from_us=%" PRId64 " window_to_us=%" PRId64
           " run_to_us=%" PRId64 "\n",
           s_run, s_snaps[SNAP_WINDOW_START].at_us - s_start_us,
           s_snaps[SNAP_WINDOW_END].at_us - s_start_us,
           s_snaps[SNAP_RUN_END].at_us - s_start_us);
    print_lwip("window", &s_snaps[SNAP_WINDOW_START], &s_snaps[SNAP_WINDOW_END]);
    print_lwip("run", &s_snaps[SNAP_RUN_START], &s_snaps[SNAP_RUN_END]);
    print_wifi_rx("window", &s_snaps[SNAP_WINDOW_START], &s_snaps[SNAP_WINDOW_END]);
    print_wifi_rx("run", &s_snaps[SNAP_RUN_START], &s_snaps[SNAP_RUN_END]);
    print_levels(&s_snaps[SNAP_RUN_END]);
    print_hw_statistics();
    drain_link();
    wifi_ap_record_t ap = { 0 };
    esp_err_t ap_error = s_link.state == LINK_UP ? esp_wifi_sta_get_ap_info(&ap) : ESP_OK;
    if (s_link.state != LINK_UP) {
        printf("@LINK run=%" PRIu32 " state=%s disconnects=%" PRIu32 "\n", s_run,
               link_state_name(s_link.state), s_link.disconnects);
    } else if (ap_error != ESP_OK) {
        printf("@LINK run=%" PRIu32 " state=up error=0x%x\n", s_run, (unsigned)ap_error);
    } else {
        printf("@LINK run=%" PRIu32 " state=up channel=%u second=%d rssi=%d disconnects=%" PRIu32
               "\n",
               s_run, ap.primary, (int)ap.second, ap.rssi, s_link.disconnects);
    }
    reply_ok("REPORT");
}

/* `DUMP`: the vendor's own statistics dump, between `@DUMP begin` and
 * `@DUMP end`; INFO logging only around it. */
static void command_dump(void)
{
    printf("@DUMP begin\n");
    fflush(stdout);
    esp_log_level_set("*", ESP_LOG_INFO);
    esp_err_t error = esp_wifi_statis_dump(WIFI_STATIS_ALL);
    vTaskDelay(pdMS_TO_TICKS(200));
    esp_log_level_set("*", ESP_LOG_WARN);
    fflush(stdout);
    printf("@DUMP end error=0x%x\n", (unsigned)error);
    reply_ok("DUMP");
}

/* The three words inside the Wi-Fi MAC block (`WIFI_MAC`, 0x20104000) that
 * the open driver's register model gives to the PHY and the shared radio:
 * CHANNEL_TX_OFFSET_CONTROL, I2C_TX_RATE_CONTROL, RADIO_INIT_CONTROL
 * (soc/espressif/esp32s31/registers/types/wifi-mac.toml). */
#define WIFI_MAC_BASE 0x20104000u
#define CHANNEL_TX_OFFSET_CONTROL (WIFI_MAC_BASE + 0x400u)
#define I2C_TX_RATE_CONTROL (WIFI_MAC_BASE + 0x48cu)
#define RADIO_INIT_CONTROL (WIFI_MAC_BASE + 0xc24u)

/* `REGS`: the three words, read now. */
static void command_regs(void)
{
    printf("@REGS started=%d channel_tx_offset=0x%08" PRIx32 " i2c_tx_rate=0x%08" PRIx32
           " radio_init=0x%08" PRIx32 "\n",
           s_started ? 1 : 0, REG_READ(CHANNEL_TX_OFFSET_CONTROL), REG_READ(I2C_TX_RATE_CONTROL),
           REG_READ(RADIO_INIT_CONTROL));
    reply_ok("REGS");
}

/* `START <channel> <width>`: start the station without a network, HT only,
 * on `channel`, power save off: the radio running as JOIN starts it, for
 * `REGS` and `TRACK`. `width` is 20 (channel 1-13, no secondary) or 40
 * (channel 5-13, the secondary channel below). */
static void command_start(char **argv, int argc)
{
    unsigned long channel;
    unsigned long width;
    if (argc != 3 || !parse_unsigned(argv[1], 13, &channel) || channel < 1 ||
        !parse_unsigned(argv[2], 40, &width) || !(width == 20 || width == 40) ||
        (width == 40 && channel < 5)) {
        reply_error("START", "invalid");
        return;
    }
    if (s_started) {
        reply_error("START", "started-before");
        return;
    }
    esp_err_t error = esp_wifi_start();
    if (error != ESP_OK) {
        reply_esp_error("START", "start", error);
        return;
    }
    s_started = true;
    if ((error = esp_wifi_set_protocol(WIFI_IF_STA, WIFI_PROTOCOL_11B | WIFI_PROTOCOL_11G |
                                                        WIFI_PROTOCOL_11N)) != ESP_OK) {
        reply_esp_error("START", "set_protocol", error);
        return;
    }
    if ((error = esp_wifi_set_bandwidth(WIFI_IF_STA, width == 40 ? WIFI_BW40 : WIFI_BW20)) !=
        ESP_OK) {
        reply_esp_error("START", "set_bandwidth", error);
        return;
    }
    if ((error = esp_wifi_set_ps(WIFI_PS_NONE)) != ESP_OK) {
        reply_esp_error("START", "set_ps", error);
        return;
    }
    if ((error = esp_wifi_set_channel((uint8_t)channel, width == 40 ? WIFI_SECOND_CHAN_BELOW
                                                                     : WIFI_SECOND_CHAN_NONE)) !=
        ESP_OK) {
        reply_esp_error("START", "set_channel", error);
        return;
    }
    reply_ok("START");
}

/* The calibration the vendor's registration stored, as ESP-IDF keeps it:
 * namespace `phy`, `cal_version` and the `cal_data` blob
 * (`esp_phy_calibration_data_t`, ESP-IDF `components/esp_phy/src/phy_init.c`).
 * Bytes 12..507 of the blob are the library's calibration state and its
 * sum; the rest is not printed. */
#define CAL_FIRST 12
#define CAL_END 508

/* `CAL`: after `START`, print the stored calibration as one `@CAL` line,
 * then erase it with the vendor's call, so that the next boot calibrates
 * in full and stores again. `state=stored version=<v> data=<hex>`, or
 * `state=absent error=<code>`, `state=length length=<n> expected=<n>`,
 * `state=version stored=<v> expected=<v>`: an absent, short or other
 * version's blob is its own answer, never data. */
static void command_cal(void)
{
    if (!s_started) {
        reply_error("CAL", "not-started");
        return;
    }
    nvs_handle_t handle;
    esp_err_t error = nvs_open("phy", NVS_READONLY, &handle);
    if (error != ESP_OK) {
        printf("@CAL state=absent error=0x%x\n", (unsigned)error);
        reply_ok("CAL");
        return;
    }
    uint32_t stored = 0;
    const uint32_t expected = phy_get_rf_cal_version() & ~BIT(16);
    static esp_phy_calibration_data_t data;
    size_t length = 0;
    if ((error = nvs_get_u32(handle, "cal_version", &stored)) != ESP_OK ||
        (error = nvs_get_blob(handle, "cal_data", NULL, &length)) != ESP_OK) {
        printf("@CAL state=absent error=0x%x\n", (unsigned)error);
    } else if (stored != expected) {
        printf("@CAL state=version stored=%" PRIu32 " expected=%" PRIu32 "\n", stored, expected);
    } else if (length != sizeof(data)) {
        printf("@CAL state=length length=%u expected=%u\n", (unsigned)length,
               (unsigned)sizeof(data));
    } else if ((error = nvs_get_blob(handle, "cal_data", &data, &length)) != ESP_OK) {
        printf("@CAL state=absent error=0x%x\n", (unsigned)error);
    } else {
        const uint8_t *bytes = (const uint8_t *)&data;
        printf("@CAL state=stored version=%" PRIu32 " data=", stored);
        for (size_t index = CAL_FIRST; index < CAL_END; index++) {
            printf("%02x", bytes[index]);
        }
        printf("\n");
    }
    nvs_close(handle);
    fflush(stdout);
    if ((error = esp_phy_erase_cal_data_in_nvs()) != ESP_OK) {
        reply_esp_error("CAL", "erase", error);
        return;
    }
    reply_ok("CAL");
}

/* The tracking pass's record the library keeps of its last pass, as
 * ESP-IDF's `components/esp_phy/src/phy_common.c` declares it: the
 * temperatures each child ran at and the children that ran. */
typedef struct {
    int16_t temp_curr;
    int16_t temp_rfpll;
    int16_t temp_wifi_power;
    int16_t temp_bt_power;
    int16_t temp_rxcal;
    int16_t temp_txcal;
    uint16_t flag;
} track_result_t;

extern void phy_param_track_tot(bool en_wifi, bool en_ble_154);
extern const track_result_t *phy_debug_get_track_result(void);
extern uint8_t phy_param[];

/* The record's children (`phy_common.c`'s `RFPLL` to `TXCAL`). */
#define TRACK_RFPLL BIT(0)
#define TRACK_WIFI_POWER BIT(1)
#define TRACK_RXCAL BIT(3)
#define TRACK_TXCAL BIT(4)

/* The calibration tracking's debug policy (SOURCE: libphy
 * `phy_cal_param_track`, Blobray `function-records`, pin
 * `esp32s31/libphy`, +0x1c..+0x30): the threshold both branches compare
 * the temperature's distance from their references with is 30, or the
 * byte at `phy_param+0x1b1` when bit 1 of `phy_param+0x1b0` is set. */
#define TRACK_DEBUG 0x1b0
#define TRACK_DEBUG_THRESHOLD BIT(1)
#define TRACK_THRESHOLD 0x1b1

/* The pass's gate (SOURCE: libphy `phy_param_track_tot`, Blobray
 * `function-records`, pin `esp32s31/libphy`, +0x1c..+0x32): it skips every
 * child when `phy_param+0x17` or `phy_param+0x195` is nonzero. `+0x17` is
 * set by `phy_close_rf` (+0x304) and cleared by `phy_wakeup_init` (+0x200):
 * the RF is closed; `+0x195` is stored by `phy_xpd_tsens` (+0x24) and
 * cleared by `phy_wakeup_init` (+0x204): Blobray `field-accesses`, offsets
 * 23 and 405. */
#define TRACK_GATE_RF_CLOSED 0x17
#define TRACK_GATE_TSENS 0x195

/* `TRACK forced|light`: after `START`, one tracking pass of the vendor's,
 * Wi-Fi's, under the PHY's lock as the library's own timer runs it
 * (`phy_track_pll_timer_callback`): `forced` at the debug policy's
 * threshold 0, so that the common and the transmit branches are due;
 * `light` at the vendor's 30. The policy's bit is cleared after the pass
 * either way, its value at boot. When no modem holds the PHY (the station
 * without a network leaves the RF closed), the pass is framed by
 * `esp_phy_enable(PHY_MODEM_WIFI)` and `esp_phy_disable(PHY_MODEM_WIFI)`,
 * which open the RF (`phy_wakeup_init`) and close it again; a held PHY is
 * left as it is, since the disable would clear the holder's bit. Prints
 * `@TRACK kind=<kind> opened=<0/1> modem=<flag> rf_closed=<byte>
 * tsens=<byte> cycles=<n> micros=<n> rfpll=<0/1> power=<0/1> common=<0/1>
 * transmit=<0/1> temperature=<n>`: whether the command opened the RF, the
 * modem flag and the gate's two bytes as the pass found them, the pass's
 * CPU cycles and microseconds, and the children the library's record
 * names. */
static void command_track(char **argv, int argc)
{
    bool forced;
    if (argc == 2 && strcmp(argv[1], "forced") == 0) {
        forced = true;
    } else if (argc == 2 && strcmp(argv[1], "light") == 0) {
        forced = false;
    } else {
        reply_error("TRACK", "usage");
        return;
    }
    if (!s_started) {
        reply_error("TRACK", "not-started");
        return;
    }
    const bool opened = phy_get_modem_flag() == 0;
    if (opened) {
        esp_phy_enable(PHY_MODEM_WIFI);
    }
    _lock_t lock = phy_get_lock();
    _lock_acquire(&lock);
    const unsigned modem = (unsigned)phy_get_modem_flag();
    const uint8_t rf_closed = phy_param[TRACK_GATE_RF_CLOSED];
    const uint8_t tsens = phy_param[TRACK_GATE_TSENS];
    if (forced) {
        phy_param[TRACK_THRESHOLD] = 0;
        phy_param[TRACK_DEBUG] |= TRACK_DEBUG_THRESHOLD;
    }
    split_clear();
    const int64_t began = esp_timer_get_time();
    const esp_cpu_cycle_count_t first = esp_cpu_get_cycle_count();
    phy_param_track_tot(true, false);
    const esp_cpu_cycle_count_t last = esp_cpu_get_cycle_count();
    const int64_t ended = esp_timer_get_time();
    phy_param[TRACK_DEBUG] &= (uint8_t)~TRACK_DEBUG_THRESHOLD;
    const track_result_t *result = phy_debug_get_track_result();
    const track_result_t taken = result != NULL ? *result : (track_result_t){0};
    _lock_release(&lock);
    if (opened) {
        esp_phy_disable(PHY_MODEM_WIFI);
    }
    if (result == NULL) {
        reply_error("TRACK", "no-record");
        return;
    }
    printf("@TRACK kind=%s opened=%d modem=%u rf_closed=%u tsens=%u cycles=%" PRIu32
           " micros=%" PRId64 " rfpll=%d power=%d common=%d transmit=%d temperature=%d\n",
           forced ? "forced" : "light", opened, modem, rf_closed, tsens,
           (uint32_t)(last - first), ended - began,
           (taken.flag & TRACK_RFPLL) != 0, (taken.flag & TRACK_WIFI_POWER) != 0,
           (taken.flag & TRACK_RXCAL) != 0, (taken.flag & TRACK_TXCAL) != 0, taken.temp_curr);
    split_print();
    reply_ok("TRACK");
}

/* MEASURE: `SPEAK <ms>`: datagrams of 200 octets to the gateway's port 9, one always waiting, for so long. */
static void speaker(void *argument)
{
    static uint8_t octets[200];
    uint32_t sent = 0;
    uint32_t refused = 0;
    int64_t until = esp_timer_get_time() + (int64_t)(uintptr_t)argument * 1000;
    esp_netif_ip_info_t info = { 0 };
    int handle = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (handle >= 0 && esp_netif_get_ip_info(s_netif, &info) == ESP_OK) {
        struct sockaddr_in to = { 0 };
        to.sin_family = AF_INET;
        to.sin_port = htons(9);
        to.sin_addr.s_addr = info.gw.addr;
        while (esp_timer_get_time() < until) {
            if (sendto(handle, octets, sizeof(octets), 0, (struct sockaddr *)&to, sizeof(to)) < 0) {
                refused++;
                vTaskDelay(1);
            } else {
                sent++;
            }
        }
    }
    if (handle >= 0) {
        close(handle);
    }
    printf("@SPOKE sent=%" PRIu32 " refused=%" PRIu32 "\n", sent, refused);
    vTaskDelete(NULL);
}

static void command_speak(char **argv, int argc)
{
    unsigned long millis = 0;
    if (argc != 2 || !parse_unsigned(argv[1], 600000, &millis)) {
        reply_error("SPEAK", "invalid");
        return;
    }
    if (xTaskCreate(speaker, "speaker", 4096, (void *)(uintptr_t)millis, 3, NULL) != pdPASS) {
        reply_error("SPEAK", "task");
        return;
    }
    reply_ok("SPEAK");
}

static void dispatch(char *line)
{
    char *argv[7];
    int argc = 0;
    for (char *token = strtok(line, " "); token != NULL && argc < 7; token = strtok(NULL, " ")) {
        argv[argc++] = token;
    }
    if (argc == 0) {
        return;
    }
    if (strcmp(argv[0], "JOIN") == 0) {
        command_join(argv, argc);
    } else if (strcmp(argv[0], "LEVEL") == 0 && argc == 1) {
        command_level();
    } else if (strcmp(argv[0], "SPEAK") == 0) {
        command_speak(argv, argc);
    } else if (strcmp(argv[0], "RX") == 0) {
        command_rx(argv, argc);
    } else if (strcmp(argv[0], "REPORT") == 0) {
        command_report(argv, argc);
    } else if (strcmp(argv[0], "REGS") == 0 && argc == 1) {
        command_regs();
    } else if (strcmp(argv[0], "START") == 0) {
        command_start(argv, argc);
    } else if (strcmp(argv[0], "CAL") == 0 && argc == 1) {
        command_cal();
    } else if (strcmp(argv[0], "TRACK") == 0) {
        command_track(argv, argc);
    } else if (strcmp(argv[0], "DUMP") == 0 && argc == 1) {
        command_dump();
    } else if (strcmp(argv[0], "SYNC") == 0 && argc == 1) {
        print_ready();
        reply_ok("SYNC");
    } else {
        reply_error(argv[0], "unknown");
    }
}

void app_main(void)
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
    s_completions = xQueueCreate(1, sizeof(completion_t));
    ESP_ERROR_CHECK(s_completions != NULL ? ESP_OK : ESP_ERR_NO_MEM);
#if !defined(OER_UDP_RX_FAST)
    s_receiver_ends = xQueueCreate(1, sizeof(uint32_t));
    ESP_ERROR_CHECK(s_receiver_ends != NULL ? ESP_OK : ESP_ERR_NO_MEM);
#endif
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
    ESP_LOGW(TAG, "ready; the radio starts on JOIN");
    print_ready();
    fflush(stdout);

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
            dispatch(line);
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

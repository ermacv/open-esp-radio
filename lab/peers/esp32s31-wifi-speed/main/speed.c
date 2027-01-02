/*
 * What the vendor's station carries: UDP and TCP, each way, for so long, and how busy its two harts were.
 *
 * The vendor's station and IP stack join the network that a run generated (station.h). Each command of speed begins one
 * measurement, which a task of its own makes, and REPORT waits for its end. Meanwhile, and always, the program echoes
 * datagrams and streams on port 7, as the open station's images do. See README.md.
 */

#include <errno.h>
#include <inttypes.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/task.h"
#include "lwip/sockets.h"
#include "sdkconfig.h"
#include "station.h"

#define PROTOCOL_VERSION 1
#define ECHO_PORT 7
#define PORT 5001
/* The priority of the SDK's iperf example for what sends and receives. */
#define TASK_PRIORITY 4
#define STACK 4096
#define DATAGRAM 1472
/* One write of a stream: the SDK's example for this chip (CONFIG_IPERF_DEF_TCP_TX_BUFFER_LEN). */
#define WRITTEN 2880
#define READ 16384
#define MAX_MS 600000
#define MAX_KBIT_PER_S 1000000
/* How long a measurement waits for its first octet or its peer, and how long behind its end REPORT does. */
#define FIRST_MS 10000
#define BEHIND_MS 15000

typedef enum { UDP_IN, UDP_OUT, UDP_BOTH, TCP_IN, TCP_OUT } way_t;
static const char *const WAYS[] = { "udp-in", "udp-out", "udp-both", "tcp-in", "tcp-out" };

typedef struct {
    way_t way;
    uint32_t ms;
    /* To whom datagrams go, and how many thousand bits a second of their texts; as many as the stack takes where it is 0. */
    struct sockaddr_in peer;
    uint32_t kbit_per_s;
} asked_t;

typedef struct {
    /* The name of the call that failed, and its errno; none where all went. */
    const char *failed;
    int error;
    uint64_t datagrams, octets;
    /* Of a measurement both ways, those that came. */
    uint64_t came, came_octets;
    /* The number behind the highest that came: the first four octets of a datagram. */
    uint32_t next;
    /* Of the datagrams to send, how often the stack had no memory for one. */
    uint32_t refused;
    int64_t us;
    /* How long each hart ran its idle task of it. */
    int64_t idle_us[portNUM_PROCESSORS];
} told_t;

/* The console's: whether a measurement runs. */
static bool s_runs;
static asked_t s_asked;
/* Its end, from its task to the console. */
static QueueHandle_t s_ends;
/* The measurement's alone, and the echoes' each. */
static uint8_t s_octets[READ];

/* The window of one measurement. */
typedef struct {
    int64_t begun;
    int64_t idle[portNUM_PROCESSORS];
} window_t;

static window_t window_begins(void)
{
    window_t window = { .begun = esp_timer_get_time() };
    for (int hart = 0; hart < portNUM_PROCESSORS; hart++) {
        window.idle[hart] = ulTaskGetIdleRunTimeCounterForCore(hart);
    }
    return window;
}

static void window_ends(const window_t *window, told_t *told)
{
    told->us = esp_timer_get_time() - window->begun;
    for (int hart = 0; hart < portNUM_PROCESSORS; hart++) {
        /* The counter has 32 bits of microseconds. */
        told->idle_us[hart] =
            (uint32_t)(ulTaskGetIdleRunTimeCounterForCore(hart) - (uint32_t)window->idle[hart]);
    }
}

static told_t failed(const char *call)
{
    return (told_t){ .failed = call, .error = errno };
}

static bool waits_at_most(int descriptor, uint32_t ms)
{
    struct timeval limit = { .tv_sec = ms / 1000, .tv_usec = (ms % 1000) * 1000 };
    return setsockopt(descriptor, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof(limit)) == 0;
}

static int bound(int kind, uint16_t port)
{
    int descriptor = socket(AF_INET, kind, 0);
    struct sockaddr_in own = { .sin_family = AF_INET, .sin_port = htons(port) };
    int reuse = 1;
    if (descriptor < 0 ||
        setsockopt(descriptor, SOL_SOCKET, SO_REUSEADDR, &reuse, sizeof(reuse)) != 0 ||
        bind(descriptor, (struct sockaddr *)&own, sizeof(own)) != 0) {
        int error = errno;
        if (descriptor >= 0) {
            close(descriptor);
        }
        errno = error;
        return -1;
    }
    return descriptor;
}

static uint32_t number_of(const uint8_t *octets)
{
    return (uint32_t)octets[0] << 24 | (uint32_t)octets[1] << 16 | (uint32_t)octets[2] << 8 |
           octets[3];
}

/* Datagrams for `ms` from the first. */
static told_t udp_in(const asked_t *asked)
{
    int descriptor = bound(SOCK_DGRAM, PORT);
    if (descriptor < 0) {
        return failed("bind");
    }
    told_t told = { 0 };
    window_t window = { 0 };
    int64_t ends = 0;
    waits_at_most(descriptor, FIRST_MS);
    for (;;) {
        int length = recv(descriptor, s_octets, sizeof(s_octets), 0);
        if (length < 0 && (told.datagrams == 0 || errno != EWOULDBLOCK)) {
            told = failed("recv");
            break;
        }
        int64_t now = esp_timer_get_time();
        if (length >= 4) {
            if (told.datagrams == 0) {
                window = window_begins();
                ends = window.begun + (int64_t)asked->ms * 1000;
                waits_at_most(descriptor, 100);
            }
            told.datagrams++;
            told.octets += length;
            uint32_t next = number_of(s_octets) + 1;
            told.next = next > told.next ? next : told.next;
        }
        if (told.datagrams != 0 && now >= ends) {
            window_ends(&window, &told);
            break;
        }
    }
    close(descriptor);
    return told;
}

/* Datagrams to the peer for `ms`, those of a pace each in its turn: one that the stack has no memory for is sent again a
 * tick later. */
static told_t sends(int descriptor, const asked_t *asked)
{
    told_t told = { 0 };
    memset(s_octets, 0, DATAGRAM);
    window_t window = window_begins();
    int64_t ends = window.begun + (int64_t)asked->ms * 1000;
    for (int64_t now = window.begun; now < ends; now = esp_timer_get_time()) {
        /* Microseconds by thousands of bits a second are thousandths of a bit. */
        uint64_t due = (uint64_t)(now - window.begun) * asked->kbit_per_s / (DATAGRAM * 8 * 1000);
        if (asked->kbit_per_s != 0 && told.datagrams > due) {
            vTaskDelay(1);
            continue;
        }
        uint32_t number = told.next;
        s_octets[0] = number >> 24;
        s_octets[1] = number >> 16;
        s_octets[2] = number >> 8;
        s_octets[3] = number;
        int length = sendto(descriptor, s_octets, DATAGRAM, 0, (const struct sockaddr *)&asked->peer,
                            sizeof(asked->peer));
        if (length == DATAGRAM) {
            told.next++;
            told.datagrams++;
            told.octets += length;
        } else if (errno == ENOMEM) {
            told.refused++;
            vTaskDelay(1);
        } else {
            return failed("sendto");
        }
    }
    window_ends(&window, &told);
    return told;
}

static told_t udp_out(const asked_t *asked)
{
    int descriptor = bound(SOCK_DGRAM, PORT);
    if (descriptor < 0) {
        return failed("bind");
    }
    told_t told = sends(descriptor, asked);
    close(descriptor);
    return told;
}

/* What counts beside a sender, on its socket: it ends once the sender did and nothing came for a tenth of a second. */
typedef struct {
    int descriptor;
    atomic_bool over;
    uint64_t datagrams, octets;
    TaskHandle_t sender;
} beside_t;

static void counts(void *argument)
{
    beside_t *beside = argument;
    static uint8_t text[DATAGRAM];
    for (;;) {
        int length = recv(beside->descriptor, text, sizeof(text), 0);
        if (length > 0 && !atomic_load(&beside->over)) {
            beside->datagrams++;
            beside->octets += length;
        } else if (length < 0 && atomic_load(&beside->over)) {
            break;
        }
    }
    xTaskNotifyGive(beside->sender);
    vTaskDelete(NULL);
}

/* Datagrams to the peer for `ms`, and those that come meanwhile. */
static told_t udp_both(const asked_t *asked)
{
    static beside_t beside;
    int descriptor = bound(SOCK_DGRAM, PORT);
    if (descriptor < 0) {
        return failed("bind");
    }
    waits_at_most(descriptor, 100);
    beside.descriptor = descriptor;
    atomic_store(&beside.over, false);
    beside.datagrams = 0;
    beside.octets = 0;
    beside.sender = xTaskGetCurrentTaskHandle();
    told_t told;
    if (xTaskCreate(counts, "counts", STACK, &beside, TASK_PRIORITY, NULL) != pdPASS) {
        errno = ENOMEM;
        told = failed("counts");
    } else {
        told = sends(descriptor, asked);
        atomic_store(&beside.over, true);
        ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
        told.came = beside.datagrams;
        told.came_octets = beside.octets;
    }
    close(descriptor);
    return told;
}

/* The one connection that the host makes. */
static int accepted(const char **call)
{
    int listener = bound(SOCK_STREAM, PORT);
    if (listener < 0) {
        *call = "bind";
        return -1;
    }
    int peer = -1;
    if (listen(listener, 1) != 0) {
        *call = "listen";
    } else if (!waits_at_most(listener, FIRST_MS)) {
        *call = "setsockopt";
    } else if ((peer = accept(listener, NULL, NULL)) < 0) {
        *call = "accept";
    }
    int error = errno;
    close(listener);
    errno = error;
    return peer;
}

/* What the host sends until it ends the stream. */
static told_t tcp_in(void)
{
    const char *call = NULL;
    int peer = accepted(&call);
    if (peer < 0) {
        return failed(call);
    }
    told_t told = { 0 };
    waits_at_most(peer, FIRST_MS);
    window_t window = window_begins();
    for (;;) {
        int length = recv(peer, s_octets, sizeof(s_octets), 0);
        if (length < 0) {
            told = failed("recv");
            break;
        }
        if (length == 0) {
            window_ends(&window, &told);
            break;
        }
        told.octets += length;
    }
    close(peer);
    return told;
}

/* As much as the stack takes, for `ms`, and then the stream's end. */
static told_t tcp_out(const asked_t *asked)
{
    const char *call = NULL;
    int peer = accepted(&call);
    if (peer < 0) {
        return failed(call);
    }
    told_t told = { 0 };
    memset(s_octets, 0, WRITTEN);
    window_t window = window_begins();
    int64_t ends = window.begun + (int64_t)asked->ms * 1000;
    while (esp_timer_get_time() < ends) {
        int length = send(peer, s_octets, WRITTEN, 0);
        if (length < 0) {
            told = failed("send");
            close(peer);
            return told;
        }
        told.octets += length;
    }
    window_ends(&window, &told);
    shutdown(peer, SHUT_WR);
    /* The host closes once it has all. */
    waits_at_most(peer, FIRST_MS);
    while (recv(peer, s_octets, sizeof(s_octets), 0) > 0) {
    }
    close(peer);
    return told;
}

static void measures(void *argument)
{
    (void)argument;
    told_t told = { 0 };
    switch (s_asked.way) {
    case UDP_IN:
        told = udp_in(&s_asked);
        break;
    case UDP_OUT:
        told = udp_out(&s_asked);
        break;
    case UDP_BOTH:
        told = udp_both(&s_asked);
        break;
    case TCP_IN:
        told = tcp_in();
        break;
    case TCP_OUT:
        told = tcp_out(&s_asked);
        break;
    }
    xQueueSend(s_ends, &told, portMAX_DELAY);
    vTaskDelete(NULL);
}

static void echoes_datagrams(void *argument)
{
    (void)argument;
    static uint8_t text[DATAGRAM];
    int descriptor = bound(SOCK_DGRAM, ECHO_PORT);
    for (;;) {
        struct sockaddr_in from;
        socklen_t length = sizeof(from);
        int octets = recvfrom(descriptor, text, sizeof(text), 0, (struct sockaddr *)&from, &length);
        if (octets >= 0) {
            sendto(descriptor, text, octets, 0, (struct sockaddr *)&from, length);
        } else {
            vTaskDelay(1);
        }
    }
}

/* One connection at a time. */
static void echoes_a_stream(void *argument)
{
    (void)argument;
    static uint8_t text[DATAGRAM];
    int listener = bound(SOCK_STREAM, ECHO_PORT);
    listen(listener, 1);
    for (;;) {
        int peer = accept(listener, NULL, NULL);
        if (peer < 0) {
            vTaskDelay(1);
            continue;
        }
        int undelayed = 1;
        setsockopt(peer, IPPROTO_TCP, TCP_NODELAY, &undelayed, sizeof(undelayed));
        int octets;
        while ((octets = recv(peer, text, sizeof(text), 0)) > 0) {
            if (send(peer, text, octets, 0) != octets) {
                break;
            }
        }
        close(peer);
    }
}

static void print_ready(void)
{
    printf("@READY protocol=%d target=%s app=wifi-speed window=%d\n", PROTOCOL_VERSION,
           CONFIG_IDF_TARGET, CONFIG_ESP_WIFI_RX_BA_WIN);
    print_address();
}

/* `GO <way> <ms> [<address> <port> [<kbit/s>]]`: begin a measurement; datagrams to send name their host, and their pace where
 * they have one. */
static void command_go(char **argv, int argc)
{
    unsigned long ms;
    unsigned long port = 0;
    unsigned long pace = 0;
    asked_t asked = { .peer = { .sin_family = AF_INET } };
    size_t way = 0;
    while (argc > 1 && way < sizeof(WAYS) / sizeof(WAYS[0]) && strcmp(argv[1], WAYS[way]) != 0) {
        way++;
    }
    bool out = way == UDP_OUT || way == UDP_BOTH;
    if (way == sizeof(WAYS) / sizeof(WAYS[0]) || (out ? argc != 5 && argc != 6 : argc != 3) ||
        !parse_unsigned(argv[2], MAX_MS, &ms) || ms == 0 ||
        (out && (inet_aton(argv[3], &asked.peer.sin_addr) == 0 ||
                 !parse_unsigned(argv[4], UINT16_MAX, &port) || port == 0)) ||
        (argc == 6 && !parse_unsigned(argv[5], MAX_KBIT_PER_S, &pace))) {
        reply_error("GO", "invalid");
        return;
    }
    drain_link();
    if (s_link.state != LINK_UP) {
        reply_error("GO", "no-link");
        return;
    }
    if (s_runs) {
        reply_error("GO", "running");
        return;
    }
    asked.way = way;
    asked.ms = ms;
    asked.peer.sin_port = htons(port);
    asked.kbit_per_s = pace;
    s_asked = asked;
    if (xTaskCreate(measures, "measures", STACK, NULL, TASK_PRIORITY, NULL) != pdPASS) {
        reply_error("GO", "no-task");
        return;
    }
    s_runs = true;
    reply_ok("GO");
}

/* `REPORT`: wait for the end of the measurement and print what it told. */
static void command_report(void)
{
    if (!s_runs) {
        reply_error("REPORT", "nothing-runs");
        return;
    }
    told_t told;
    if (xQueueReceive(s_ends, &told, pdMS_TO_TICKS(s_asked.ms + BEHIND_MS)) != pdTRUE) {
        reply_error("REPORT", "running");
        return;
    }
    s_runs = false;
    drain_link();
    printf("@LINK state=%s disconnects=%" PRIu32 "\n", link_state_name(s_link.state),
           s_link.disconnects);
    if (told.failed != NULL) {
        printf("@ERR REPORT %s errno=%d\n", told.failed, told.error);
        fflush(stdout);
        return;
    }
    printf("@MOVED way=%s datagrams=%" PRIu64 " octets=%" PRIu64 " next=%" PRIu32
           " refused=%" PRIu32 " came=%" PRIu64 " came_octets=%" PRIu64 " us=%" PRId64,
           WAYS[s_asked.way], told.datagrams, told.octets, told.next, told.refused, told.came,
           told.came_octets, told.us);
    for (int hart = 0; hart < portNUM_PROCESSORS; hart++) {
        printf(" idle%d_us=%" PRId64, hart, told.idle_us[hart]);
    }
    printf("\n");
    reply_ok("REPORT");
}

static void dispatch(char **argv, int argc)
{
    if (strcmp(argv[0], "JOIN") == 0) {
        command_join(argv, argc);
    } else if (strcmp(argv[0], "LEVEL") == 0 && argc == 1) {
        command_level();
    } else if (strcmp(argv[0], "GO") == 0) {
        command_go(argv, argc);
    } else if (strcmp(argv[0], "REPORT") == 0 && argc == 1) {
        command_report();
    } else if (strcmp(argv[0], "SYNC") == 0 && argc == 1) {
        print_ready();
        reply_ok("SYNC");
    } else {
        reply_error(argv[0], "unknown");
    }
}

void app_main(void)
{
    s_ends = xQueueCreate(1, sizeof(told_t));
    ESP_ERROR_CHECK(s_ends != NULL ? ESP_OK : ESP_ERR_NO_MEM);
    station_begin();
    BaseType_t datagrams =
        xTaskCreate(echoes_datagrams, "echoes-udp", STACK, NULL, TASK_PRIORITY, NULL);
    BaseType_t stream = xTaskCreate(echoes_a_stream, "echoes-tcp", STACK, NULL, TASK_PRIORITY, NULL);
    ESP_ERROR_CHECK(datagrams == pdPASS && stream == pdPASS ? ESP_OK : ESP_ERR_NO_MEM);
    print_ready();
    fflush(stdout);
    station_serve(dispatch);
}

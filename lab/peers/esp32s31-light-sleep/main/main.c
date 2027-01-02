// The vendor's own light sleep on a board, and the words that his functions gave the PMU for it. It waits for a word
// over USB and sleeps at none by itself; it ends by the RTC watchdog, and the next start tells the record.
//   go <times> <ms>   sleep so often, so long; with none it only ends
//   tell              the record
#include <stdint.h>
#include <stdio.h>
#include <stdbool.h>
#include <string.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "driver/usb_serial_jtag.h"
#include "driver/usb_serial_jtag_vfs.h"
#include "esp_attr.h"
#include "esp_psram.h"
#include "esp_rom_sys.h"
#include "esp_sleep.h"
#include "esp_timer.h"
#include "hal/rwdt_ll.h"
#include "hal/wdt_hal.h"
#include "sdkconfig.h"
#include "soc/reg_base.h"
#include "soc/rtc.h"

#define WORDS 140
#define MARK 0x76736c72u
// Of the slow clock; the chip doubles the first stage's.
#define HOLD 1000000u

// How far the last sleep came.
enum { NOTHING, ASKED, WOKE, BACK, THROUGH };

static RTC_NOINIT_ATTR struct {
    uint32_t mark, times, begun, step, refused, timer, other, causes;
    uint32_t least_us, most_us;
    uint32_t before[WORDS], behind[WORDS];
} kept;

static wdt_hal_context_t watchdog = RWDT_HAL_CONTEXT_DEFAULT();

static void arm(void)
{
    wdt_hal_init(&watchdog, WDT_RWDT, 0, false);
    wdt_hal_write_protect_disable(&watchdog);
    wdt_hal_config_stage(&watchdog, WDT_STAGE0, HOLD, WDT_STAGE_ACTION_RESET_RTC);
    rwdt_ll_set_pause_in_sleep_en(watchdog.rwdt_dev, false);
    wdt_hal_enable(&watchdog);
    wdt_hal_write_protect_enable(&watchdog);
}

static void feed(void)
{
    wdt_hal_write_protect_disable(&watchdog);
    wdt_hal_feed(&watchdog);
    wdt_hal_write_protect_enable(&watchdog);
}

uint32_t __real_pmu_sleep_start(uint32_t wake, uint32_t reject, uint32_t mem, bool dslp);

static IRAM_ATTR void copy(uint32_t *to)
{
    for (int at = 0; at < WORDS; at++) {
        to[at] = ((volatile uint32_t *)DR_REG_PMU_BASE)[at];
    }
}

IRAM_ATTR uint32_t __wrap_pmu_sleep_start(uint32_t wake, uint32_t reject, uint32_t mem, bool dslp)
{
    bool first = kept.begun == 1;
    if (first) {
        copy(kept.before);
    }
    kept.step = ASKED;
    uint32_t refused = __real_pmu_sleep_start(wake, reject, mem, dslp);
    kept.step = WOKE;
    if (first) {
        copy(kept.behind);
    }
    return refused;
}

#if CONFIG_SPIRAM
// A pattern in the PSRAM, which has to outlive the sleeps: written through the cache and read behind its invalidation.
static EXT_RAM_BSS_ATTR uint32_t pattern[65536];
static uint32_t wrong;
#endif

static void tell(void)
{
    printf("RECORD mark=%d reset=%#x harts=%s times=%lu begun=%lu step=%lu timer=%lu refused=%lu other=%lu causes=%08lx least_us=%lu most_us=%lu\n",
           kept.mark == MARK, (unsigned)esp_rom_get_reset_reason(0),
#if CONFIG_PM_ESP_SLEEP_POWER_DOWN_CPU
           "off",
#else
           "on",
#endif
           kept.times, kept.begun, kept.step, kept.timer, kept.refused, kept.other, kept.causes, kept.least_us, kept.most_us);
    for (int at = 0; at < WORDS; at += 4) {
        printf("PMU %03x before %08lx %08lx %08lx %08lx behind %08lx %08lx %08lx %08lx\n", at * 4,
               kept.before[at], kept.before[at + 1], kept.before[at + 2], kept.before[at + 3],
               kept.behind[at], kept.behind[at + 1], kept.behind[at + 2], kept.behind[at + 3]);
    }
    printf("TOLD\n");
}

static void go(uint32_t times, uint32_t ms)
{
    printf("GOING %lu %lu\n", times, ms);
    fflush(stdout);
    vTaskDelay(pdMS_TO_TICKS(300));
    memset(&kept, 0, sizeof kept);
    kept.mark = MARK;
    kept.times = times;
    kept.least_us = UINT32_MAX;
#if CONFIG_SPIRAM
    // More than the data cache holds, so that it is read from the chip itself.
    for (uint32_t at = 0; at < 65536; at++) {
        pattern[at] = at * 2654435761u;
    }
#endif
    arm();
    for (uint32_t at = 0; at < times; at++) {
        feed();
        kept.begun++;
        kept.step = NOTHING;
        esp_sleep_enable_timer_wakeup(ms * 1000ULL);
        int64_t from = esp_timer_get_time();
        esp_err_t result = esp_light_sleep_start();
        uint32_t took = (uint32_t)(esp_timer_get_time() - from);
        kept.step = BACK;
        if (result != ESP_OK) {
            kept.refused++;
            continue;
        }
        kept.causes = esp_sleep_get_wakeup_causes();
        if (kept.causes & BIT(ESP_SLEEP_WAKEUP_TIMER)) {
            kept.timer++;
        } else {
            kept.other++;
        }
        kept.least_us = took < kept.least_us ? took : kept.least_us;
        kept.most_us = took > kept.most_us ? took : kept.most_us;
    }
#if CONFIG_SPIRAM
    for (uint32_t at = 0; at < 65536; at++) {
        wrong += pattern[at] != at * 2654435761u;
    }
    kept.other = wrong;
    kept.causes = esp_psram_get_size();
#endif
    kept.step = THROUGH;
    feed();
    // Whether USB lives behind the sleeps is seen by this line; the end is the watchdog's.
    for (;;) {
        printf("THROUGH\n");
        vTaskDelay(pdMS_TO_TICKS(1000));
    }
}

void app_main(void)
{
    usb_serial_jtag_driver_config_t console = USB_SERIAL_JTAG_DRIVER_CONFIG_DEFAULT();
    ESP_ERROR_CHECK(usb_serial_jtag_driver_install(&console));
    usb_serial_jtag_vfs_use_driver();
#if CONFIG_PM_ESP_SLEEP_POWER_DOWN_CPU
    // Without it his sleep keeps the harts powered, whatever the option says (`cpu_domain_pd_allowed`).
    ESP_ERROR_CHECK(esp_sleep_cpu_retention_init());
#endif
    setvbuf(stdin, NULL, _IONBF, 0);
    char line[32];
    size_t length = 0;
    printf("READY\n");
    for (;;) {
        int character = getchar();
        if (character == EOF) {
            vTaskDelay(1);
            continue;
        }
        if (character != '\n') {
            if (length < sizeof line - 1) {
                line[length++] = (char)character;
            }
            continue;
        }
        line[length] = 0;
        length = 0;
        unsigned long times, ms;
        if (sscanf(line, "go %lu %lu", &times, &ms) == 2) {
            go(times, ms);
        } else if (strcmp(line, "tell") == 0) {
            tell();
        }
    }
}

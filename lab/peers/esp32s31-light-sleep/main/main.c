// The vendor's own light sleep on a board, and the words that his functions gave the PMU for it.
#include <stdint.h>
#include <stdio.h>
#include <stdbool.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_attr.h"
#include "esp_sleep.h"
#include "esp_timer.h"
#include "esp_system.h"
#include "soc/reg_base.h"

#define TIMES 100
#define WORDS 140
#define MARK 0x76736c70u

// Kept over a reset, so that a start behind a sleep without an end tells it.
static RTC_NOINIT_ATTR struct {
    uint32_t mark, begun, ended, refused, timer, other, causes;
    uint32_t least_us, most_us;
    uint32_t before[WORDS], behind[WORDS];
} kept;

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
    uint32_t refused = __real_pmu_sleep_start(wake, reject, mem, dslp);
    if (first) {
        copy(kept.behind);
    }
    return refused;
}

static void tell(void)
{
    printf("SLEEPS begun=%lu ended=%lu timer=%lu refused=%lu other=%lu causes=%08lx least_us=%lu most_us=%lu reset=%d\n",
           kept.begun, kept.ended, kept.timer, kept.refused, kept.other, kept.causes, kept.least_us, kept.most_us,
           (int)esp_reset_reason());
    for (int at = 0; at < WORDS; at += 4) {
        printf("PMU %03x before %08lx %08lx %08lx %08lx behind %08lx %08lx %08lx %08lx\n", at * 4,
               kept.before[at], kept.before[at + 1], kept.before[at + 2], kept.before[at + 3],
               kept.behind[at], kept.behind[at + 1], kept.behind[at + 2], kept.behind[at + 3]);
    }
}

void app_main(void)
{
    bool anew = esp_reset_reason() == ESP_RST_POWERON || esp_reset_reason() == ESP_RST_USB || kept.mark != MARK;
    if (anew) {
        vTaskDelay(pdMS_TO_TICKS(2000));
        printf("GOING\n");
        vTaskDelay(pdMS_TO_TICKS(500));
        __builtin_memset(&kept, 0, sizeof kept);
        kept.mark = MARK;
        kept.least_us = UINT32_MAX;
        for (int at = 0; at < TIMES; at++) {
            kept.begun++;
            esp_sleep_enable_timer_wakeup(1000000);
            int64_t from = esp_timer_get_time();
            esp_err_t result = esp_light_sleep_start();
            uint32_t took = (uint32_t)(esp_timer_get_time() - from);
            kept.ended++;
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
    }
    for (;;) {
        tell();
        printf("OER-RESULT: %s light-sleep-peer\n", kept.timer == TIMES ? "pass" : "fail");
        vTaskDelay(pdMS_TO_TICKS(3000));
    }
}

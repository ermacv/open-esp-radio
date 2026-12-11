/*
 * The vendor tracking pass by its procedures, counted by the link's
 * `--wrap` (main/CMakeLists.txt).
 *
 * What a wrap reaches: a reference the link resolves, that is a call from
 * one object of the image to a symbol another object or the ROM's linker
 * script defines. It does not reach a call inside one object (resolved by
 * the assembler) nor a call inside the ROM (fixed code).
 * SOURCE: pinned libphy (`llvm-nm` of the archive's members): the four
 * procedures are each undefined in `phy_track.o`, which defines
 * `phy_param_track_tot`; `phy_dcode_cal_init`, `phy_pbus_force_test` and
 * `phy_rxdc_est_min` are ROM symbols (`esp32s31.rom.phy.ld`), referenced
 * from `phy_track.o`, `phy_rx_gain.o`, `phy_rx_cal.o` and `phy_tx_cal.o`.
 * The bus's four transactions (`phy_i2c_readReg`, `phy_i2c_writeReg` and
 * their `_Mask` forms) and `phy_write_gain_mem` are ROM symbols referenced
 * from the archive too.
 * `phy_dc_iq_est` and the SAR's readers have no caller in the archive:
 * only the ROM calls them, so no wrap counts them, and the force tests
 * the ROM's own procedures make are not counted either.
 *
 * Each wrapper passes the eight argument registers through and returns
 * a0 and a1: the wrapped functions take at most eight integer arguments
 * (none is known to take more; not established for each). A procedure's
 * time includes the procedures it calls; a leaf is counted under the
 * innermost procedure running, or outside all four.
 */
#include "split.h"

#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>

#include "esp_attr.h"
#include "esp_cpu.h"

enum { DCODE, RX_GAIN, TX_DC, TX_GAIN, PROCEDURES, OUTSIDE = PROCEDURES };
enum { FORCE_TEST, RXDC_MIN, BUS, GAIN_MEMORY, LEAVES };

static const char *const PROCEDURE_NAMES[PROCEDURES + 1] = {"dcode", "rx_gain", "tx_dc",
                                                            "tx_gain", "outside"};
static const char *const LEAF_NAMES[LEAVES] = {"force", "rxdc_min", "bus", "gain_mem"};

typedef struct {
    uint32_t calls;
    uint32_t cycles;
    uint32_t least;
    uint32_t most;
} tally_t;

static tally_t s_procedures[PROCEDURES];
static tally_t s_leaves[PROCEDURES + 1][LEAVES];
static int s_current = OUTSIDE;

void split_clear(void)
{
    for (int procedure = 0; procedure <= PROCEDURES; procedure++) {
        if (procedure < PROCEDURES) {
            s_procedures[procedure] = (tally_t){0};
        }
        for (int leaf = 0; leaf < LEAVES; leaf++) {
            s_leaves[procedure][leaf] = (tally_t){0};
        }
    }
    s_current = OUTSIDE;
}

void split_print(void)
{
    printf("@SPLIT");
    for (int procedure = 0; procedure <= PROCEDURES; procedure++) {
        if (procedure < PROCEDURES) {
            printf(" %s=%" PRIu32 "/%" PRIu32, PROCEDURE_NAMES[procedure],
                   s_procedures[procedure].calls, s_procedures[procedure].cycles);
        }
        for (int leaf = 0; leaf < LEAVES; leaf++) {
            const tally_t *tally = &s_leaves[procedure][leaf];
            if (tally->calls != 0) {
                printf(" %s.%s=%" PRIu32 "/%" PRIu32 "/%" PRIu32 "/%" PRIu32,
                       PROCEDURE_NAMES[procedure], LEAF_NAMES[leaf], tally->calls, tally->cycles,
                       tally->least, tally->most);
            }
        }
    }
    printf("\n");
}

#define ARGS uint32_t a0, uint32_t a1, uint32_t a2, uint32_t a3, uint32_t a4, uint32_t a5, \
             uint32_t a6, uint32_t a7
#define PASS a0, a1, a2, a3, a4, a5, a6, a7

static IRAM_ATTR void add(tally_t *tally, esp_cpu_cycle_count_t first)
{
    const uint32_t cycles = (uint32_t)(esp_cpu_get_cycle_count() - first);
    tally->least = tally->calls == 0 || cycles < tally->least ? cycles : tally->least;
    tally->most = cycles > tally->most ? cycles : tally->most;
    tally->calls++;
    tally->cycles += cycles;
}

#define PROCEDURE(symbol, index)                                         \
    extern uint64_t __real_##symbol(ARGS);                              \
    IRAM_ATTR uint64_t __wrap_##symbol(ARGS)                            \
    {                                                                   \
        const int outer = s_current;                                    \
        s_current = (index);                                            \
        const esp_cpu_cycle_count_t first = esp_cpu_get_cycle_count();  \
        const uint64_t result = __real_##symbol(PASS);                  \
        add(&s_procedures[(index)], first);                             \
        s_current = outer;                                              \
        return result;                                                  \
    }

#define LEAF(symbol, index)                                             \
    extern uint64_t __real_##symbol(ARGS);                              \
    IRAM_ATTR uint64_t __wrap_##symbol(ARGS)                            \
    {                                                                   \
        const esp_cpu_cycle_count_t first = esp_cpu_get_cycle_count();  \
        const uint64_t result = __real_##symbol(PASS);                  \
        add(&s_leaves[s_current][(index)], first);                      \
        return result;                                                  \
    }

PROCEDURE(phy_dcode_cal_init, DCODE)
PROCEDURE(phy_set_rx_gain_table, RX_GAIN)
PROCEDURE(phy_txdc_cal_pwdet_init, TX_DC)
PROCEDURE(phy_wifi_set_tx_gain_new, TX_GAIN)
LEAF(phy_pbus_force_test, FORCE_TEST)
LEAF(phy_rxdc_est_min, RXDC_MIN)
LEAF(phy_i2c_readReg, BUS)
LEAF(phy_i2c_writeReg, BUS)
LEAF(phy_i2c_readReg_Mask, BUS)
LEAF(phy_i2c_writeReg_Mask, BUS)
LEAF(phy_write_gain_mem, GAIN_MEMORY)

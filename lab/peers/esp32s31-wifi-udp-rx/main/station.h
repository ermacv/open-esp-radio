/*
 * What the vendor's programs of the stand have in common: a station of the vendor's that joins the network a run
 * generated, and the console whose lines ask it to. One task, the console's, owns the link and answers the lines; every
 * line of an answer starts with '@'.
 */
#pragma once

#include <stdbool.h>

#include "esp_err.h"
#include "link.h"

/* The link's state: only the console's task touches it. */
extern link_t s_link;
/* The radio was started, by a JOIN or by the program. */
extern bool s_started;

void reply_error(const char *command, const char *reason);
void reply_esp_error(const char *command, const char *call, esp_err_t error);
void reply_ok(const char *command);
/* `@ADDR <the station's address>`. */
void print_address(void);

bool parse_unsigned(const char *text, unsigned long maximum, unsigned long *value);

const char *link_state_name(link_state_t state);
/* Apply every pending link event. */
void drain_link(void);

void command_join(char **argv, int argc);
void command_level(void);

/* The console, the store that the PHY keeps its calibration in, the IP stack and the vendor's driver, stopped. */
void station_begin(void);

typedef void (*station_dispatch_t)(char **argv, int argc);
/* Give the words of each line to `dispatch`, for good. */
void station_serve(station_dispatch_t dispatch);

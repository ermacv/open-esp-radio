/*
 * The vendor tracking pass by its procedures: the link wraps four
 * procedures of the pass and two of the leaves they call (`-Wl,--wrap`,
 * main/CMakeLists.txt); each wrapper counts its calls and CPU cycles. See
 * split.c.
 */
#pragma once

/* Clear every count, before a pass. */
void split_clear(void);

/* Print the counts as one `@SPLIT` line. */
void split_print(void);

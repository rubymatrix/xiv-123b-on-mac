/*
 * The game's launch argument for a session id. Matches build() in
 * tools/xiv_args.py.
 */
#pragma once
#include <stddef.h>
#include <stdint.h>

#define XIV_ARGS_TICK \
	0x10000u /* the tick the host starts the game's clock at (XIV_TICK) */

/*
 * Writes "sqex0002<...>!////" for a 56-character session id, keyed to
 * tick. Returns 0 when the id is not 56 characters or out is too small.
 */
int xiv_launch_arg(const char *session_id, uint32_t tick, char *out, size_t n);

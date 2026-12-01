/*
 * Linux's part of the client (tools/build_posix.py on Linux,
 * docs/platforms/linux.md).
 *
 * The game starts in host/xivboot.c's main, as on the Mac. There is no
 * sign-in window: the launcher or tools/xiv_login.py signs in and starts
 * xivboot with the launch argument in XIV_ARGS.
 */
#include <stdint.h>

/*
 * The Mac sets its Dock icon from the exe here (app_icon.m). On Linux the
 * window keeps SDL's default icon.
 */
void app_icon_from_image(uint32_t base)
{
	(void)base;
}

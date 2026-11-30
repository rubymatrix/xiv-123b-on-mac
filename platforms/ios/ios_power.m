/*
 * The iOS frame cap, picked from the phone's state. xivboot_ios.c calls
 * this every 2 s on the main thread.
 *
 * - 30 fps while the phone is hot, in Low Power Mode, or on battery.
 *   "Hot" starts at thermal state serious and lasts until it is back to
 *   fair or nominal.
 * - 60 fps otherwise.
 *
 * XIV_FPSCAP in run.args sets a fixed cap, and then this is not called.
 * XIV_HOT_FPS and XIV_BATTERY_FPS set the lower caps; 0 turns one off.
 */
#import <Foundation/Foundation.h>
#import <UIKit/UIKit.h>
#include <stdlib.h>

int ios_power_fps(const char **why)
{
	static int hot, monitoring;
	@autoreleasepool {
		if (!monitoring) {
			[UIDevice currentDevice].batteryMonitoringEnabled = YES;
			monitoring = 1;
		}
		NSProcessInfoThermalState t =
			[NSProcessInfo processInfo].thermalState;
		if (t >= NSProcessInfoThermalStateSerious)
			hot = 1;
		else if (t <= NSProcessInfoThermalStateFair)
			hot = 0;
		const char *hot_env = getenv("XIV_HOT_FPS");
		const char *bat_env = getenv("XIV_BATTERY_FPS");
		int hot_fps = hot_env ? atoi(hot_env) : 30,
		    bat_fps = bat_env ? atoi(bat_env) : 30;
		if (hot && hot_fps > 0) {
			*why = t >= NSProcessInfoThermalStateCritical ?
				       "the phone is very hot" :
				       "the phone is hot";
			return hot_fps;
		}
		if ([NSProcessInfo processInfo].lowPowerModeEnabled &&
		    bat_fps > 0) {
			*why = "Low Power Mode";
			return bat_fps;
		}
		UIDeviceBatteryState b = [UIDevice currentDevice].batteryState;
		if (b == UIDeviceBatteryStateUnplugged && bat_fps > 0) {
			*why = "on battery";
			return bat_fps;
		}
		*why = b == UIDeviceBatteryStateUnknown ?
			       "battery state unknown" :
			       "on power";
		return 60;
	}
}

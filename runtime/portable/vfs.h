/*
 * Guest paths (R3). The guest always sees Windows paths: absolute
 * ("C:\Program Files (x86)\<vendor>\..."), relative, with "/" or "\", even
 * with a doubled separator ("FINAL FANTASY XI//FTABLE.DAT").
 *
 * vfs keeps the guest's current directory itself and never asks the host.
 * It turns every path into an absolute Windows form, then maps it to a
 * host path through a mount table:
 * - Windows x64: no mounts; the normalised path is the host path.
 * - macOS: the player's copied install, mounted where the retail installer
 *   put it, e.g. "C:\Program Files (x86)\<vendor>" ->
 *   "/Users/x/Library/Application Support/FFXI/<vendor>".
 *
 * Guest strings are code page 1252 (k32.c); host paths are UTF-8.
 */
#pragma once

#include <stddef.h>

void vfs_init(const char *guest_cwd);
/* Adds a mapping: guest paths under guest_prefix live under host_prefix. Longest prefix wins. */
void vfs_mount(const char *guest_prefix, const char *host_prefix);

/* The absolute, normalised guest form of a guest path (GetFullPathNameA). 0 if it does not fit. */
int vfs_full_path(const char *guest, char *out, size_t n);
/* The host path for a guest path. 0 if it maps nowhere. */
int vfs_host_path(const char *guest, char *host, size_t n);
/*
 * 1 if a guest path that maps nowhere is still a folder the guest can see:
 * a drive root, or an ancestor of a mount ("C:\Users" when
 * "C:\Users\Player\Documents" is mounted). Code that creates a path one
 * folder at a time expects ERROR_ALREADY_EXISTS from these.
 */
int vfs_is_virtual_dir(const char *guest);

/*
 * DAT overlays, as XIPivot does them: a host folder laid out like the
 * install's ROM*\ and sound*\ folders. A guest path through "ROM<n>\" or
 * "sound<n>\" opens the overlay's file instead when an overlay has it. The
 * first overlay added wins.
 *
 * Adds every file under the folder's rom* and sound* children. If it has
 * none, it does the same for each child folder, in name order, and reports
 * each one taken through report(name, files) when given. Returns the
 * number of files added (0 if none or no folder).
 */
unsigned vfs_add_overlay(const char *host_dir,
			 void (*report)(const char *name, unsigned files));
/* The overlay's host file for a guest path, or 0 if no overlay has it. */
int vfs_overlay_path(const char *guest, char *host, size_t n);

const char *vfs_cwd(void);
/* Changes the guest's current directory (it must exist). */
int vfs_set_cwd(const char *guest);

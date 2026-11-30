/*
 * Sign-in code shared by the iOS and macOS screens (ios_signin.m,
 * mac_signin.m): the password in the keychain, the post to the login
 * page, and the settings in the app's defaults. Foundation only.
 */
#pragma once
#import <Foundation/Foundation.h>

/*
 * Settings in the app's defaults. Strings: xiv.server (host or host:port),
 * xiv.lobby (set only when the lobby is on another host) and xiv.user.
 * Bool: xiv.remember, default yes.
 */
NSString *signin_saved(NSString *key);
BOOL signin_remember(void);

/* The saved password for this login page and username, or nil. */
NSString *signin_key_load(NSString *login, NSString *user);
/* Saves the password, or forgets it when password is nil. */
void signin_key_save(NSString *login, NSString *user, NSString *password);

/*
 * The server's 1.23b login page, the one ffxivlogin.exe uses and
 * Meteor-PatchLogin-Server serves:
 * http://<host[:port]>/account/content/ffxivlogin, or https when the
 * address says so. nil when the address is empty.
 */
NSString *signin_login_page(NSString *server);

/*
 * Posts the username and password to the server's login page. On success
 * the answer holds <x-sqexauth sid="<56 hex>" lang=... region=... utc=...>.
 * Without that tag it is a refusal, and the page's error message is the
 * reason. done runs on the main queue with the session id, or with nil
 * and the reason.
 */
void signin_post(NSString *server, NSString *user, NSString *password,
		 void (^done)(NSString *session, NSString *why));

/* The session id in a login page's <x-sqexauth> tag, or nil. */
NSString *signin_session_in(NSString *page);

/* The lobby host: xiv.lobby when set, else the server's host. */
NSString *signin_lobby(void);

/* The host in a server address, without scheme, port or path. */
NSString *signin_host(NSString *server);

/*
 * After a sign-in: saves the username and the remember switch, and saves
 * or forgets the password to match.
 */
void signin_keep(NSString *user, NSString *password, BOOL remember);

package local.xiv123b.anywhere;

import android.content.Intent;

import org.libsdl.app.SDLActivity;

/*
 * The game: SDL's activity, running libmain.so (platforms/android/xivboot_android.c).
 * SignInActivity starts it with the session, server and lobby. They become SDL_main's
 * arguments: --xiv-session <56 hex>, --xiv-server <host>, --xiv-lobby <host>.
 * Started without them (from adb or a script), the game follows run.args.
 */
public final class MainActivity extends SDLActivity {
    @Override
    protected String[] getLibraries() {
        return new String[] { "SDL3", "main" };
    }

    @Override
    protected String[] getArguments() {
        Intent i = getIntent();
        String session = i != null ? i.getStringExtra("session") : null;
        if (session == null)
            return new String[0];
        String server = i.getStringExtra("server"), lobby = i.getStringExtra("lobby");
        return new String[] { "--xiv-session", session, "--xiv-server", server != null ? server : "",
                              "--xiv-lobby", lobby != null ? lobby : "" };
    }
}

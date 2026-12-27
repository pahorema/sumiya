package sumiya;

import android.content.ContextWrapper;
import android.content.SharedPreferences;
import eu.kanade.tachiyomi.network.PersistentCookieStore;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import okhttp3.Cookie;
import okhttp3.HttpUrl;

/** Run twice in separate processes, with the Android preferences and the real store. */
final class Cookies {
    public static void main(String[] args) throws Exception {
        var path = Path.of(args[0]);
        Away.application = request -> {
            try {
                return switch ((String) request[0]) {
                    case "read" -> Files.exists(path) ? Files.readAllBytes(path) : new byte[0];
                    case "write" -> Files.write(path, (byte[]) request[2]);
                    default -> throw new AssertionError(request[0]);
                };
            } catch (java.io.IOException e) {
                throw new AssertionError(e);
            }
        };
        var context = new ContextWrapper(null) {
            @Override
            public SharedPreferences getSharedPreferences(String name, int mode) {
                return Preferences.of(name);
            }
        };
        var url = HttpUrl.get("https://reader.example.org/");
        var store = new PersistentCookieStore(new CookieContext(context));
        if (args[1].equals("save")) {
            var cookie = new Cookie.Builder().hostOnlyDomain(url.host()).name("login").value("kept")
                .expiresAt(Long.MAX_VALUE).build();
            store.addAll(url, List.of(cookie));
            Preferences.flush();
        } else if (store.get(url).size() != 1 || !store.get(url).get(0).value().equals("kept")) {
            throw new AssertionError("the saved cookie is missing");
        }
        if (!Preferences.of("cookie_store").getAll().containsKey(url.host())) {
            throw new AssertionError("extensions must still see ordinary Android set keys");
        }
    }
}

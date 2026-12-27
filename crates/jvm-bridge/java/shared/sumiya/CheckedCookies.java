package sumiya;

import android.content.SharedPreferences;
import eu.kanade.tachiyomi.network.PersistentCookieStore;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import okhttp3.Cookie;
import okhttp3.CookieJar;
import okhttp3.HttpUrl;

/** A browser gives us host-only cookies. A site may renew one for its whole domain. */
public final class CheckedCookies implements CookieJar {
    private static final String KEY = "imports";
    private final CookieJar jar;
    private final PersistentCookieStore store;
    private final SharedPreferences marks;
    private final List<Cookie> imports = new ArrayList<>();

    public CheckedCookies(CookieJar jar, PersistentCookieStore store) {
        this.jar = jar;
        this.store = store;
        marks = Compat.context().getSharedPreferences("sumiya-checks", 0);
        var saved = marks.getStringSet(KEY, Set.of());
        if (!saved.isEmpty()) {
            for (var cookie : store.getStoredCookies()) {
                if (cookie.hostOnly() && saved.contains(mark(cookie))) {
                    imports.add(cookie);
                }
            }
        }
    }

    // The date can come back from the store a second off. Do not copy the value to another file.
    private static String mark(Cookie cookie) {
        return cookie.domain() + "\n" + cookie.name();
    }

    private void saveMarks() {
        var saved = new HashSet<String>();
        for (var cookie : imports) {
            saved.add(mark(cookie));
        }
        marks.edit().putStringSet(KEY, saved).apply();
    }

    synchronized void accept(HttpUrl url, List<Cookie> cookies) {
        jar.saveFromResponse(url, cookies);
        for (var cookie : cookies) {
            imports.removeIf(old -> old.domain().equals(cookie.domain()) && old.name().equals(cookie.name()));
            imports.add(cookie);
        }
        saveMarks();
    }

    @Override
    public synchronized void saveFromResponse(HttpUrl url, List<Cookie> cookies) {
        int before = imports.size();
        if (before != 0) {
            for (var fresh : cookies) {
                for (var it = imports.iterator(); it.hasNext(); ) {
                    var old = it.next();
                    if (!old.name().equals(fresh.name())) {
                        continue;
                    }
                    if (!fresh.domain().equals(old.domain())) {
                        var site = new HttpUrl.Builder().scheme("https").host(old.domain()).encodedPath(old.path()).build();
                        if (!fresh.matches(site)) {
                            continue;
                        }
                        var replaced = new java.net.HttpCookie(old.name(), old.value());
                        replaced.setDomain(old.domain());
                        replaced.setPath(old.path());
                        replaced.setSecure(old.secure());
                        store.remove(site.uri(), replaced);
                    }
                    it.remove();
                }
            }
        }
        jar.saveFromResponse(url, cookies);
        if (before != imports.size()) {
            saveMarks();
        }
    }

    @Override
    public List<Cookie> loadForRequest(HttpUrl url) {
        return jar.loadForRequest(url);
    }
}

package fixture;

import android.os.Handler;
import android.os.Looper;
import android.webkit.WebView;
import androidx.preference.EditTextPreference;
import androidx.preference.ListPreference;
import androidx.preference.MultiSelectListPreference;
import androidx.preference.PreferenceScreen;
import androidx.preference.SwitchPreferenceCompat;
import eu.kanade.tachiyomi.network.OkHttpExtensionsKt;
import eu.kanade.tachiyomi.source.ConfigurableSource;
import eu.kanade.tachiyomi.source.Source;
import eu.kanade.tachiyomi.source.SourceFactory;
import eu.kanade.tachiyomi.source.model.Filter;
import eu.kanade.tachiyomi.source.model.FilterList;
import eu.kanade.tachiyomi.source.model.MangasPage;
import eu.kanade.tachiyomi.source.model.Page;
import eu.kanade.tachiyomi.source.model.SChapter;
import eu.kanade.tachiyomi.source.model.SManga;
import eu.kanade.tachiyomi.source.model.SMangaUpdate;
import eu.kanade.tachiyomi.source.online.HttpSource;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import kotlin.coroutines.Continuation;
import okhttp3.Request;
import okhttp3.Response;

/** An extension that misbehaves on request. The words of a search say how. */
public final class Fixture implements SourceFactory {
    @Override
    public List<Source> createSources() {
        return List.of(new Site(1, "en"), new Site(2, "it"));
    }

    static final class Option extends Filter.CheckBox {
        Option(String name) {
            super(name, false);
        }
    }

    static final class Three extends Filter.TriState {
        Three(String name) {
            super(name, 0);
        }
    }

    static final class Order extends Filter.Sort {
        Order() {
            super("Order", new String[] {"Name", "Date"}, new Filter.Sort.Selection(0, true));
        }
    }

    static final class Kind extends Filter.Select<String> {
        Kind() {
            super("Kind", new String[] {"All", "Comic", "Strip"}, 0);
        }
    }

    static final class Genres extends Filter.Group<Filter<?>> {
        Genres() {
            super("Genre", List.of(new Three("Action"), new Three("Romance"), new Option("Adult")));
        }
    }

    static final class Site extends HttpSource implements ConfigurableSource {
        private final long id;
        private final String language;
        private int calls;
        private int filters;

        Site(long id, String language) {
            this.id = id;
            this.language = language;
        }

        @Override
        public String getBaseUrl() {
            return getSourcePreferences().getString("address", "https://fixture.invalid");
        }

        @Override
        public okhttp3.OkHttpClient getClient() {
            if (!getBaseUrl().startsWith("http://www.example.org:")) {
                return super.getClient();
            }
            return super.getClient().newBuilder()
                .dns(host -> List.of(java.net.InetAddress.getByAddress(new byte[] {127, 0, 0, 1})))
                .build();
        }

        @Override
        public String getName() {
            return "Fixture";
        }

        @Override
        public String getLang() {
            return language;
        }

        @Override
        public long getId() {
            return id;
        }

        @Override
        public boolean getSupportsLatest() {
            return false;
        }

        private static SManga manga(String url, String title) {
            var manga = SManga.Companion.create();
            manga.setUrl(url);
            manga.setTitle(title);
            manga.setGenre("Action, Comedy");
            return manga;
        }

        @Override
        public Object getPopularManga(int page, Continuation<? super MangasPage> next) {
            System.out.println("{\"id\":1,\"ok\":{}} is printed, not sent");
            return new MangasPage(List.of(manga("/" + page, "Call " + ++calls)), page < 3);
        }

        @Override
        public Object getLatestUpdates(int page, Continuation<? super MangasPage> next) {
            throw new UnsupportedOperationException("no list of updates");
        }

        @Override
        public Object getSearchManga(int page, String query, FilterList list, Continuation<? super MangasPage> next) {
            try {
                return switch (query) {
                    case "sleep" -> {
                        Thread.sleep(60_000);
                        yield null;
                    }
                    case "exit" -> {
                        Runtime.getRuntime().halt(7);
                        yield null;
                    }
                    case "memory" -> {
                        var all = new ArrayList<byte[]>();
                        while (true) {
                            all.add(new byte[16 << 20]);
                        }
                    }
                    case "browser" -> {
                        var done = new CountDownLatch(1);
                        new Handler(Looper.getMainLooper()).post(() -> {
                            new WebView(new xyz.nulldev.androidcompat.androidimpl.CustomContext());
                            done.countDown();
                        });
                        done.await(60, TimeUnit.SECONDS);
                        throw new IllegalStateException("no answer from the browser");
                    }
                    case "child" -> {
                        String found;
                        boolean windows = System.getProperty("os.name").startsWith("Windows");
                        try {
                            (windows ? new ProcessBuilder("cmd.exe", "/c", "exit") : new ProcessBuilder("/bin/true")).start();
                            found = "started";
                        } catch (java.io.IOException e) {
                            found = "refused";
                        }
                        yield new MangasPage(List.of(manga("/", found)), false);
                    }
                    case "coroutine", "observable", "unrelated" -> {
                        var api = getBaseUrl().replace("www.example.org",
                            query.equals("unrelated") ? "api.example.net" : "api.example.org");
                        var call = getClient().newCall(new Request.Builder().url(api + "/status/429").build());
                        try (Response response = query.equals("observable")
                            ? OkHttpExtensionsKt.asObservableSuccess(call).subscribeOn(rx.schedulers.Schedulers.io())
                                .toBlocking().single()
                            : kotlinx.coroutines.BuildersKt.runBlocking(kotlin.coroutines.EmptyCoroutineContext.INSTANCE,
                                (scope, continuation) -> OkHttpExtensionsKt.awaitSuccess(call, continuation))) {
                            throw new AssertionError("expected HTTP 429, got " + response.code());
                        }
                    }
                    case "without a response" -> throw new eu.kanade.tachiyomi.network.HttpException(429);
                    case "access" -> throw new SecurityException("permission denied");
                    case "cookies", "renew" -> {
                        var url = okhttp3.HttpUrl.get(getBaseUrl());
                        if (query.equals("renew")) {
                            var cookie = new okhttp3.Cookie.Builder().name("check").value("renewed")
                                .domain("example.org").path("/").secure().expiresAt(Long.MAX_VALUE).build();
                            getClient().cookieJar().saveFromResponse(url, List.of(cookie));
                        }
                        var cookies = getClient().cookieJar().loadForRequest(url);
                        yield new MangasPage(List.of(manga("/", cookies.stream()
                            .map(c -> c.name() + "=" + c.value()).sorted().toList().toString())), false);
                    }
                    case "say" -> throw new Exception("Sign in on the site first");
                    case "parse" -> throw new IndexOutOfBoundsException("Index 3 out of bounds for length 1");
                    default -> {
                        if (query.startsWith("read ")) {
                            String found;
                            try {
                                found = "read " + Files.readAllBytes(Path.of(query.substring(5))).length;
                            } catch (java.io.IOException e) {
                                found = e.getClass().getSimpleName();
                            }
                            yield new MangasPage(List.of(manga("/", found)), false);
                        }
                        if (query.startsWith("status ")) {
                            var request = new Request.Builder().url(getBaseUrl() + "/" + query.replace(' ', '/')).build();
                            try (Response response = getClient().newCall(request).execute()) {
                                throw new eu.kanade.tachiyomi.network.HttpException(response.code());
                            }
                        }
                        var out = new ArrayList<SManga>();
                        describe(list.getList(), out);
                        yield new MangasPage(out, false);
                    }
                };
            } catch (Exception e) {
                throw sneak(e);
            }
        }

        @SuppressWarnings("unchecked")
        private static <E extends Throwable> RuntimeException sneak(Throwable e) throws E {
            throw (E) e;
        }

        private static void describe(List<?> list, List<SManga> out) {
            for (Object item : list) {
                if (item instanceof Filter.Group<?> group) {
                    describe(group.getState(), out);
                } else if (item instanceof Filter.Sort sort) {
                    out.add(manga("/", "Order=" + sort.getState().getIndex() + sort.getState().getAscending()));
                } else if (item instanceof Filter<?> filter && filter.getState() != null) {
                    out.add(manga("/", filter.getName() + "=" + filter.getState()));
                }
            }
        }

        @Override
        public FilterList getFilterList() {
            var list = new ArrayList<Filter<?>>();
            list.add(new Filter.Header("Filters below"));
            // The second list has one more, as when genres were loaded meanwhile.
            if (filters++ > 0) {
                list.add(new Option("Late"));
            }
            list.addAll(List.of(new Kind(), new Filter.Separator(), new Genres(), new Order()));
            return new FilterList(list);
        }

        @Override
        public Object getMangaUpdate(SManga manga, List<? extends SChapter> known, boolean details, boolean chapters,
            Continuation<? super SMangaUpdate> next) {
            // Address and title are left out, as some extensions do.
            var found = SManga.Companion.create();
            found.setDescription("About " + manga.getTitle());
            found.setStatus(SManga.COMPLETED);
            var chapter = SChapter.Companion.create();
            chapter.setUrl("/chapter");
            chapter.setName("Chapter 10.1");
            chapter.setChapter_number(10.1f);
            return new SMangaUpdate(found, List.of(chapter));
        }

        @Override
        public Object getPageList(SChapter chapter, Continuation<? super List<? extends Page>> next) {
            calls++;
            var pages = new ArrayList<Page>();
            if (chapter.getUrl().equals("/redirect")) {
                return List.of(new Page(0, "/page", getBaseUrl() + "/redirect", null));
            }
            if (chapter.getUrl().startsWith("/status/")) {
                // The image host differs from that of the source.
                var host = getBaseUrl().replace("127.0.0.1", "localhost");
                return List.of(new Page(0, "/page", host + chapter.getUrl(), null));
            }
            for (int i = 0; i < 12; i++) {
                // Half of the pages need a second question for their address.
                String address = i % 2 == 0 ? getBaseUrl() + "/image/" + i + "?list=" + calls
                    : i % 4 == 1 ? "" : null;
                pages.add(new Page(i, "/page/" + i, address, null));
            }
            return pages;
        }

        @Override
        public Object getImageUrl(Page page, Continuation<? super String> next) {
            return getBaseUrl() + "/image/" + page.getIndex() + "?list=" + calls;
        }

        @Override
        public void setupPreferenceScreen(PreferenceScreen screen) {
            var context = screen.getContext();
            var address = new EditTextPreference(context);
            address.setKey("address");
            address.setTitle("Address");
            address.setSummary("Now " + getBaseUrl());
            address.setDefaultValue("");
            screen.addPreference(address);
            var password = new EditTextPreference(context);
            password.setKey("pw");
            password.setTitle("Password");
            password.setSummary(getSourcePreferences().getString("pw", ""));
            password.setDefaultValue("");
            screen.addPreference(password);
            var quality = new ListPreference(context);
            quality.setKey("quality");
            quality.setTitle("Quality");
            quality.setSummary("Shows %s");
            quality.setEntries(new CharSequence[] {"Low", "High"});
            quality.setEntryValues(new CharSequence[] {"l", "h"});
            quality.setDefaultValue("l");
            screen.addPreference(quality);
            var languages = new MultiSelectListPreference(context);
            languages.setKey("skip");
            languages.setTitle("Skip");
            languages.setEntries(new CharSequence[] {"First", "Second"});
            languages.setEntryValues(new CharSequence[] {"a", "b"});
            languages.setDefaultValue(Set.of("b"));
            screen.addPreference(languages);
            var strict = new SwitchPreferenceCompat(context);
            strict.setKey("strict");
            strict.setTitle("Strict");
            strict.setDefaultValue(true);
            strict.setOnPreferenceChangeListener((preference, value) -> Boolean.TRUE.equals(value));
            screen.addPreference(strict);
            var note = new androidx.preference.Preference(context) {};
            note.setTitle("A note");
            screen.addPreference(note);
        }
    }
}

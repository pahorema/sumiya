package sumiya;

import eu.kanade.tachiyomi.source.ConfigurableSource;
import eu.kanade.tachiyomi.source.Source;
import eu.kanade.tachiyomi.source.SourceFactory;
import eu.kanade.tachiyomi.source.model.FilterList;
import eu.kanade.tachiyomi.source.model.MangasPage;
import eu.kanade.tachiyomi.source.model.Page;
import eu.kanade.tachiyomi.source.model.SChapter;
import eu.kanade.tachiyomi.source.model.SManga;
import eu.kanade.tachiyomi.source.model.SMangaUpdate;
import eu.kanade.tachiyomi.source.online.HttpSource;
import java.io.IOException;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.concurrent.Callable;
import java.util.concurrent.Future;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.locks.ReentrantLock;
import kotlinx.serialization.json.Json;
import kotlinx.serialization.json.JsonObject;
import okhttp3.Cookie;
import okhttp3.HttpUrl;
import okhttp3.Request;
import okhttp3.Response;
import org.json.JSONArray;
import org.json.JSONObject;

/** The sources of one installed extension and what they can be asked. */
final class Extension {
    private static final int MOST_PAGES = 3000;
    private static final int PAGE_LIMIT = 48 << 20;
    private static final int COVER_LIMIT = 12 << 20;
    private static final int CHUNK = 256 << 10;
    /** Lists of pages go stale: their addresses often carry a token. */
    private static final long LISTING_AGE = 600_000_000_000L;
    private static final int LISTINGS = 24;

    private final ClassLoader loader;
    private final Map<Long, Source> sources;

    private record Listing(List<? extends Page> pages, long made) {}

    private final Map<String, Listing> listings = new LinkedHashMap<>(32, 0.75f, true) {
        @Override
        protected boolean removeEldestEntry(Map.Entry<String, Listing> eldest) {
            return size() > LISTINGS;
        }
    };
    private final ReentrantLock[] doors = new ReentrantLock[16];

    private Extension(ClassLoader loader, Map<Long, Source> sources) {
        this.loader = loader;
        this.sources = sources;
        for (int i = 0; i < doors.length; i++) {
            doors[i] = new ReentrantLock();
        }
    }

    ClassLoader loader() {
        return loader;
    }

    static Extension load(JSONObject request) throws Exception {
        ClassLoader loader = Compat.open(request);
        Thread.currentThread().setContextClassLoader(loader);
        var sources = new LinkedHashMap<Long, Source>();
        for (String token : request.getString("classes").split(";")) {
            String name = token.trim();
            if (name.startsWith(".")) {
                name = request.getString("package") + name;
            }
            Object made = loader.loadClass(name).getDeclaredConstructor().newInstance();
            List<Source> some = made instanceof SourceFactory factory
                ? factory.createSources() : List.of((Source) made);
            for (Source source : some) {
                sources.putIfAbsent(source.getId(), source);
            }
        }
        if (sources.isEmpty()) {
            throw new Failure("load", "the extension offers no source");
        }
        return new Extension(loader, sources);
    }

    JSONArray describe() {
        var out = new JSONArray();
        for (Source source : sources.values()) {
            out.put(new JSONObject()
                .put("id", source.getId())
                .put("name", source.getName())
                .put("language", source.getLang())
                .put("configurable", source instanceof ConfigurableSource)
                .put("latest", source.getSupportsLatest()));
        }
        return out;
    }

    Host.Result answer(Task task, String op, JSONObject request) throws Exception {
        Source source = sources.get(request.getLong("source"));
        if (source == null) {
            throw new Failure("missing", "the extension no longer has this source");
        }
        if (source instanceof HttpSource site) {
            task.site = site;
        }
        return switch (op) {
            case "list" -> new Host.Result(list(task, source, request));
            case "details" -> new Host.Result(details(task, source, request.getJSONObject("manga")));
            case "pages" -> new Host.Result(pages(task, http(source), request));
            case "cover" -> cover(task, http(source), request.getString("url"));
            case "filters" -> new Host.Result(new JSONObject()
                .put("fields", Controls.describe(source.getFilterList())));
            case "preferences" -> {
                var fields = Controls.preferences(source, request.optJSONArray("edits"));
                Compat.flush();
                yield new Host.Result(new JSONObject().put("fields", fields));
            }
            case "origin" -> new Host.Result(origin(http(source), text(request, "page")));
            case "cookies" -> {
                int count = cookies(http(source), request);
                Compat.flush();
                yield new Host.Result(new JSONObject().put("imported", count));
            }
            default -> throw new Failure("invalid", "unknown request " + op);
        };
    }

    private static HttpSource http(Source source) {
        if (source instanceof HttpSource http) {
            return http;
        }
        throw new Failure("unsupported", "the source does not work over HTTP");
    }

    // ── Lists and details ──

    private static JSONObject list(Task task, Source source, JSONObject request) throws Exception {
        int page = request.getInt("page");
        MangasPage found = switch (request.getString("feed")) {
            case "popular" -> task.await(next -> source.getPopularManga(page, next));
            case "latest" -> task.await(next -> source.getLatestUpdates(page, next));
            case "search" -> {
                FilterList filters = source.getFilterList();
                Controls.apply(filters, request.getJSONArray("filters"));
                String query = request.getString("query");
                yield task.await(next -> source.getSearchManga(page, query, filters, next));
            }
            default -> throw new Failure("invalid", "unknown list");
        };
        var items = new JSONArray();
        for (SManga manga : found.getMangas()) {
            items.put(manga(manga, null));
        }
        return new JSONObject().put("items", items).put("more", found.getHasNextPage());
    }

    private JSONObject details(Task task, Source source, JSONObject input) throws Exception {
        SManga manga = SManga.Companion.create();
        manga.setUrl(input.getString("url"));
        manga.setTitle(input.getString("title"));
        manga.setThumbnail_url(text(input, "cover"));
        manga.setDescription(text(input, "description"));
        manga.setArtist(text(input, "artist"));
        manga.setAuthor(text(input, "author"));
        manga.setStatus(input.optInt("status"));
        var genres = input.optJSONArray("genres");
        if (genres != null && genres.length() > 0) {
            var names = new ArrayList<String>();
            for (int i = 0; i < genres.length(); i++) {
                names.add(genres.getString(i));
            }
            manga.setGenre(String.join(", ", names));
        }
        if (!input.isNull("memo")) {
            manga.setMemo(memo(input.getString("memo")));
        }
        SMangaUpdate update = task.await(next -> source.getMangaUpdate(manga, List.of(), true, true, next));
        var chapters = new JSONArray();
        for (SChapter chapter : update.getChapters()) {
            if (source instanceof HttpSource http) {
                http.prepareNewChapter(chapter, manga);
            }
            chapters.put(chapter(chapter));
        }
        return new JSONObject().put("manga", manga(update.getManga(), manga)).put("chapters", chapters);
    }

    private static JSONObject manga(SManga manga, SManga asked) {
        // An extension may answer with only what it learned: address and title can be unset.
        String url = or(manga::getUrl, asked == null ? "" : asked.getUrl());
        String title = or(manga::getTitle, asked == null ? "" : asked.getTitle());
        return new JSONObject()
            .put("url", url)
            .put("title", title)
            .put("cover", manga.getThumbnail_url())
            .put("description", manga.getDescription())
            .put("artist", manga.getArtist())
            .put("author", manga.getAuthor())
            .put("status", manga.getStatus())
            .put("genres", Host.array(Objects.requireNonNullElse(manga.getGenres(), List.<String>of())))
            .put("memo", memo(manga.getMemo()));
    }

    private static JSONObject chapter(SChapter chapter) {
        float number = chapter.getChapter_number();
        return new JSONObject()
            .put("url", chapter.getUrl())
            .put("title", chapter.getName())
            .put("scanlator", chapter.getScanlator())
            .put("uploaded", chapter.getDate_upload())
            // 10.1f printed and read back is 10.1, converted it is 10.100000381.
            .put("number", Float.isFinite(number) ? Double.parseDouble(Float.toString(number)) : -1.)
            .put("memo", memo(chapter.getMemo()));
    }

    private static String or(java.util.function.Supplier<String> field, String otherwise) {
        try {
            String value = field.get();
            return value == null || value.trim().isEmpty() ? otherwise : value;
        } catch (RuntimeException unset) {
            return otherwise;
        }
    }

    private static String text(JSONObject from, String name) {
        return from.isNull(name) ? null : from.getString(name);
    }

    private static JsonObject memo(String saved) {
        return (JsonObject) Json.Default.parseToJsonElement(saved);
    }

    private static String memo(JsonObject memo) {
        return memo == null || memo.isEmpty() ? null : memo.toString();
    }

    // ── Pages ──

    private JSONObject pages(Task task, HttpSource source, JSONObject request) throws Exception {
        JSONObject input = request.getJSONObject("chapter");
        SChapter chapter = SChapter.Companion.create();
        chapter.setUrl(input.getString("url"));
        chapter.setName(input.getString("title"));
        chapter.setChapter_number((float) input.optDouble("number", -1));
        chapter.setDate_upload(input.optLong("uploaded"));
        chapter.setScanlator(text(input, "scanlator"));
        if (!input.isNull("memo")) {
            chapter.setMemo(memo(input.getString("memo")));
        }

        Listing listing = listing(task, source, chapter, null);
        int count = listing.pages.size();
        Host.event(task, new JSONObject().put("event", "count").put("count", count));
        int first = request.getInt("first");
        int end = (int) Math.min(count, first + request.getLong("limit"));
        var next = new AtomicInteger(first);
        Callable<Void> work = () -> {
            for (int i; (i = next.getAndIncrement()) < end; ) {
                page(task, source, chapter, listing, i);
            }
            return null;
        };
        var helpers = new ArrayList<Future<Void>>();
        int width = Math.min(request.getInt("parallel"), end - first);
        for (int i = 1; i < width; i++) {
            helpers.add(Host.threads.submit(() -> {
                try {
                    task.enter();
                    Thread.currentThread().setContextClassLoader(loader);
                    return work.call();
                } finally {
                    task.leave();
                }
            }));
        }
        Throwable failed = null;
        try {
            work.call();
        } catch (Throwable e) {
            failed = e;
            // Nobody starts another page; the ones on their way may still arrive.
            next.set(end);
        }
        for (var helper : helpers) {
            try {
                helper.get();
            } catch (java.util.concurrent.ExecutionException e) {
                next.set(end);
                failed = failed == null ? e.getCause() : failed;
            }
        }
        if (failed instanceof Error e) {
            throw e;
        }
        if (failed != null) {
            throw (Exception) failed;
        }
        return new JSONObject().put("count", count);
    }

    /** The pages of a chapter, asked once and remembered for a while. */
    private Listing listing(Task task, HttpSource source, SChapter chapter, Listing stale) throws Exception {
        String key = source.getId() + "\n" + chapter.getUrl() + "\n" + chapter.getMemo();
        var door = doors[Math.floorMod(key.hashCode(), doors.length)];
        // Whoever comes second finds the answer of the first.
        door.lockInterruptibly();
        try {
            Listing known;
            synchronized (listings) {
                known = listings.get(key);
            }
            if (known != null && known != stale && System.nanoTime() - known.made < LISTING_AGE) {
                return known;
            }
            List<? extends Page> pages = task.await(next -> source.getPageList(chapter, next));
            if (pages.isEmpty() || pages.size() > MOST_PAGES) {
                throw new Failure(pages.isEmpty() ? "empty" : "answer", pages.size() + " pages");
            }
            var fresh = new Listing(pages, System.nanoTime());
            synchronized (listings) {
                listings.put(key, fresh);
            }
            task.progress();
            return fresh;
        } finally {
            door.unlock();
        }
    }

    private void page(Task task, HttpSource source, SChapter chapter, Listing listing, int index) throws Exception {
        long started = System.nanoTime();
        try {
            fetch(task, source, listing.pages.get(index), index);
        } catch (Exception e) {
            task.check();
            // The address may have expired. Worth one new list, unless this one is new.
            boolean old = started - listing.made > 30_000_000_000L;
            if (!old || e instanceof Failure.Status s && (s.code == 429 || s.code == 503)
                || !(e instanceof IOException || e instanceof IllegalStateException)) {
                throw e;
            }
            var again = listing(task, source, chapter, listing);
            if (index >= again.pages.size()) {
                throw e;
            }
            fetch(task, source, again.pages.get(index), index);
        }
    }

    private static void fetch(Task task, HttpSource source, Page page, int index) throws Exception {
        if (page.getImageUrl() == null || page.getImageUrl().isEmpty()) {
            page.setImageUrl(task.await(next -> source.getImageUrl(page, next)));
        }
        long started = System.nanoTime();
        try (Response response = task.await((Task.Suspend<Response>) next -> source.getImage(page, next))) {
            picture(response);
            long total = 0;
            byte[] buffer = new byte[CHUNK];
            try (var in = response.body().byteStream()) {
                boolean more = true;
                while (more) {
                    int filled = 0;
                    while (filled < CHUNK) {
                        task.check();
                        int read = in.read(buffer, filled, CHUNK - filled);
                        if (read < 0) {
                            more = false;
                            break;
                        }
                        filled += read;
                    }
                    if (total + filled > PAGE_LIMIT) {
                        throw new Failure("answer", "picture too large");
                    }
                    if (filled > 0) {
                        task.progress();
                        Host.event(task, new JSONObject().put("event", "chunk").put("page", index)
                            .put("at", total), buffer, filled);
                        total += filled;
                    }
                }
            }
            if (total == 0) {
                throw new Failure("answer", "empty picture");
            }
            Host.event(task, new JSONObject().put("event", "page").put("page", index).put("bytes", total));
        } catch (eu.kanade.tachiyomi.network.HttpException e) {
            // The image host can differ from the site, and other pages may be running.
            throw new Failure.Status(e, page.getImageUrl(), started);
        }
    }

    private static Host.Result cover(Task task, HttpSource source, String url) throws Exception {
        var request = new Request.Builder().url(url).headers(source.getHeaders()).build();
        var call = source.getClient().newCall(request);
        task.onCancel(call::cancel);
        try (Response response = call.execute()) {
            picture(response);
            var body = response.body().source();
            // Asks for one byte more than there may be.
            if (body.request(COVER_LIMIT + 1L) || body.getBuffer().size() == 0) {
                throw new Failure("answer", "cover of " + body.getBuffer().size() + " bytes");
            }
            return new Host.Result(new JSONObject(), body.readByteArray());
        }
    }

    private static void picture(Response response) throws IOException {
        if (!response.isSuccessful()) {
            throw new Failure.Status(response);
        }
        String type = response.header("Content-Type");
        if (type != null && type.startsWith("text/html")) {
            throw new Failure("answer", "a web page instead of a picture");
        }
    }

    // ── The manual check in a browser window ──

    private static JSONObject origin(HttpSource source, String page) {
        HttpUrl url = HttpUrl.get(source.getBaseUrl());
        // Pictures and data often come from another host of the same site.
        HttpUrl met = page == null ? null : HttpUrl.parse(page);
        if (met != null && met.isHttps() && url.topPrivateDomain() != null
            && url.topPrivateDomain().equals(met.topPrivateDomain())) {
            url = met;
        }
        String agent = source.getHeaders().get("User-Agent");
        if (agent == null || agent.trim().isEmpty()) {
            agent = Compat.helper().defaultUserAgentProvider();
        }
        if (!url.isHttps()) {
            throw new Failure("unsupported", "the site does not use HTTPS");
        }
        return new JSONObject().put("url", url.toString()).put("agent", agent);
    }

    private static int cookies(HttpSource source, JSONObject request) {
        JSONObject now = origin(source, request.getString("url"));
        if (!now.getString("url").equals(request.getString("url"))
            || !now.getString("agent").equals(request.getString("agent"))) {
            throw new Failure("invalid", "the site or the browser name changed meanwhile");
        }
        HttpUrl url = HttpUrl.get(now.getString("url"));
        var given = request.getJSONArray("cookies");
        var kept = new ArrayList<Cookie>();
        for (int i = 0; i < given.length(); i++) {
            var row = given.getJSONObject(i);
            var cookie = new Cookie.Builder().name(row.getString("name")).value(row.getString("value"))
                .hostOnlyDomain(url.host()).path(row.getString("path"));
            if (row.optBoolean("secure")) {
                cookie.secure();
            }
            if (row.optBoolean("http_only")) {
                cookie.httpOnly();
            }
            // A worker's lifetime is not the reader's session. Android gives us no dates.
            cookie.expiresAt(row.isNull("expires")
                ? System.currentTimeMillis() + java.util.concurrent.TimeUnit.DAYS.toMillis(30)
                : row.getLong("expires"));
            var made = cookie.build();
            if (made.matches(url)) {
                kept.add(made);
            }
        }
        var jar = source.getClient().cookieJar();
        if (jar instanceof CheckedCookies checked) {
            checked.accept(url, kept);
        } else {
            jar.saveFromResponse(url, kept);
        }
        return kept.size();
    }
}

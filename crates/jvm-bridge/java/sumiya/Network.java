package sumiya;

import eu.kanade.tachiyomi.network.NetworkHelper;
import java.io.IOException;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.SecureRandom;
import java.time.Duration;
import java.time.Instant;
import java.time.ZonedDateTime;
import java.time.format.DateTimeFormatter;
import javax.net.ssl.SSLContext;
import javax.net.ssl.TrustManagerFactory;
import kotlin.LazyKt;
import okhttp3.Cache;
import okhttp3.Interceptor;
import okhttp3.OkHttpClient;
import okhttp3.Response;

/** The HTTP client extensions build theirs from. */
public final class Network {
    private static final long CACHE = 24L << 20;
    private static final long BODY = 1 << 16;
    private static volatile Instant again = Instant.EPOCH;

    private Network() {}

    /**
     * Read the certificates Java trusts and seed its random numbers. Both take a while and
     * are kept, so this can happen next to the rest of the start.
     */
    static void warm() {
        try {
            new SecureRandom().nextInt();
            var trust = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
            trust.init((KeyStore) null);
            SSLContext.getInstance("TLS").init(null, trust.getTrustManagers(), null);
        } catch (GeneralSecurityException e) {
            // The first connection will say so.
            e.printStackTrace();
        }
    }

    static NetworkHelper helper() {
        return org.koin.core.context.GlobalContext.INSTANCE.get()
            .get(kotlin.jvm.JvmClassMappingKt.getKotlinClass(NetworkHelper.class), null, null);
    }

    /** Give the client AndroidCompat makes a lasting cache instead of a new one each time. */
    static void prepare(Path home) throws Exception {
        var helper = helper();
        OkHttpClient made = helper.getClient();
        var builder = made.newBuilder();
        var old = made.cache();
        if (old != null) {
            Files.deleteIfExists(old.directory().toPath());
        }
        builder.cache(new Cache(home.resolve("cache").resolve("http").toFile(), CACHE));
        OkHttpClient client = builder.build();
        for (String name : new String[] {"client$delegate", "cloudflareClient$delegate"}) {
            var field = NetworkHelper.class.getDeclaredField(name);
            field.setAccessible(true);
            field.set(helper, LazyKt.lazyOf(client));
        }
    }

    /** Seconds until a site that asked for a pause may be asked again, or zero. */
    static long retryAfter() {
        return Math.max(0, Duration.between(Instant.now(), again).toSeconds());
    }

    /** Pass a response on, unless it is a challenge. */
    public static Response watch(Interceptor.Chain chain) throws IOException {
        Response response;
        try {
            response = chain.proceed(chain.request());
        } catch (IOException e) {
            if (Boolean.getBoolean("sumiya.contained") && nearby(chain.request().url().host())) {
                throw new Failure.Nearby(e);
            }
            throw e;
        }
        int code = response.code();
        if (code == 429 || code == 503) {
            remember(response.header("Retry-After"));
        }
        if ((code == 403 || code == 503) && challenge(response)) {
            String url = response.request().url().toString();
            response.close();
            throw new Failure.Challenge(url);
        }
        return response;
    }

    private static boolean nearby(String host) {
        try {
            var address = InetAddress.getByName(host);
            return address.isLoopbackAddress() || NetworkInterface.getByInetAddress(address) != null;
        } catch (IOException e) {
            return false;
        }
    }

    private static void remember(String wait) {
        if (wait == null) {
            return;
        }
        try {
            again = wait.chars().allMatch(Character::isDigit)
                ? Instant.now().plusSeconds(Math.min(86_400, Long.parseLong(wait)))
                : ZonedDateTime.parse(wait, DateTimeFormatter.RFC_1123_DATE_TIME).toInstant();
        } catch (RuntimeException e) {
            // Not a date either: the site said nothing useful.
        }
    }

    private static boolean challenge(Response response) throws IOException {
        if ("challenge".equalsIgnoreCase(response.header("cf-mitigated"))) {
            return true;
        }
        String type = response.header("Content-Type");
        if (type == null || !type.startsWith("text/html")) {
            return false;
        }
        String page = response.peekBody(BODY).string();
        return page.contains("/cdn-cgi/challenge-platform/") && page.contains("_cf_chl_opt")
            || page.contains("<title>Just a moment...</title>")
            || page.contains("/.well-known/ddos-guard/js-challenge/");
    }
}

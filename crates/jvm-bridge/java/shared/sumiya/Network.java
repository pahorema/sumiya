package sumiya;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.SecureRandom;
import java.time.Duration;
import java.time.Instant;
import java.time.ZonedDateTime;
import java.time.format.DateTimeFormatter;
import java.util.LinkedHashMap;
import java.util.Map;
import javax.net.ssl.SSLContext;
import javax.net.ssl.TrustManagerFactory;
import okhttp3.Interceptor;
import okhttp3.Response;

/** What every connection of an extension goes through. */
public final class Network {
    private static final long BODY = 1 << 16;
    // OkHttp can receive a response on a different thread from the waiting coroutine.
    private record Pause(int code, long received, long until, String domain) {
        boolean applies(int status, long started) {
            return code == status && received - started >= 0;
        }
    }
    private static final Map<String, Pause> pauses = new LinkedHashMap<>() {
        @Override
        protected boolean removeEldestEntry(Map.Entry<String, Pause> eldest) {
            return size() > 64;
        }
    };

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

    /** Seconds until a site that asked for a pause may be asked again, or zero. */
    static long retryAfter(int code, String address, long started, boolean site) {
        var url = address == null ? null : okhttp3.HttpUrl.parse(address);
        if (url == null) {
            return 0;
        }
        // Only a source's base address is known for a list. Its API can be on a
        // sibling host. For an image we know the actual address and need no guess.
        String domain = site ? url.topPrivateDomain() : null;
        synchronized (pauses) {
            var hint = pauses.get(url.host());
            if (hint == null || !hint.applies(code, started)) {
                if (domain == null) {
                    return 0;
                }
                hint = null;
                for (var candidate : pauses.values()) {
                    if (candidate.applies(code, started) && domain.equals(candidate.domain)
                        && (hint == null || candidate.received - hint.received > 0)) {
                        hint = candidate;
                    }
                }
            }
            return hint == null ? 0 : Math.max(0, (hint.until - System.nanoTime()) / 1_000_000_000L);
        }
    }

    private static void remember(okhttp3.HttpUrl url, int code, long received, long seconds) {
        var hint = seconds > 0 ? new Pause(code, received, received + seconds * 1_000_000_000L,
            url.topPrivateDomain()) : null;
        synchronized (pauses) {
            if (hint == null) {
                pauses.remove(url.host());
            } else {
                pauses.put(url.host(), hint);
            }
        }
    }

    /** Pass a response on, unless it is a challenge. */
    public static Response watch(Interceptor.Chain chain) throws IOException {
        Response response;
        try {
            response = chain.proceed(chain.request());
        } catch (IOException e) {
            if (Compat.nearby(chain.request().url().host())) {
                throw new Failure.Nearby(e);
            }
            throw e;
        }
        int code = response.code();
        var asked = chain.request().url();
        var answered = response.request().url();
        long received = System.nanoTime();
        long wait = code == 429 || code == 503 ? retryAfter(response) : 0;
        remember(answered, code, received, wait);
        if (!asked.host().equals(answered.host())) {
            remember(asked, code, received, wait);
        }
        if ((code == 403 || code == 503) && challenge(response)) {
            String url = response.request().url().toString();
            response.close();
            throw new Failure.Challenge(url);
        }
        return response;
    }

    static long retryAfter(Response response) {
        String wait = response.header("Retry-After");
        if (wait == null) {
            return 0;
        }
        try {
            long seconds = wait.chars().allMatch(Character::isDigit)
                ? Long.parseLong(wait)
                : Duration.between(Instant.now(),
                    ZonedDateTime.parse(wait, DateTimeFormatter.RFC_1123_DATE_TIME).toInstant()).getSeconds();
            return Math.min(86_400, Math.max(0, seconds));
        } catch (RuntimeException e) {
            return 0;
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

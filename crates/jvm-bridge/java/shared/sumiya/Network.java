package sumiya;

import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.SecureRandom;
import java.time.Duration;
import java.time.Instant;
import java.time.ZonedDateTime;
import java.time.format.DateTimeFormatter;
import javax.net.ssl.SSLContext;
import javax.net.ssl.TrustManagerFactory;
import okhttp3.Interceptor;
import okhttp3.Response;

/** What every connection of an extension goes through. */
public final class Network {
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

    /** Seconds until a site that asked for a pause may be asked again, or zero. */
    static long retryAfter() {
        return Math.max(0, Duration.between(Instant.now(), again).getSeconds());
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

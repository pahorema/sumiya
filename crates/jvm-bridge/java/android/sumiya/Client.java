package sumiya;

import java.io.IOException;
import java.net.Proxy;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicLong;
import java.util.stream.Collectors;
import okhttp3.OkHttpClient;

/** What our stand-ins for the classes of Mihon need from this package. */
public final class Client {
    private static final AtomicLong pages = new AtomicLong();
    private static volatile String agent;

    private Client() {}

    public static OkHttpClient.Builder reach(OkHttpClient.Builder builder) {
        return builder
            .dns(Away::resolve)
            .socketFactory(new Wire.Factory())
            .proxy(Proxy.NO_PROXY)
            // Extensions offer Zstandard, whose decoder is a native library that is not here.
            .addNetworkInterceptor(chain -> {
                var request = chain.request();
                String offered = request.header("Accept-Encoding");
                if (offered == null || !offered.contains("zstd")) {
                    return chain.proceed(request);
                }
                String others = Arrays.stream(offered.split(","))
                    .map(String::trim)
                    .filter(name -> !name.startsWith("zstd"))
                    .collect(Collectors.joining(", "));
                return chain.proceed(request.newBuilder()
                    .header("Accept-Encoding", others.isEmpty() ? "identity" : others)
                    .build());
            });
    }

    /** The name of the browser of this device: cookies of a manual check go with it. */
    public static String agent() {
        String known = agent;
        if (known == null) {
            try {
                known = agent = Away.agent();
            } catch (IOException e) {
                known = "Mozilla/5.0";
            }
        }
        return known;
    }

    /** The number of a new page for scripts. It opens with the first of them. */
    public static long page() {
        return pages.incrementAndGet();
    }

    /** Run a script in a page. Returns its value as JSON. */
    public static String run(long page, String script) {
        try {
            return Away.run(page, script);
        } catch (IOException e) {
            throw new java.io.UncheckedIOException(e);
        }
    }

    public static void leave(long page) {
        try {
            Away.leave(page);
        } catch (IOException e) {
            // The page goes with this process.
        }
    }
}

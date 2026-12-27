package eu.kanade.tachiyomi.network;

import android.content.Context;
import eu.kanade.tachiyomi.network.interceptor.CloudflareInterceptor;
import eu.kanade.tachiyomi.network.interceptor.UncaughtExceptionInterceptor;
import eu.kanade.tachiyomi.network.interceptor.UserAgentInterceptor;
import java.util.concurrent.TimeUnit;
import okhttp3.OkHttpClient;
import sumiya.CheckedCookies;
import sumiya.Client;

/**
 * Stands in for the class of the same name in compat.jar, which follows the settings of a
 * server and keeps answers on a disk there is not. The client is the same otherwise.
 */
public final class NetworkHelper {
    private final PersistentCookieStore cookieStore;
    private final OkHttpClient client;

    public NetworkHelper(Context context) {
        cookieStore = new PersistentCookieStore(context);
        client = Client.reach(new OkHttpClient.Builder())
            .cookieJar(new CheckedCookies(new PersistentCookieJar(cookieStore), cookieStore))
            .connectTimeout(30, TimeUnit.SECONDS)
            .readTimeout(30, TimeUnit.SECONDS)
            .callTimeout(2, TimeUnit.MINUTES)
            .addInterceptor(new UncaughtExceptionInterceptor())
            .addInterceptor(new UserAgentInterceptor(this::defaultUserAgentProvider))
            .addInterceptor(new CloudflareInterceptor(null))
            .build();
    }

    public PersistentCookieStore getCookieStore() {
        return cookieStore;
    }

    public String defaultUserAgentProvider() {
        return Client.agent();
    }

    public OkHttpClient getClient() {
        return client;
    }

    @Deprecated
    public OkHttpClient getCloudflareClient() {
        return client;
    }
}

package eu.kanade.tachiyomi.network.interceptor;

import java.io.IOException;
import kotlin.Unit;
import kotlin.jvm.functions.Function1;
import okhttp3.Interceptor;
import okhttp3.Response;
import sumiya.Network;

/**
 * Stands in front of the class of the same name in compat.jar, which can only ask a
 * program that solves challenges and otherwise calls every refusal of a Cloudflare server
 * one. This one tells them apart and solves nothing: a challenge is for the reader.
 * Extensions look for this class in the list of interceptors, and move it.
 */
public final class CloudflareInterceptor implements Interceptor {
    public CloudflareInterceptor(Function1<? super String, Unit> setUserAgent) {}

    @Override
    public Response intercept(Chain chain) throws IOException {
        return Network.watch(chain);
    }
}

package sumiya;

import android.content.Context;
import android.os.Looper;
import android.webkit.WebView;
import eu.kanade.tachiyomi.App;
import eu.kanade.tachiyomi.AppModuleKt;
import eu.kanade.tachiyomi.network.NetworkHelper;
import java.io.IOException;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.net.URL;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.locks.LockSupport;
import kotlin.LazyKt;
import okhttp3.Cache;
import okhttp3.OkHttpClient;
import org.json.JSONObject;
import suwayomi.tachidesk.manga.impl.util.ChildFirstURLClassLoader;
import suwayomi.tachidesk.server.ApplicationDirs;
import suwayomi.tachidesk.server.ServerConfig;
import suwayomi.tachidesk.server.ServerSetupKt;
import suwayomi.tachidesk.server.util.ConfigTypeRegistration;
import xyz.nulldev.androidcompat.AndroidCompatInitializer;
import xyz.nulldev.androidcompat.AndroidCompatModuleKt;
import xyz.nulldev.androidcompat.androidimpl.CustomContext;
import xyz.nulldev.androidcompat.io.sharedprefs.JavaSharedPreferences;
import xyz.nulldev.ts.config.ConfigManagerModuleKt;
import xyz.nulldev.ts.config.GlobalConfigManager;

/** The Android classes extensions expect, set up once per process. */
final class Compat {
    private static final long CACHE = 24L << 20;
    private static Path home;
    private static boolean started;

    private Compat() {}

    static void prepare(String folder) {
        home = Path.of(folder);
        Locale.setDefault(Locale.ENGLISH);
        // Pictures are taken apart in memory; no temporary file for each.
        javax.imageio.ImageIO.setUseCache(false);
    }

    static synchronized void start() throws Exception {
        if (started) {
            return;
        }
        Files.createDirectories(home.resolve("cache"));
        var looper = new Thread(Compat::loop, "main-looper");
        looper.setDaemon(true);
        looper.start();
        ConfigTypeRegistration.INSTANCE.registerCustomTypes();
        var config = GlobalConfigManager.INSTANCE;
        config.registerModule(ServerConfig.Companion.register(config::getConfig));
        var app = new App();
        var koin = org.koin.core.KoinApplication.Companion.init();
        koin.modules(AppModuleKt.createAppModule(app), AndroidCompatModuleKt.androidCompatModule(),
            ConfigManagerModuleKt.configManagerModule(), ServerSetupKt.serverModule(new ApplicationDirs()));
        org.koin.core.context.DefaultContextExtKt.startKoin(koin);
        new AndroidCompatInitializer().init();
        // There is no embedded browser. Saying so at once beats waiting for one to appear.
        WebView.setProviderFactory(view -> {
            var refusal = new Failure.Browser();
            // The looper logs what a posted action throws and goes on; nobody else hears it.
            Host.stranded(refusal);
            throw refusal;
        });
        ServerSetupKt.getAndroidCompat().startApp(app);
        keepAnswers();
        started = true;
    }

    static Context context() {
        return new CustomContext();
    }

    /** The code of an extension. It finds its own classes before ours. */
    static ClassLoader open(JSONObject request) throws Exception {
        URL jar = Path.of(request.getString("jar")).toUri().toURL();
        return new ChildFirstURLClassLoader(new URL[] {jar}, Host.class.getClassLoader());
    }

    /** Work on a package before anyone trusts it. */
    static JSONObject inspect(String op, JSONObject request) throws Exception {
        if (op.equals("verify")) {
            return Verifier.verify(request);
        }
        Verifier.convert(Path.of(request.getString("apk")), Path.of(request.getString("out")));
        return new JSONObject();
    }

    static NetworkHelper helper() {
        return org.koin.core.context.GlobalContext.INSTANCE.get()
            .get(kotlin.jvm.JvmClassMappingKt.getKotlinClass(NetworkHelper.class), null, null);
    }

    /** Give the client AndroidCompat makes a lasting cache instead of a new one each time. */
    private static void keepAnswers() throws Exception {
        var helper = helper();
        OkHttpClient made = helper.getClient();
        var builder = made.newBuilder();
        var old = made.cache();
        if (old != null) {
            Files.deleteIfExists(old.directory().toPath());
        }
        builder.cache(new Cache(home.resolve("cache").resolve("http").toFile(), CACHE));
        builder.cookieJar(new CheckedCookies(made.cookieJar(), helper.getCookieStore()));
        OkHttpClient client = builder.build();
        for (String name : new String[] {"client$delegate", "cloudflareClient$delegate"}) {
            var field = NetworkHelper.class.getDeclaredField(name);
            field.setAccessible(true);
            field.set(helper, LazyKt.lazyOf(client));
        }
    }

    /** Whether a server that could not be reached is on this computer, where a container may not go. */
    static boolean nearby(String host) {
        if (!Boolean.getBoolean("sumiya.contained")) {
            return false;
        }
        try {
            var address = InetAddress.getByName(host);
            return address.isLoopbackAddress() || NetworkInterface.getByInetAddress(address) != null;
        } catch (IOException e) {
            return false;
        }
    }

    private static void loop() {
        Looper.prepareMainLooper();
        while (true) {
            try {
                Looper.loop();
                return;
            } catch (Throwable e) {
                // One posted action failed. The others still need this thread.
                e.printStackTrace();
            }
        }
    }

    /**
     * Wait until every preference file has been written. `apply` saves in the background,
     * and AndroidCompat 2.4.2373 tells only its own private fields when it is done.
     */
    static void flush() throws Exception {
        List<AtomicBoolean> pending = new ArrayList<>();
        synchronized (Compat.class) {
            if (!started) {
                return;
            }
            var context = ServerSetupKt.getAndroidCompat().getContext();
            var known = context.getClass().getDeclaredField("prefs");
            known.setAccessible(true);
            var fields = new ArrayList<java.lang.reflect.Field>();
            for (String name : new String[] {"pendingAsyncSave", "dirty"}) {
                var field = JavaSharedPreferences.class.getDeclaredField(name);
                field.setAccessible(true);
                fields.add(field);
            }
            synchronized (context) {
                for (Object file : ((Map<?, ?>) known.get(context)).values()) {
                    if (file instanceof JavaSharedPreferences) {
                        for (var field : fields) {
                            pending.add((AtomicBoolean) field.get(file));
                        }
                    }
                }
            }
        }
        long deadline = System.nanoTime() + 5_000_000_000L;
        while (pending.stream().anyMatch(AtomicBoolean::get)) {
            if (System.nanoTime() > deadline) {
                throw new IOException("the preferences could not be written");
            }
            LockSupport.parkNanos(2_000_000);
        }
    }
}

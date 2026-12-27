package sumiya;

import android.content.Context;
import android.content.ContextWrapper;
import android.content.SharedPreferences;
import java.lang.reflect.Proxy;
import java.util.HashMap;

/** Only PersistentCookieStore expects the desktop form of set keys (domain.size, domain.0, ...). */
final class CookieContext extends ContextWrapper {
    CookieContext(Context context) {
        super(context);
    }

    @Override
    public SharedPreferences getSharedPreferences(String name, int mode) {
        var file = super.getSharedPreferences(name, mode);
        return (SharedPreferences) Proxy.newProxyInstance(SharedPreferences.class.getClassLoader(),
            new Class<?>[] {SharedPreferences.class}, (proxy, method, args) -> {
                if (!method.getName().equals("getAll")) {
                    return method.invoke(file, args);
                }
                var keys = new HashMap<String, Integer>();
                file.getAll().forEach((domain, value) -> {
                    if (value instanceof java.util.Set<?> set) {
                        keys.put(domain + ".size", set.size());
                    }
                });
                return keys;
            });
    }
}

package uy.kohesive.injekt.api;

import java.lang.reflect.Type;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import kotlin.jvm.functions.Function0;

/**
 * Stands in for the class of the same name in compat.jar, which brings a whole container for
 * the handful of things extensions ask for.
 */
public class KoinRegistrar implements InjektRegistrar {
    private static final Map<Type, Object> known = new ConcurrentHashMap<>();

    public static void put(Type type, Object instance) {
        known.put(type, instance);
    }

    @Override
    public <T> boolean hasFactory(TypeReference<T> type) {
        return known.containsKey(type.getType());
    }

    @Override
    public <R> R getInstance(Type type) {
        R found = getInstanceOrNull(type);
        if (found == null) {
            throw new IllegalStateException("nothing registered for " + type);
        }
        return found;
    }

    @Override
    @SuppressWarnings("unchecked")
    public <R> R getInstanceOrNull(Type type) {
        return (R) known.get(type);
    }

    @Override
    public <R> R getInstanceOrElse(Type type, R otherwise) {
        R found = getInstanceOrNull(type);
        return found == null ? otherwise : found;
    }

    @Override
    public <R> R getInstanceOrElse(Type type, Function0<? extends R> otherwise) {
        R found = getInstanceOrNull(type);
        return found == null ? otherwise.invoke() : found;
    }

    @Override
    public <R, K> R getKeyedInstance(Type type, K key) {
        return getInstance(type);
    }

    @Override
    public <R, K> R getKeyedInstanceOrElse(Type type, K key, R otherwise) {
        return getInstanceOrElse(type, otherwise);
    }

    @Override
    public <R, K> R getKeyedInstanceOrElse(Type type, K key, Function0<? extends R> otherwise) {
        return getInstanceOrElse(type, otherwise);
    }

    @Override
    public <R, K> R getKeyedInstanceOrNull(Type type, K key) {
        return getInstanceOrNull(type);
    }
}

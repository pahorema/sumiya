package sumiya;

import android.content.SharedPreferences;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Preferences and cookies of an extension. They live here and are written by the application. */
final class Preferences implements SharedPreferences {
    private static final Map<String, Preferences> open = new HashMap<>();

    private final String name;
    private final Map<String, Object> values = new HashMap<>();
    private final Set<OnSharedPreferenceChangeListener> listeners = new LinkedHashSet<>();
    private boolean changed;

    private Preferences(String name) {
        this.name = name;
        try {
            byte[] saved = Away.read(name);
            if (saved.length > 0) {
                restore(new JSONObject(new String(saved, StandardCharsets.UTF_8)));
            }
        } catch (IOException | JSONException e) {
            // As on Android: a file that cannot be read is an empty one.
            Failure.print(e);
        }
    }

    static Preferences of(String name) {
        synchronized (open) {
            return open.computeIfAbsent(name, Preferences::new);
        }
    }

    /** Write what changed. Returns once the application has it. */
    static void flush() throws IOException {
        List<Preferences> all;
        synchronized (open) {
            all = new ArrayList<>(open.values());
        }
        for (var one : all) {
            one.save();
        }
    }

    // Every value with a letter for its type, which JSON alone would lose.
    private void restore(JSONObject saved) throws JSONException {
        for (var keys = saved.keys(); keys.hasNext(); ) {
            String key = keys.next();
            var pair = saved.getJSONArray(key);
            values.put(key, switch (pair.getString(0)) {
                case "s" -> pair.getString(1);
                case "b" -> pair.getBoolean(1);
                case "i" -> pair.getInt(1);
                case "l" -> Long.parseLong(pair.getString(1));
                case "f" -> Float.parseFloat(pair.getString(1));
                default -> {
                    var set = new HashSet<String>();
                    var items = pair.getJSONArray(1);
                    for (int i = 0; i < items.length(); i++) {
                        set.add(items.getString(i));
                    }
                    yield set;
                }
            });
        }
    }

    private static JSONArray pair(Object value) {
        var pair = new JSONArray();
        if (value instanceof String s) {
            pair.put("s").put(s);
        } else if (value instanceof Boolean b) {
            pair.put("b").put(b.booleanValue());
        } else if (value instanceof Integer i) {
            pair.put("i").put(i.intValue());
        } else if (value instanceof Long l) {
            pair.put("l").put(l.toString());
        } else if (value instanceof Float f) {
            pair.put("f").put(f.toString());
        } else {
            var items = new JSONArray();
            for (Object item : (Set<?>) value) {
                items.put(item);
            }
            pair.put("t").put(items);
        }
        return pair;
    }

    private synchronized void save() throws IOException {
        if (!changed) {
            return;
        }
        var out = new JSONObject();
        try {
            for (var entry : values.entrySet()) {
                out.put(entry.getKey(), pair(entry.getValue()));
            }
        } catch (JSONException e) {
            throw new IOException(e);
        }
        Away.write(name, out.toString().getBytes(StandardCharsets.UTF_8));
        changed = false;
    }

    private synchronized <T> T get(Class<T> type, String key, T otherwise) {
        Object value = values.get(key);
        return value == null ? otherwise : type.cast(value);
    }

    @Override
    public synchronized Map<String, ?> getAll() {
        return new HashMap<>(values);
    }

    @Override
    public String getString(String key, String otherwise) {
        return get(String.class, key, otherwise);
    }

    @Override
    @SuppressWarnings("unchecked")
    public Set<String> getStringSet(String key, Set<String> otherwise) {
        Set<String> found = get(Set.class, key, null);
        return found == null ? otherwise : new HashSet<>(found);
    }

    @Override
    public int getInt(String key, int otherwise) {
        return get(Integer.class, key, otherwise);
    }

    @Override
    public long getLong(String key, long otherwise) {
        return get(Long.class, key, otherwise);
    }

    @Override
    public float getFloat(String key, float otherwise) {
        return get(Float.class, key, otherwise);
    }

    @Override
    public boolean getBoolean(String key, boolean otherwise) {
        return get(Boolean.class, key, otherwise);
    }

    @Override
    public synchronized boolean contains(String key) {
        return values.containsKey(key);
    }

    @Override
    public synchronized void registerOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener listener) {
        listeners.add(listener);
    }

    @Override
    public synchronized void unregisterOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener listener) {
        listeners.remove(listener);
    }

    @Override
    public Editor edit() {
        return new Change();
    }

    private final class Change implements Editor {
        private final Map<String, Object> edits = new HashMap<>();
        private boolean clear;

        private Editor set(String key, Object value) {
            edits.put(key, value);
            return this;
        }

        @Override
        public Editor putString(String key, String value) {
            return set(key, value);
        }

        @Override
        public Editor putStringSet(String key, Set<String> value) {
            return set(key, value == null ? null : new HashSet<>(value));
        }

        @Override
        public Editor putInt(String key, int value) {
            return set(key, value);
        }

        @Override
        public Editor putLong(String key, long value) {
            return set(key, value);
        }

        @Override
        public Editor putFloat(String key, float value) {
            return set(key, value);
        }

        @Override
        public Editor putBoolean(String key, boolean value) {
            return set(key, value);
        }

        @Override
        public Editor remove(String key) {
            return set(key, null);
        }

        @Override
        public Editor clear() {
            clear = true;
            return this;
        }

        private void merge() {
            var touched = new LinkedHashSet<String>();
            List<OnSharedPreferenceChangeListener> told;
            synchronized (Preferences.this) {
                if (clear) {
                    touched.addAll(values.keySet());
                    values.clear();
                }
                for (var edit : edits.entrySet()) {
                    Object before = edit.getValue() == null
                        ? values.remove(edit.getKey())
                        : values.put(edit.getKey(), edit.getValue());
                    if (!Objects.equals(before, edit.getValue())) {
                        touched.add(edit.getKey());
                    }
                }
                changed |= !touched.isEmpty();
                told = new ArrayList<>(listeners);
            }
            for (var listener : told) {
                for (String key : touched) {
                    listener.onSharedPreferenceChanged(Preferences.this, key);
                }
            }
        }

        @Override
        public boolean commit() {
            merge();
            try {
                save();
                return true;
            } catch (IOException e) {
                Failure.print(e);
                return false;
            }
        }

        @Override
        public void apply() {
            merge();
            Host.threads.execute(() -> {
                try {
                    save();
                } catch (IOException e) {
                    // Tried again with the next change, and when the process ends.
                    Failure.print(e);
                }
            });
        }
    }
}

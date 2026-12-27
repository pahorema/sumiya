package sumiya;

import androidx.preference.EditTextPreference;
import androidx.preference.ListPreference;
import androidx.preference.MultiSelectListPreference;
import androidx.preference.Preference;
import androidx.preference.PreferenceScreen;
import androidx.preference.TwoStatePreference;
import eu.kanade.tachiyomi.source.ConfigurableSource;
import eu.kanade.tachiyomi.source.Source;
import eu.kanade.tachiyomi.source.model.Filter;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.function.BiConsumer;
import java.util.regex.Pattern;
import java.util.stream.Collectors;
import org.json.JSONArray;
import org.json.JSONObject;

/** Filters and preferences of a source as plain controls, and the way back. */
final class Controls {
    private static final int DEPTH = 8;
    private static final int MOST = 5000;
    private static final Pattern SECRET = Pattern.compile(
        "password|passwd|passcode|token|secret|api.?key|cookie|credential|session", Pattern.CASE_INSENSITIVE);

    private Controls() {}

    // ── Filters ──
    // A key is the position of the filter followed by its name: "3.12:Action". Some
    // extensions add filters once they have learned them from the site, so a key made
    // from the earlier list is then found again by name.

    static JSONArray describe(List<?> filters) {
        var out = new JSONArray();
        walk(filters, "", "", 0, (at, filter) -> {
            JSONObject field = field(filter);
            if (field != null) {
                out.put(field.put("key", at[0]).put("title", at[1]));
            }
        });
        return out;
    }

    static void apply(List<?> filters, JSONArray edits) {
        if (edits.length() == 0) {
            return;
        }
        var known = new LinkedHashMap<String, Filter<?>>();
        walk(filters, "", "", 0, (at, filter) -> known.put(at[0], filter));
        for (int i = 0; i < edits.length(); i++) {
            var edit = edits.getJSONArray(i);
            String key = edit.getString(0);
            Filter<?> filter = known.get(key);
            if (filter == null) {
                String name = key.substring(key.indexOf(':') + 1);
                var same = known.entrySet().stream()
                    .filter(e -> e.getKey().substring(e.getKey().indexOf(':') + 1).equals(name))
                    .collect(Collectors.toList());
                if (same.size() != 1) {
                    throw new Failure("invalid", "the source no longer has the filter " + key);
                }
                filter = same.get(0).getValue();
            }
            set(filter, edit.get(1));
        }
    }

    private static void walk(List<?> list, String prefix, String group, int depth,
        BiConsumer<String[], Filter<?>> visit) {
        if (depth > DEPTH || list.size() > MOST) {
            throw new Failure("answer", "too many filters");
        }
        for (int i = 0; i < list.size(); i++) {
            if (!(list.get(i) instanceof Filter<?> filter)) {
                continue;
            }
            if (filter instanceof Filter.Group<?> inner) {
                walk(inner.getState(), prefix + i + ".", group + filter.getName() + " / ", depth + 1, visit);
            } else {
                visit.accept(new String[] {prefix + i + ":" + filter.getName(), group + filter.getName()}, filter);
            }
        }
    }

    private static JSONObject field(Filter<?> filter) {
        var out = new JSONObject();
        if (filter instanceof Filter.Header || filter instanceof Filter.Separator) {
            return out.put("type", "label");
        } else if (filter instanceof Filter.Text text) {
            return out.put("type", "text").put("value", Objects.toString(text.getState(), ""));
        } else if (filter instanceof Filter.CheckBox box) {
            return out.put("type", "toggle").put("value", box.getState());
        } else if (filter instanceof Filter.TriState tri) {
            return out.put("type", "tri").put("value", tri.getState());
        } else if (filter instanceof Filter.Select<?> select) {
            return out.put("type", "select").put("value", select.getState())
                .put("choices", Host.array(select.getDisplayValues()));
        } else if (filter instanceof Filter.Sort sort) {
            var choices = new JSONArray();
            for (String name : sort.getValues()) {
                choices.put(name + " ↑").put(name + " ↓");
            }
            var now = sort.getState();
            int value = now == null ? -1 : now.getIndex() * 2 + (now.getAscending() ? 0 : 1);
            return out.put("type", "select").put("value", value).put("choices", choices);
        }
        return null;
    }

    private static void set(Filter<?> filter, Object value) {
        if (filter instanceof Filter.Text text && value instanceof String s) {
            text.setState(s);
        } else if (filter instanceof Filter.CheckBox box && value instanceof Boolean b) {
            box.setState(b);
        } else if (filter instanceof Filter.TriState tri && value instanceof Number n) {
            tri.setState(index(n, 3));
        } else if (filter instanceof Filter.Select<?> select && value instanceof Number n) {
            select.setState(index(n, select.getValues().length));
        } else if (filter instanceof Filter.Sort sort && value instanceof Number n) {
            int choice = index(n, sort.getValues().length * 2);
            sort.setState(new Filter.Sort.Selection(choice / 2, choice % 2 == 0));
        } else {
            throw new Failure("invalid", "wrong value for the filter " + filter.getName());
        }
    }

    private static int index(Number value, int length) {
        if (value.longValue() < 0 || value.longValue() >= length) {
            throw new Failure("invalid", "choice " + value + " of " + length);
        }
        return value.intValue();
    }

    // ── Preferences ──

    static JSONArray preferences(Source source, JSONArray edits) {
        if (!(source instanceof ConfigurableSource configurable)) {
            return new JSONArray();
        }
        if (edits != null && edits.length() > 0) {
            var wanted = new HashMap<String, Object>();
            for (int i = 0; i < edits.length(); i++) {
                var edit = edits.getJSONArray(i);
                wanted.put(edit.getString(0), edit.get(1));
            }
            for (Preference preference : screen(configurable).getPreferences()) {
                change(preference, wanted);
            }
            if (!wanted.isEmpty()) {
                throw new Failure("invalid", "unknown preferences " + wanted.keySet());
            }
        }
        // Built again: one choice often changes the text, or the presence, of others.
        var out = new JSONArray();
        int index = 0;
        for (Preference preference : screen(configurable).getPreferences()) {
            show(preference, index++, out);
        }
        return out;
    }

    private static PreferenceScreen screen(ConfigurableSource source) {
        var screen = new PreferenceScreen(Compat.context());
        screen.setSharedPreferences(source.getSourcePreferences());
        source.setupPreferenceScreen(screen);
        return screen;
    }

    /** Take what concerns this preference out of `wanted` and save it. */
    private static void change(Preference preference, Map<String, Object> wanted) {
        String key = preference.getKey();
        if (key == null || !preference.getVisible() || !preference.isEnabled()) {
            return;
        }
        Object fresh;
        if (preference instanceof MultiSelectListPreference multi) {
            var chosen = chosen(multi);
            boolean touched = false;
            for (CharSequence value : multi.getEntryValues()) {
                Object edit = wanted.remove(key + "#" + value);
                if (edit != null) {
                    touched = true;
                    if (Boolean.TRUE.equals(edit)) {
                        chosen.add(value.toString());
                    } else {
                        chosen.remove(value.toString());
                    }
                }
            }
            if (!touched) {
                return;
            }
            fresh = chosen;
        } else {
            Object edit = wanted.remove(key);
            if (edit == null) {
                return;
            }
            if (preference instanceof TwoStatePreference && edit instanceof Boolean) {
                fresh = edit;
            } else if (preference instanceof ListPreference list && edit instanceof Number n) {
                fresh = list.getEntryValues()[index(n, list.getEntryValues().length)].toString();
            } else if (preference instanceof EditTextPreference && edit instanceof String) {
                fresh = edit;
            } else {
                throw new Failure("invalid", "wrong value for the preference " + key);
            }
        }
        // As on Android: a listener that says no has either refused the value or already
        // stored it its own way. The answer shows which.
        if (preference.callChangeListener(fresh)) {
            preference.saveNewValue(fresh);
        }
    }

    private static void show(Preference preference, int index, JSONArray out) {
        if (!preference.getVisible()) {
            return;
        }
        String key = preference.getKey();
        String title = Objects.toString(preference.getTitle(), Objects.toString(key, ""));
        String summary = Objects.toString(preference.getSummary(), "");
        var field = new JSONObject();
        if (key == null || !preference.isEnabled()) {
            field.put("type", "label");
        } else if (preference instanceof TwoStatePreference) {
            field.put("type", "toggle").put("value", Boolean.TRUE.equals(preference.getCurrentValue()));
        } else if (preference instanceof ListPreference list) {
            CharSequence[] values = Objects.requireNonNullElse(list.getEntryValues(), new CharSequence[0]);
            CharSequence[] names = Objects.requireNonNullElse(list.getEntries(), values);
            Object now = preference.getCurrentValue();
            int selected = -1;
            for (int i = 0; i < values.length; i++) {
                if (values[i].toString().equals(now)) {
                    selected = i;
                }
            }
            // Android writes the chosen entry where the summary says so.
            summary = summary.replace("%s", selected >= 0 && selected < names.length ? names[selected] : "");
            field.put("type", "select").put("value", selected).put("choices", Host.array(List.of(names)));
        } else if (preference instanceof MultiSelectListPreference multi) {
            var chosen = chosen(multi);
            CharSequence[] values = multi.getEntryValues();
            CharSequence[] names = Objects.requireNonNullElse(multi.getEntries(), values);
            for (int i = 0; i < values.length; i++) {
                var item = new JSONObject().put("key", key + "#" + values[i])
                    .put("title", title + " / " + (i < names.length ? names[i] : values[i]))
                    .put("type", "toggle").put("value", chosen.contains(values[i].toString()));
                if (i == 0 && !summary.trim().isEmpty()) {
                    item.put("summary", summary);
                }
                out.put(item);
            }
            return;
        } else if (preference instanceof EditTextPreference edit) {
            String saved = Objects.toString(preference.getCurrentValue(), "");
            boolean secret = secret(edit, key, title);
            // The text stays here: it may be a password. The caller only learns that one
            // is saved, and does not learn it from a summary that repeats it.
            if (secret && !saved.isEmpty() && summary.contains(saved)) {
                summary = "";
            }
            field.put("type", "text").put("value", "").put("secret", secret).put("saved", !saved.isEmpty());
        } else {
            // A text or a button of the extension's own making: shown, not operated.
            field.put("type", "label");
        }
        if (!summary.trim().isEmpty()) {
            field.put("summary", summary);
        }
        out.put(field.put("key", key == null ? "label-" + index : key).put("title", title));
    }

    private static Set<String> chosen(MultiSelectListPreference multi) {
        var out = new LinkedHashSet<String>();
        if (multi.getCurrentValue() instanceof Set<?> set) {
            set.forEach(value -> out.add(value.toString()));
        }
        return out;
    }

    private static boolean secret(EditTextPreference edit, String key, String title) {
        if (SECRET.matcher(key).find() || SECRET.matcher(title).find()) {
            return true;
        }
        var bind = edit.getOnBindEditTextListener();
        if (bind == null) {
            return false;
        }
        try {
            var box = new android.widget.EditText(edit.getContext());
            bind.onBindEditText(box);
            int variation = box.getInputType() & android.text.InputType.TYPE_MASK_VARIATION;
            return variation == android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD
                || variation == android.text.InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
                || variation == android.text.InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
                || variation == android.text.InputType.TYPE_NUMBER_VARIATION_PASSWORD;
        } catch (Throwable e) {
            // The text box is only partly there. Its name has already been looked at.
            return false;
        }
    }
}

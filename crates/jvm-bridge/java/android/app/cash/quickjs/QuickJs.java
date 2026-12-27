package app.cash.quickjs;

import java.io.Closeable;
import java.nio.charset.StandardCharsets;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import sumiya.Client;

/**
 * Stands in for the class of the same name in compat.jar, which brings an engine for desktops.
 * The one here is that of the browser of the system, in a page with nothing in it.
 */
public final class QuickJs implements Closeable {
    private final long number = Client.page();

    private QuickJs() {}

    public static QuickJs create() {
        return new QuickJs();
    }

    public Object evaluate(String script, String fileName) {
        return evaluate(script);
    }

    public Object evaluate(String script) {
        try {
            var said = new JSONObject(Client.run(number, "(function(){try{return{ok:(0,eval)("
                + JSONObject.quote(script) + ")}}catch(e){return{error:String(e)}}})()"));
            if (said.has("error")) {
                throw new QuickJsException(said.getString("error"), null);
            }
            return value(said.opt("ok"));
        } catch (JSONException e) {
            throw new QuickJsException("no answer from the script", e);
        }
    }

    private static Object value(Object found) throws JSONException {
        if (found instanceof JSONArray list) {
            var out = new Object[list.length()];
            for (int i = 0; i < out.length; i++) {
                out[i] = value(list.get(i));
            }
            return out;
        }
        return found == JSONObject.NULL || found instanceof JSONObject ? null : found;
    }

    public byte[] compile(String script, String fileName) {
        return script.getBytes(StandardCharsets.UTF_8);
    }

    public Object execute(byte[] script) {
        return evaluate(new String(script, StandardCharsets.UTF_8));
    }

    public <T> void set(String name, Class<T> type, T object) {
        throw new UnsupportedOperationException("objects of the extension inside its scripts");
    }

    @Override
    public void close() {
        Client.leave(number);
    }
}

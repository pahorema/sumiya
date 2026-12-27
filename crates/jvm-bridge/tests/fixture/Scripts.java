package sumiya;

import app.cash.quickjs.QuickJs;
import java.nio.charset.StandardCharsets;
import org.graalvm.polyglot.Context;
import org.json.JSONObject;

/** Give the Android bridge the desktop JavaScript engine instead of a page on a phone. */
final class Scripts {
    public static void main(String[] args) {
        try (var engine = Context.create("js"); var js = QuickJs.create()) {
            Away.application = request -> {
                if (request[0].equals("leave")) {
                    return null;
                }
                var script = new String((byte[]) request[2], StandardCharsets.UTF_8);
                var answer = engine.eval("js", "JSON.stringify({ok:(0,eval)(" + JSONObject.quote(script) + ")})");
                return answer.asString().getBytes(StandardCharsets.UTF_8);
            };
            js.evaluate("function run(){ return decode(1) }");
            js.evaluate("function decode(n){ return n + 41 }");
            expect(42, js.evaluate("run()"));
            js.evaluate("var data = null; function get(){ return data }");
            js.evaluate("var data = 'chapter'");
            expect("chapter", js.evaluate("get()"));
            js.evaluate("var a = 1");
            js.evaluate("var key = 'k'");
            expect("k", js.evaluate("globalThis.key"));
            js.evaluate("'use strict'; globalThis.lib = {x: 42}");
            expect(42, js.evaluate("result = lib.x"));
        }
    }

    private static void expect(Object expected, Object result) {
        if (!expected.equals(result)) {
            throw new AssertionError("expected " + expected + ", got " + result);
        }
    }
}

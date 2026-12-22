package fixture;

/** What the package of the tests has inside. Old enough for the converter's own tools. */
public class Small {
    public String count(int to) {
        StringBuilder out = new StringBuilder();
        for (int i = 0; i < to; i++) {
            out.append(i).append(' ');
        }
        return out.toString().trim();
    }
}

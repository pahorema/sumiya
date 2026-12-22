package sumiya;

import ch.qos.logback.classic.Level;
import ch.qos.logback.classic.Logger;
import ch.qos.logback.classic.LoggerContext;
import ch.qos.logback.classic.spi.ILoggingEvent;
import ch.qos.logback.classic.spi.ThrowableProxy;
import ch.qos.logback.classic.util.LogbackMDCAdapter;
import ch.qos.logback.core.AppenderBase;
import org.slf4j.ILoggerFactory;
import org.slf4j.IMarkerFactory;
import org.slf4j.helpers.BasicMarkerFactory;
import org.slf4j.spi.MDCAdapter;
import org.slf4j.spi.SLF4JServiceProvider;

/**
 * Logging without a configuration file to look for and parse, a tenth of a second at each
 * start. Chosen with the property slf4j.provider. Suwayomi expects Logback's own context.
 */
public final class Logs implements SLF4JServiceProvider {
    private final LoggerContext context = new LoggerContext();
    private final IMarkerFactory markers = new BasicMarkerFactory();
    private final LogbackMDCAdapter notes = new LogbackMDCAdapter();

    @Override
    public void initialize() {
        context.setMDCAdapter(notes);
        var print = new AppenderBase<ILoggingEvent>() {
            @Override
            protected void append(ILoggingEvent event) {
                System.out.println(event.getLoggerName() + ": " + event.getFormattedMessage());
                if (event.getThrowableProxy() instanceof ThrowableProxy proxy) {
                    Failure.print(proxy.getThrowable());
                }
            }
        };
        print.setContext(context);
        print.start();
        var all = context.getLogger(Logger.ROOT_LOGGER_NAME);
        all.setLevel(Level.WARN);
        all.addAppender(print);
        context.start();
    }

    @Override
    public ILoggerFactory getLoggerFactory() {
        return context;
    }

    @Override
    public IMarkerFactory getMarkerFactory() {
        return markers;
    }

    @Override
    public MDCAdapter getMDCAdapter() {
        return notes;
    }

    @Override
    public String getRequestedApiVersion() {
        return "2.0.99";
    }
}

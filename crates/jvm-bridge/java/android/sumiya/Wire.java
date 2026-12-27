package sumiya;

import android.system.ErrnoException;
import android.system.Os;
import android.system.OsConstants;
import android.system.StructPollfd;
import java.io.FileDescriptor;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.net.SocketAddress;
import java.net.SocketException;
import java.net.SocketImpl;
import java.net.SocketOptions;
import java.net.SocketTimeoutException;
import javax.net.SocketFactory;

/** A connection the application opened. The system's TLS works on its descriptor directly. */
final class Wire extends SocketImpl {
    private AutoCloseable owner;
    private int patience;
    private volatile boolean closed;

    /** Sockets for OkHttp, not connected yet. */
    static final class Factory extends SocketFactory {
        @Override
        public Socket createSocket() throws SocketException {
            return new Socket(new Wire()) {};
        }

        @Override
        public Socket createSocket(String host, int port) throws IOException {
            return createSocket(Away.resolve(host).get(0), port);
        }

        @Override
        public Socket createSocket(InetAddress host, int port) throws IOException {
            var socket = createSocket();
            socket.connect(new InetSocketAddress(host, port));
            return socket;
        }

        @Override
        public Socket createSocket(String host, int port, InetAddress local, int from) throws IOException {
            return createSocket(host, port);
        }

        @Override
        public Socket createSocket(InetAddress host, int port, InetAddress local, int from) throws IOException {
            return createSocket(host, port);
        }
    }

    @Override
    protected void create(boolean stream) throws IOException {
        if (!stream) {
            throw new SocketException("only connections");
        }
    }

    @Override
    protected void connect(SocketAddress to, int timeout) throws IOException {
        var target = (InetSocketAddress) to;
        if (target.isUnresolved()) {
            throw new java.net.UnknownHostException(target.getHostString());
        }
        address = target.getAddress();
        port = target.getPort();
        var made = new FileDescriptor[1];
        var owner = Away.connect(target, timeout, made);
        synchronized (this) {
            this.owner = owner;
            fd = made[0];
        }
        if (closed) {
            close();
            throw new SocketException("Socket closed");
        }
    }

    @Override
    protected void connect(String host, int port) throws IOException {
        connect(new InetSocketAddress(Away.resolve(host).get(0), port), 0);
    }

    @Override
    protected void connect(InetAddress address, int port) throws IOException {
        connect(new InetSocketAddress(address, port), 0);
    }

    /** Wait until it can be read or written, no longer than asked. */
    private void ready(int events, int limit) throws IOException {
        var wait = new StructPollfd();
        wait.fd = fd;
        wait.events = (short) events;
        try {
            int many;
            do {
                if (closed) {
                    throw new SocketException("Socket closed");
                }
                many = 0;
                try {
                    many = Os.poll(new StructPollfd[] {wait}, limit == 0 ? -1 : limit);
                } catch (ErrnoException e) {
                    if (e.errno != OsConstants.EINTR) {
                        throw e;
                    }
                    continue;
                }
                if (many == 0) {
                    throw new SocketTimeoutException("Read timed out");
                }
            } while (many == 0);
        } catch (ErrnoException e) {
            throw broken(e);
        }
    }

    private IOException broken(ErrnoException e) {
        return new SocketException(closed ? "Socket closed" : e.getMessage());
    }

    @Override
    protected InputStream getInputStream() {
        return new InputStream() {
            @Override
            public int read() throws IOException {
                byte[] one = new byte[1];
                return read(one, 0, 1) < 0 ? -1 : one[0] & 0xff;
            }

            @Override
            public int read(byte[] into, int from, int count) throws IOException {
                if (count == 0) {
                    return 0;
                }
                while (true) {
                    ready(OsConstants.POLLIN, patience);
                    try {
                        int read = Os.read(fd, into, from, count);
                        return read == 0 ? -1 : read;
                    } catch (ErrnoException e) {
                        if (e.errno != OsConstants.EINTR && e.errno != OsConstants.EAGAIN) {
                            throw broken(e);
                        }
                    }
                }
            }

            @Override
            public void close() throws IOException {
                Wire.this.close();
            }
        };
    }

    @Override
    protected OutputStream getOutputStream() {
        return new OutputStream() {
            @Override
            public void write(int b) throws IOException {
                write(new byte[] {(byte) b}, 0, 1);
            }

            @Override
            public void write(byte[] bytes, int from, int count) throws IOException {
                int end = from + count;
                while (from < end) {
                    ready(OsConstants.POLLOUT, 0);
                    try {
                        from += Os.write(fd, bytes, from, end - from);
                    } catch (ErrnoException e) {
                        if (e.errno != OsConstants.EINTR && e.errno != OsConstants.EAGAIN) {
                            throw broken(e);
                        }
                    }
                }
            }

            @Override
            public void close() throws IOException {
                Wire.this.close();
            }
        };
    }

    @Override
    protected int available() {
        return 0;
    }

    @Override
    protected synchronized void close() throws IOException {
        closed = true;
        var held = owner;
        owner = null;
        if (held == null) {
            return;
        }
        shut(OsConstants.SHUT_RDWR);
        try {
            held.close();
        } catch (Exception e) {
            throw new IOException(e);
        }
    }

    /** Also wakes whoever waits for it. */
    private void shut(int way) {
        try {
            Os.shutdown(fd, way);
        } catch (ErrnoException e) {
            // The other side was first.
        }
    }

    @Override
    protected void shutdownInput() {
        shut(OsConstants.SHUT_RD);
    }

    @Override
    protected void shutdownOutput() {
        shut(OsConstants.SHUT_WR);
    }

    @Override
    public void setOption(int option, Object value) {
        if (option == SocketOptions.SO_TIMEOUT) {
            patience = (Integer) value;
        }
    }

    @Override
    public Object getOption(int option) {
        return switch (option) {
            case SocketOptions.SO_TIMEOUT -> patience;
            case SocketOptions.TCP_NODELAY -> true;
            case SocketOptions.SO_LINGER -> -1;
            case SocketOptions.SO_BINDADDR -> InetAddress.getLoopbackAddress();
            case SocketOptions.SO_RCVBUF, SocketOptions.SO_SNDBUF -> 64 << 10;
            case SocketOptions.IP_TOS -> 0;
            default -> false;
        };
    }

    @Override
    protected void sendUrgentData(int data) throws IOException {
        throw new SocketException("no urgent data");
    }

    @Override
    protected void bind(InetAddress host, int port) throws IOException {
        throw new SocketException("no servers here");
    }

    @Override
    protected void listen(int backlog) throws IOException {
        throw new SocketException("no servers here");
    }

    @Override
    protected void accept(SocketImpl socket) throws IOException {
        throw new SocketException("no servers here");
    }
}

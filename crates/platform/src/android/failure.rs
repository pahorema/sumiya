use std::io::ErrorKind;

pub(super) fn kind(name: &str, msg: &str) -> ErrorKind {
    match name.rsplit('.').next().unwrap_or_default() {
        "FileNotFoundException" => ErrorKind::NotFound,
        "FileAlreadyExistsException" => ErrorKind::AlreadyExists,
        "TimeoutException" | "SocketTimeoutException" | "DocumentIO$Unconfirmed" => {
            ErrorKind::TimedOut
        }
        // Interrupted means retry. A cancelled request must end instead.
        "InterruptedIOException" | "OperationCanceledException" => ErrorKind::ConnectionAborted,
        "OutOfMemoryError" => ErrorKind::OutOfMemory,
        "SecurityException" => ErrorKind::PermissionDenied,
        "UnsupportedOperationException" => ErrorKind::Unsupported,
        "IllegalArgumentException" if msg.contains("Missing file") => ErrorKind::NotFound,
        _ => ErrorKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Read};

    #[test]
    fn cancelling_a_document_header_read_stops_after_one_request() {
        struct Header(&'static str, usize);
        impl Read for Header {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                self.1 += 1;
                assert_eq!(self.1, 1, "retried a cancelled open");
                Err(kind(self.0, "").into())
            }
        }
        for name in [
            "java.io.InterruptedIOException",
            "android.os.OperationCanceledException",
        ] {
            let mut reader = Header(name, 0);
            let error = reader.read_exact(&mut [0; 8]).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::ConnectionAborted);
            assert_eq!(reader.1, 1);
        }
    }
}

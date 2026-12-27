//! Secrets are sealed before writing, with DPAPI on Windows or a key from the desktop
//! keyring or the Android keystore. Without a keyring, Linux keeps the key in a private file.
use crate::Result;

/// Implemented by the platform layer.
pub trait SecretStore: Send + Sync + 'static {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>>;
    /// Fails with [`crate::ErrorKind::Auth`] when the value was sealed by another
    /// account or on another computer.
    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>>;
}

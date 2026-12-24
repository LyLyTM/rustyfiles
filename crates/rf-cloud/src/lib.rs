//! rf-cloud — S3-compatible cloud storage core for rustyfiles.
//!
//! One SigV4 client covers AWS S3, Cloudflare R2, MinIO / self-hosted S3
//! and Google Cloud Storage (S3 interoperability + HMAC keys). Google Drive
//! (OAuth) is a later phase; see docs/cloud-storage.md.
//!
//! The client is blocking by design. The UI must never call it on the UI
//! thread — use [`spawn_job`] (or the app's own background executor).

pub mod client;
pub mod error;
pub mod profile;
pub mod sigv4;
pub mod xml;

pub use client::{Client, HeadObject};
pub use error::{Error, Result};
pub use profile::{Config, Credentials, Profile, Provider};

use std::sync::mpsc::{channel, Receiver};

/// Run a cloud operation on a background thread; poll the receiver from the UI.
pub fn spawn_job<T, F>(f: F) -> Receiver<Result<T>>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

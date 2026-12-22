//! What Synth Lab needs from macOS that takes Objective-C, behind a safe API. Elsewhere the crate
//! is empty.

#![cfg(target_os = "macos")]

mod open_documents;

/// What [`OpenDocuments::listen`] asks for, to show it is called on the main thread.
pub use objc2::MainThreadMarker;
pub use open_documents::OpenDocuments;

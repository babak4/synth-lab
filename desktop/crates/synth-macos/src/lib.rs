//! What Synth Lab needs from macOS that takes Objective-C, behind a safe API. Elsewhere the crate
//! is empty.

#![cfg(target_os = "macos")]

mod open_documents;

pub use open_documents::OpenDocuments;

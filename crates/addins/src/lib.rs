//! WordCraft's add-in host: the native [`wordcraft_engine::addins::AddinHost`].
//!
//! An add-in is a folder in the settings folder's `add-ins/` with an `addin.json` manifest
//! ([`manifest`]). It is installed from a folder, a manifest, a zip, or the address of either on the
//! person's own store ([`package`]), and called over JSON lines on a program's stdin and stdout, or a
//! JSON POST to an HTTPS endpoint ([`transport`]). The format is in `docs/addins.md`.
//!
//! Nothing here builds for the browser: there the engine says add-ins aren't available.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

#[cfg(not(target_arch = "wasm32"))]
mod host;
#[cfg(not(target_arch = "wasm32"))]
pub mod http;
#[cfg(not(target_arch = "wasm32"))]
pub mod manifest;
#[cfg(not(target_arch = "wasm32"))]
pub mod package;
#[cfg(not(target_arch = "wasm32"))]
pub mod transport;

#[cfg(not(target_arch = "wasm32"))]
pub use host::{Host, default_dir, install};

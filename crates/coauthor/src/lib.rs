//! WordCraft co-authoring on a server: the wire protocol shared by the client and the reference
//! server ([`protocol`]), WebSocket framing ([`ws`]), and the native client ([`client`]) that the
//! desktop app and `wordcraft-cli` install as the engine's co-authoring connector.
//!
//! Nothing that touches the network builds for the browser: there the engine says co-authoring
//! isn't available. See `docs/coauthoring-server.md`.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod protocol;
pub mod ws;

#[cfg(all(feature = "client", not(target_arch = "wasm32")))]
pub mod client;

#[cfg(all(feature = "client", not(target_arch = "wasm32")))]
pub use client::{Connector, install};

/// Without the native client (the browser) there is nothing to install: the engine says
/// co-authoring isn't available.
#[cfg(any(not(feature = "client"), target_arch = "wasm32"))]
pub fn install() {}

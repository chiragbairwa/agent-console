//! The client of the Agent Console server: the HTTP and WebSocket contract.
//!
//! This crate has no GPU and no window. It builds and tests on any machine.

pub mod config;
pub mod model;
pub mod rest;
pub mod runtime;
pub mod steps;
pub mod types;

pub use config::Endpoint;
pub use rest::Rest;
pub use runtime::{ClientEvent, Command, ConnState, start};
pub use types::*;

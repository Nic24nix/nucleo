//! Host-only test harness crate for `nucleo-mm`.
//!
//! This crate exists so pure `no_std` kernel logic can be tested on the host
//! with `cargo test` (dev profile), without adding test infrastructure to the
//! kernel binary.

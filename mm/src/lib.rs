//! Pure, `no_std` memory-management primitives for the `nucleo` kernel.
//!
//! This crate contains logic that can be unit-tested on the host (in a
//! separate test crate) without depending on hardware or bootloader state.

#![no_std]
#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(missing_docs)]

pub mod acpi;
pub mod buddy;
pub mod memmap;
pub mod paging;
pub mod time;

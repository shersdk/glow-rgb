//! Tiny, dependency-light controller for MSI motherboard LED headers, with a
//! modern GUI on top of it.

pub mod board;
pub mod hid;
pub mod openrgb;
pub mod procs;
pub mod protocol;

pub use board::Board;
pub use hid::{Desc, Device, enumerate};
pub use procs::signalrgb_running;

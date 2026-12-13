//! Core Bluetooth definitions for LDACBridge-Win.
//!
//! This crate starts with the HCI pieces needed by M0/M1 and grows into the
//! controller, L2CAP, SDP and AVDTP layers. It is deliberately free of
//! Windows or USB dependencies so it can be unit-tested anywhere.

pub mod avdtp;
pub mod controller;
pub mod hci;
pub mod l2cap;
pub mod realtek;
pub mod sdp;

pub use controller::*;
pub use hci::*;
pub use realtek::*;

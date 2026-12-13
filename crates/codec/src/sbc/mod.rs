pub mod frame;

pub use frame::{Allocation, ChannelMode, SbcConfig, SbcFrameEncoder};

mod analysis;
mod bit_alloc;
mod packing;

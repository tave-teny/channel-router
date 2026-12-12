//! channel-router: picks input channels of an audio interface and sends them to the
//! channels of a virtual device.
//!
//! Browsers accept at most two input channels. On interfaces that push the instrument
//! to channel 3 or later when loopback is on, this moves the channels you choose onto
//! channels 1 and 2 of a virtual cable.

pub mod engine;
pub mod own_device;
pub mod service;
#[cfg(any(windows, target_os = "macos"))]
pub mod update;
#[cfg(windows)]
pub mod wasapi_raw;

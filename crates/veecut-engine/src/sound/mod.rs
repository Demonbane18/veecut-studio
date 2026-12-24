//! What can be done with a clip's sound besides mixing it, and recording a new one.

pub(crate) mod clean;
#[cfg(feature = "microphone")]
pub mod record;
pub(crate) mod voice;

pub use clean::serve;

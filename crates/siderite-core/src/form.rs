//! Form and multipart body extractors.
//!
//! [`Form`] needs the `forms` feature and [`Multipart`] the `multipart`
//! feature.

#[cfg(feature = "multipart")]
mod multipart;
#[cfg(feature = "forms")]
mod urlencoded;

#[cfg(feature = "multipart")]
pub use multipart::{DEFAULT_MULTIPART_LIMIT, Multipart, MultipartField};
#[cfg(feature = "forms")]
pub use urlencoded::Form;

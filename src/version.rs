//! Application version comes from the exact Git tag, never Cargo package metadata.
pub const VERSION: &str = env!("OVOV_VERSION_TAG");

//! s10-ingest as a library, so other crates can reuse the adapters and tests
//! can start a real server.
pub mod adapters;
pub mod handlers;
pub mod server;

#[cfg(feature = "test-support")]
pub mod test_support;

pub use server::build_router;
pub use server::AppState;
mod otlp;

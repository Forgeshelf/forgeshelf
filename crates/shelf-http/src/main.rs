//! Forgeshelf HTTP server entry point.
//!
//! The Actix server, configuration and workers are wired in task 0.5.

fn main() {
    println!("forgeshelf {}", env!("CARGO_PKG_VERSION"));
}

//! Forgeshelf domain: models, repository traits and business services.
//!
//! This crate holds no I/O: persistence, forges, storage and HTTP live in
//! their own crates and depend on it.

pub mod access;
pub mod api_token;
pub mod cache;
pub mod environment;
pub mod event;
pub mod group_rule;
pub mod model;
pub mod notify;
pub mod package;
pub mod range;
pub mod recipe;
pub mod release;
pub mod repository;
pub mod shelf;
pub mod signing;
pub mod snapshot;
pub mod source;
pub mod task;
pub mod token;
pub mod user;

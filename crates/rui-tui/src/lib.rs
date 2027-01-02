pub mod app;
pub mod config;
pub mod event;
pub mod markdown;
pub mod rex_resume;
mod rex_status;
pub mod rich;
pub mod session;
pub mod types;
pub mod ui;
pub use rui_core::{
    definition, github, inbox, line_commit, local, moved, pipeline, related, review_overview,
    task_log, telemetry,
};
mod media;

pub fn hash_str(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

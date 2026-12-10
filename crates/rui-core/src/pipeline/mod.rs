pub mod annotate;
pub mod breadcrumb;
pub mod ci;
pub mod clusters;
pub mod context;
pub mod core;
pub mod default_pipeline;
pub mod density;
pub mod github_diff_pipeline;
pub mod local_diff_pipeline;
pub mod lockfile {
    pub use crate::diff_analysis::lockfile::*;
}
pub mod model;
pub mod parse;
pub mod prepare;
pub mod preprocess;
pub mod source;
pub mod substitution;
pub mod tokenize;
pub mod types;
pub mod word_diff;

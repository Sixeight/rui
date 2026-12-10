use std::cell::RefCell;

use syntect::{highlighting::Theme, parsing::SyntaxSet};

use crate::app::App;
use crate::ui::review_view::render_cache::RenderCache;

use super::SyntaxContext;

impl SyntaxContext for App {
    fn syntax_set(&self) -> &SyntaxSet {
        App::syntax_set(self)
    }

    fn theme(&self) -> &Theme {
        App::theme(self)
    }

    fn render_cache(&self) -> &RefCell<RenderCache> {
        App::render_cache(self)
    }
}

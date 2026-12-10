use std::borrow::Cow;

use crate::types::{DiffHunk, filter_whitespace_hunks};

pub fn preprocess_hunks<'a>(hunks: &'a [DiffHunk], ignore_whitespace: bool) -> Cow<'a, [DiffHunk]> {
    if ignore_whitespace {
        Cow::Owned(filter_whitespace_hunks(hunks))
    } else {
        Cow::Borrowed(hunks)
    }
}

//! Test-only accounting of actual data reads, not an estimate from a manifest.
use serde::Serialize;
use std::cell::RefCell;

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Stats {
    pub(crate) blocks: Vec<(String, usize)>,
    pub(crate) index_bytes: usize,
    pub(crate) head_bytes: usize,
    pub(crate) journal_bytes: usize,
}
thread_local! { static STATS: RefCell<Stats> = RefCell::new(Stats::default()); }
pub(crate) fn reset() {
    STATS.with(|s| *s.borrow_mut() = Stats::default());
}
pub(crate) fn take() -> Stats {
    STATS.with(|s| std::mem::take(&mut *s.borrow_mut()))
}
pub(super) fn block(hash: &str, bytes: usize) {
    STATS.with(|s| s.borrow_mut().blocks.push((hash.to_owned(), bytes)));
}
pub(super) fn index(bytes: usize) {
    STATS.with(|s| s.borrow_mut().index_bytes += bytes);
}
pub(super) fn head(bytes: usize) {
    STATS.with(|s| s.borrow_mut().head_bytes += bytes);
}
pub(crate) fn journal(bytes: usize) {
    STATS.with(|s| s.borrow_mut().journal_bytes += bytes);
}

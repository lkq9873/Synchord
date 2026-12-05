//! What each record file said when it was last read, kept across service
//! restarts so that the usage page reads again only what changed: every opening
//! read all of them before (1.6 GB of Claude Code's transcripts,
//! three seconds of it over the Windows drive). A file the same length with
//! the same modification time is not read again. A file of lines that only
//! grew is read on from the end of the last whole line read, as long as the
//! bytes before that point are still the ones read; any other change is read
//! from the start.
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

use super::{READ_BUFFER, disk::Disk};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// How many bytes before where a reading stopped must still be there for the
/// next one to read on from it.
const ANCHOR: u64 = 64;

/// A file's length and modification time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    len: u64,
    modified: SystemTime,
}

fn stamp(path: &Path) -> Option<Stamp> {
    #[cfg(test)]
    if let Some((len, modified)) = super::cache_tests::prefix(path) {
        return Some(Stamp { len, modified });
    }
    let metadata = fs::metadata(path).ok()?;
    Some(Stamp {
        len: metadata.len(),
        modified: metadata.modified().ok()?,
    })
}

/// What a file of lines said, as its reader keeps it: `S` holds what the
/// reader found and what it carries from one line to the next.
#[derive(Serialize, Deserialize)]
pub(super) struct Lines<S> {
    stamp: Option<Stamp>,
    /// Where the last whole line read ends.
    read_to: u64,
    /// The bytes just before `read_to`.
    anchor: Vec<u8>,
    pub(super) kept: S,
    /// Lines that could not be read, and the file itself when it could not
    /// be.
    pub(super) unreadable: u64,
    #[serde(skip)]
    dirty: AtomicBool,
    /// An interrupted read must not erase the last durable usage.
    #[serde(skip)]
    pub(super) incomplete: bool,
}

impl<S: Clone> Clone for Lines<S> {
    fn clone(&self) -> Self {
        Self {
            stamp: self.stamp,
            read_to: self.read_to,
            anchor: self.anchor.clone(),
            kept: self.kept.clone(),
            unreadable: self.unreadable,
            dirty: AtomicBool::new(true),
            incomplete: self.incomplete,
        }
    }
}

/// Files of lines, kept by their path.
pub(super) struct LineFiles<S> {
    files: LazyLock<Mutex<HashMap<PathBuf, Arc<Lines<S>>>>>,
    namespace: &'static str,
    pub(super) disk: Disk,
}

impl<S: Clone + Default + Serialize + DeserializeOwned> LineFiles<S> {
    pub(super) const fn new(namespace: &'static str) -> Self {
        Self {
            files: LazyLock::new(Default::default),
            namespace,
            disk: Disk::new(),
        }
    }

    fn files(&self) -> MutexGuard<'_, HashMap<PathBuf, Arc<Lines<S>>>> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(super) fn clear_memory(&self) {
        self.files().clear();
    }

    /// `path`'s lines that mention one of `markers`, each given to `read`
    /// with what was kept of the lines before it; `read` says whether it
    /// could read the line. A last line still being written is read when it
    /// is finished.
    pub(super) fn read(
        &self,
        path: &Path,
        markers: &[&str],
        mut read: impl FnMut(&mut S, &str) -> bool,
    ) -> Arc<Lines<S>> {
        #[cfg(test)]
        if super::cache_tests::uncached() {
            let mut kept = S::default();
            let reading = read_lines(path, 0, markers, |line| read(&mut kept, line));
            return Arc::new(Lines {
                stamp: None,
                read_to: reading.read_to,
                anchor: Vec::new(),
                kept,
                unreadable: reading.unreadable,
                incomplete: !reading.whole,
                dirty: AtomicBool::new(false),
            });
        }
        let stamp = stamp(path);
        let known = { self.files().get(path).cloned() };
        let known = known.or_else(|| {
            let loaded = Arc::new(self.disk.load::<Lines<S>>(self.namespace, path)?);
            self.files().insert(path.to_owned(), Arc::clone(&loaded));
            Some(loaded)
        });
        if let Some(known) = &known
            && stamp.is_some()
            && known.stamp == stamp
        {
            return Arc::clone(known);
        }
        let mut lines = match known {
            Some(known) if grew(path, &known, stamp) => Arc::unwrap_or_clone(known),
            _ => Lines {
                stamp: None,
                read_to: 0,
                anchor: Vec::new(),
                kept: S::default(),
                unreadable: 0,
                incomplete: false,
                dirty: AtomicBool::new(true),
            },
        };
        let kept = &mut lines.kept;
        let reading = read_lines(path, lines.read_to, markers, |line| read(kept, line));
        lines.stamp = stamp;
        lines.unreadable += reading.unreadable;
        lines.read_to = reading.read_to;
        lines.anchor = bytes_before(path, lines.read_to).unwrap_or_default();
        lines.dirty.store(true, Ordering::Relaxed);
        lines.incomplete = !reading.whole;
        let stable = !lines.incomplete && stamp.is_some() && super::kept::stamp(path) == stamp;
        let lines = Arc::new(lines);
        // A racing writer invalidates the parser's continuation. Whole lines
        // already counted can still go in the ledger if the file then disappears.
        if stable {
            self.files().insert(path.to_owned(), Arc::clone(&lines));
        } else {
            self.files().remove(path);
            self.disk.remove(self.namespace, path);
            lines.dirty.store(false, Ordering::Relaxed);
        }
        lines
    }

    /// Save after counting, so the day/hour/model summary is saved with the
    /// parser's continuation state. Unchanged reads perform no disk writes.
    pub(super) fn save(&self, path: &Path, lines: &Lines<S>, summary_changed: bool) {
        if self
            .files()
            .get(path)
            .is_some_and(|known| std::ptr::eq(known.as_ref(), lines))
            && lines.stamp.is_some()
            && (lines.dirty.swap(false, Ordering::Relaxed) || summary_changed)
        {
            self.disk.save(self.namespace, path, lines);
        }
    }

    /// Forgets the files under `root` that are no longer among `listed`
    /// (sorted).
    pub(super) fn keep_only(&self, root: &Path, listed: &[PathBuf]) {
        self.files().retain(|path, _| {
            let keep = !path.starts_with(root) || listed.binary_search(path).is_ok();
            if !keep {
                self.disk.remove(self.namespace, path);
            }
            keep
        });
    }
}

/// Whether `path` only grew since `known` was read: it is longer, and the
/// bytes before where that reading stopped are still the ones it read.
fn grew<S>(path: &Path, known: &Lines<S>, stamp: Option<Stamp>) -> bool {
    match (known.stamp, stamp) {
        (Some(before), Some(now)) => {
            now.len > before.len
                && now.len >= known.read_to
                && bytes_before(path, known.read_to).is_some_and(|bytes| bytes == known.anchor)
        }
        _ => false,
    }
}

/// The `ANCHOR` bytes before `end`, or as many as there are.
fn bytes_before(path: &Path, end: u64) -> Option<Vec<u8>> {
    let start = end.saturating_sub(ANCHOR);
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = vec![0; usize::try_from(end - start).ok()?];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

struct Reading {
    /// Lines that could not be read, and the file itself when it could not
    /// be.
    unreadable: u64,
    /// Where the last whole line read ends.
    read_to: u64,
    /// Whether the reading reached the end without trouble.
    whole: bool,
}

/// The lines of `path` from byte `from` that mention one of `markers`, each
/// to `each`, which says whether it could read it.
fn read_lines(
    path: &Path,
    from: u64,
    markers: &[&str],
    mut each: impl FnMut(&str) -> bool,
) -> Reading {
    let mut reading = Reading {
        unreadable: 0,
        read_to: from,
        whole: false,
    };
    let Ok(mut file) = File::open(path) else {
        reading.unreadable = 1;
        return reading;
    };
    if file.seek(SeekFrom::Start(from)).is_err() {
        reading.unreadable = 1;
        return reading;
    }
    // Large reads: each is a round trip to a Windows drive (measured four
    // times faster there than the default's).
    #[cfg(test)]
    let length = super::cache_tests::prefix(path)
        .map_or(u64::MAX, |(length, _)| length.saturating_sub(from));
    #[cfg(not(test))]
    let length = u64::MAX;
    let mut reader = BufReader::with_capacity(READ_BUFFER, file.take(length));
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => {
                reading.whole = true;
                return reading;
            }
            Err(_) => {
                reading.unreadable += 1;
                return reading;
            }
            Ok(_) => {}
        }
        // A last line still being written is not one yet.
        if !line.ends_with(b"\n") {
            reading.whole = true;
            return reading;
        }
        reading.read_to += line.len() as u64;
        match std::str::from_utf8(&line) {
            Ok(text) if markers.iter().any(|marker| text.contains(marker)) => {
                if !each(text) {
                    reading.unreadable += 1;
                }
            }
            Ok(_) => {}
            Err(_) => reading.unreadable += 1,
        }
    }
}

/// Files read whole, kept by their path while they and the files that change
/// with them (a database's write-ahead log) keep their stamps.
pub(super) struct WholeFiles<T> {
    files: LazyLock<Mutex<HashMap<PathBuf, Whole<T>>>>,
    namespace: &'static str,
    disk: Disk,
}

type Whole<T> = (Vec<Option<Stamp>>, Arc<T>);

impl<T: Serialize + DeserializeOwned> WholeFiles<T> {
    pub(super) const fn new(namespace: &'static str) -> Self {
        Self {
            files: LazyLock::new(Default::default),
            namespace,
            disk: Disk::new(),
        }
    }

    fn files(&self) -> MutexGuard<'_, HashMap<PathBuf, Whole<T>>> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(super) fn clear_memory(&self) {
        self.files().clear();
    }

    /// `path` as `read` reads it, unless it and `beside` are as they were
    /// when it last did; nothing when it cannot be read.
    pub(super) fn read(
        &self,
        path: &Path,
        beside: &[PathBuf],
        read: impl FnOnce() -> Option<T>,
    ) -> Option<Arc<T>> {
        #[cfg(test)]
        if super::cache_tests::uncached() {
            return read().map(Arc::new);
        }
        let stamps = std::iter::once(path)
            .chain(beside.iter().map(PathBuf::as_path))
            .map(stamp)
            .collect::<Vec<_>>();
        if !self.files().contains_key(path)
            && let Some((stamps, kept)) = self
                .disk
                .load::<(Vec<Option<Stamp>>, T)>(self.namespace, path)
        {
            self.files()
                .insert(path.to_owned(), (stamps, Arc::new(kept)));
        }
        let known = self
            .files()
            .get(path)
            .filter(|(known, _)| stamps[0].is_some() && *known == stamps)
            .map(|(_, kept)| Arc::clone(kept));
        if known.is_some() {
            return known;
        }
        let Some(read) = read().map(Arc::new) else {
            self.files().remove(path);
            self.disk.remove(self.namespace, path);
            return None;
        };
        if stamps[0].is_some()
            && std::iter::once(path)
                .chain(beside.iter().map(PathBuf::as_path))
                .map(stamp)
                .eq(stamps.iter().copied())
        {
            self.disk
                .save(self.namespace, path, &(&stamps, read.as_ref()));
            self.files()
                .insert(path.to_owned(), (stamps, Arc::clone(&read)));
        }
        Some(read)
    }

    pub(super) fn save(&self, path: &Path, kept: &T) {
        if let Some((stamps, _)) = self.files().get(path) {
            self.disk.save(self.namespace, path, &(stamps, kept));
        }
    }

    /// Forgets the files under `root` that are no longer among `listed`
    /// (sorted).
    pub(super) fn keep_only(&self, root: &Path, listed: &[PathBuf]) {
        self.files().retain(|path, _| {
            let keep = !path.starts_with(root) || listed.binary_search(path).is_ok();
            if !keep {
                self.disk.remove(self.namespace, path);
            }
            keep
        });
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[derive(Clone, Default, Serialize, Deserialize)]
    struct Seen {
        lines: Vec<String>,
        /// How many lines `read` was given, over every reading.
        given: usize,
    }

    static FILES: LineFiles<Seen> = LineFiles::new("test-lines");

    fn read(path: &Path) -> Arc<Lines<Seen>> {
        FILES.read(path, &["line"], |seen, line| {
            seen.given += 1;
            seen.lines.push(line.trim_end().to_owned());
            !line.contains("bad")
        })
    }

    fn append(path: &Path, text: &str) {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn a_file_is_read_once_then_on_from_where_it_stopped() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("a.jsonl");
        append(&path, "line 1\nbad line\nline 3 still being wri");
        let first = read(&path);
        assert_eq!(first.kept.lines, ["line 1", "bad line"]);
        assert_eq!(first.unreadable, 1);
        // Unchanged: not read again.
        assert_eq!(read(&path).kept.given, 2);
        // Grown: only the new lines are read, the one finished included.
        append(&path, "tten\nother\nline 5\n");
        let grown = read(&path);
        assert_eq!(
            grown.kept.lines,
            ["line 1", "bad line", "line 3 still being written", "line 5"]
        );
        assert_eq!((grown.kept.given, grown.unreadable), (4, 1));
    }

    #[test]
    fn a_file_rewritten_is_read_again_from_the_start() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("a.jsonl");
        append(&path, "line 1\nline 2\n");
        read(&path);
        // Longer, but not by what was added: the bytes read are gone.
        fs::write(&path, "line A\nline B\nline C\n").unwrap();
        let read_again = read(&path);
        assert_eq!(read_again.kept.lines, ["line A", "line B", "line C"]);
        // Shorter.
        fs::write(&path, "line X\n").unwrap();
        assert_eq!(read(&path).kept.lines, ["line X"]);
        // A file that cannot be opened is one unreadable record, and is not
        // kept.
        fs::remove_file(&path).unwrap();
        let gone = read(&path);
        assert_eq!((gone.kept.given, gone.unreadable), (0, 1));
        FILES.keep_only(root.path(), &[]);
        assert!(
            !FILES
                .files()
                .keys()
                .any(|kept| kept.starts_with(root.path()))
        );
    }

    #[test]
    fn a_whole_file_is_read_again_when_it_or_its_log_changes() {
        static WHOLE: WholeFiles<String> = WholeFiles::new("test-whole");
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("a.db");
        let log = root.path().join("a.db-wal");
        fs::write(&path, "one").unwrap();
        let reads = std::cell::Cell::new(0);
        let read = || {
            WHOLE.read(&path, std::slice::from_ref(&log), || {
                reads.set(reads.get() + 1);
                fs::read_to_string(&path).ok()
            })
        };
        assert_eq!(read().as_deref().map(String::as_str), Some("one"));
        read();
        assert_eq!(reads.get(), 1);
        fs::write(&log, "a change").unwrap();
        read();
        assert_eq!(reads.get(), 2);
        fs::write(&path, "three").unwrap();
        assert_eq!(read().as_deref().map(String::as_str), Some("three"));
        // One that cannot be read is nothing, and is forgotten.
        fs::remove_file(&path).unwrap();
        assert!(read().is_none());
        assert!(WHOLE.files().is_empty());
    }
}

//! Publish a complete file with one same-directory rename. A killed writer
//! leaves the old destination (or none on first creation), or the new file.
//! This is process-crash safety; Windows has no directory fsync here and this
//! does not promise survival of power loss or a faulty filesystem.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::Path,
};

pub(crate) fn write(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    stage_bytes(destination, bytes, |before, after| {
        fs::rename(before, after)
    })
}

/// Publish a complete new file; a concurrent creator keeps its destination.
pub(crate) fn write_new(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    stage_bytes(destination, bytes, |before, after| {
        fs::hard_link(before, after)?;
        fs::remove_file(before)
    })
}

fn stage_bytes(
    destination: &Path,
    bytes: &[u8],
    publish: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let name = destination
        .file_name()
        .ok_or_else(|| io::Error::other("atomic destination has no filename"))?;
    let mut temporary_name = name.to_os_string();
    temporary_name.push(format!(".next-{}.tmp", uuid::Uuid::new_v4()));
    let temporary = destination.with_file_name(temporary_name);
    replace_using(
        &temporary,
        destination,
        |file| write_bytes(file, bytes, destination),
        publish,
    )
}

pub(crate) fn write_bytes(file: &mut File, bytes: &[u8], destination: &Path) -> io::Result<()> {
    // Test children can be killed with a genuinely half-written staged
    // file. No fault-injection environment variables exist in the service.
    #[cfg(test)]
    {
        let (first, rest) = bytes.split_at(bytes.len() / 2);
        file.write_all(first)?;
        super::state_crash_tests::checkpoint("half_written", destination);
        file.write_all(rest)
    }
    #[cfg(not(test))]
    {
        let _ = destination;
        file.write_all(bytes)
    }
}

pub(crate) fn replace(
    temporary: &Path,
    destination: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    replace_using(temporary, destination, write, |before, after| {
        fs::rename(before, after)
    })
}

fn replace_using(
    temporary: &Path,
    destination: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
    publish: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let directory = destination
        .parent()
        .ok_or_else(|| io::Error::other("atomic destination has no parent"))?;
    if temporary.parent() != Some(directory) {
        return Err(io::Error::other(
            "atomic replacement must use the same directory",
        ));
    }
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // Only remove a temporary file this invocation actually created.
    let mut file = options.open(temporary)?;
    let result = (|| {
        write(&mut file)?;
        file.sync_all()?;
        drop(file);
        #[cfg(test)]
        super::state_crash_tests::checkpoint("before_replace", destination);
        publish(temporary, destination)?;
        #[cfg(test)]
        super::state_crash_tests::checkpoint("after_replace", destination);
        #[cfg(unix)]
        File::open(directory)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_staging_preserves_old_bytes_and_a_preexisting_stage_is_not_deleted() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("state.json");
        let temporary = root.path().join("stage.tmp");
        write(&destination, b"complete old state").unwrap();
        let failed = replace(&temporary, &destination, |file| {
            file.write_all(b"half of new")?;
            Err(io::Error::other("injected write failure"))
        });
        assert!(failed.is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"complete old state");
        assert!(!temporary.exists());
        fs::write(&temporary, b"belongs to another attempt").unwrap();
        assert!(replace(&temporary, &destination, |_| Ok(())).is_err());
        assert_eq!(fs::read(temporary).unwrap(), b"belongs to another attempt");
        assert_eq!(fs::read(destination).unwrap(), b"complete old state");
    }
}

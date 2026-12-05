//! Session-owned raster outputs. Journals contain references, never image bytes.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use synchord_protocol::{ReadToolImageResponse, SessionId, ToolImage, ToolImageUnavailableReason};
use uuid::Uuid;

pub(crate) const DIRECTORY: &str = "tool-images";
pub(crate) const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_SESSION_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SESSION_IMAGES: usize = 512;

pub(crate) struct ToolImageStore {
    directory: PathBuf,
}

impl ToolImageStore {
    pub(crate) fn new(root: &Path, session: &SessionId) -> Self {
        Self {
            directory: root
                .join(DIRECTORY)
                .join(crate::event_journal::encoded_session_id(session)),
        }
    }

    pub(crate) fn save(
        &self,
        mime: &str,
        data: &str,
    ) -> Result<ToolImage, ToolImageUnavailableReason> {
        use ToolImageUnavailableReason::*;
        if !matches!(
            mime,
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        ) {
            return Err(UnsupportedFormat);
        }
        if data.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
            return Err(TooLarge);
        }
        let bytes = STANDARD.decode(data).map_err(|_| InvalidData)?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(TooLarge);
        }
        if image_mime(&bytes) != Some(mime) {
            return Err(InvalidData);
        }
        self.write(&bytes, mime).map_err(|error| {
            if error.kind() == io::ErrorKind::StorageFull {
                LimitReached
            } else {
                StorageFailed
            }
        })
    }

    /// Raw image bytes, kept when they are one of the raster formats.
    pub(crate) fn save_bytes(&self, bytes: &[u8]) -> Result<ToolImage, ToolImageUnavailableReason> {
        use ToolImageUnavailableReason::*;
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(TooLarge);
        }
        let mime = image_mime(bytes).ok_or(UnsupportedFormat)?;
        self.write(bytes, mime).map_err(|error| {
            if error.kind() == io::ErrorKind::StorageFull {
                LimitReached
            } else {
                StorageFailed
            }
        })
    }

    /// An image the Agent saved as a file, copied in: at most
    /// `MAX_IMAGE_BYTES` are read, and only a raster image is kept.
    pub(crate) fn save_file(&self, path: &Path) -> Result<ToolImage, ToolImageUnavailableReason> {
        use ToolImageUnavailableReason::*;
        let file = File::open(path).map_err(|_| InvalidData)?;
        if !file.metadata().map_err(|_| InvalidData)?.is_file() {
            return Err(InvalidData);
        }
        let mut bytes = Vec::new();
        file.take(MAX_IMAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| InvalidData)?;
        self.save_bytes(&bytes)
    }

    fn write(&self, bytes: &[u8], mime: &str) -> io::Result<ToolImage> {
        let image_id = Uuid::new_v4().to_string();
        self.write_as(&image_id, bytes)?;
        Ok(ToolImage::Stored {
            image_id,
            mime_type: mime.to_owned(),
            byte_len: bytes.len() as u64,
        })
    }

    /// An image under an id it already has elsewhere, within this store's limits.
    fn write_as(&self, image_id: &str, bytes: &[u8]) -> io::Result<()> {
        let parent = self.directory.parent().expect("image directory parent");
        create_private_directory(parent)?;
        create_private_directory(&self.directory)?;
        let mut count = 0;
        let mut size = 0u64;
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                count += 1;
                size = size.saturating_add(entry.metadata()?.len());
            }
        }
        if count >= MAX_SESSION_IMAGES
            || size.saturating_add(bytes.len() as u64) > MAX_SESSION_BYTES
        {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "session image storage limit reached",
            ));
        }
        self.place(image_id, bytes)
    }

    fn place(&self, image_id: &str, bytes: &[u8]) -> io::Result<()> {
        let temporary = self.directory.join(format!("{image_id}.part"));
        let destination = self.directory.join(format!("{image_id}.image"));
        let result = (|| {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, destination)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    /// Take back an image kept for something that then did not happen.
    pub(crate) fn remove(&self, image_id: &str) {
        if valid_id(image_id) {
            let _ = fs::remove_file(self.directory.join(format!("{image_id}.image")));
        }
    }

    /// Copy the named images into another conversation's store under the
    /// same ids: a fork shows the pictures its copied turns had. One that
    /// cannot be copied reads as unavailable there.
    pub(crate) fn copy_named(&self, other: &ToolImageStore, image_ids: &[String]) {
        for image_id in image_ids.iter().filter(|id| valid_id(id)) {
            let Ok(image) = self.read(image_id) else {
                continue;
            };
            let Ok(bytes) = STANDARD.decode(image.data_base64) else {
                continue;
            };
            let _ = other.write_as(image_id, &bytes);
        }
    }

    pub(crate) fn read(&self, image_id: &str) -> io::Result<ReadToolImageResponse> {
        if !valid_id(image_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid tool image ID",
            ));
        }
        check_directory(self.directory.parent().expect("image directory parent"))?;
        check_directory(&self.directory)?;
        let path = self.directory.join(format!("{image_id}.image"));
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_file() || crate::path_guard::is_redirect(&metadata) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "tool image is not a regular file",
            ));
        }
        if metadata.len() > MAX_IMAGE_BYTES as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "tool image exceeds 5 MiB",
            ));
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_IMAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        let mime = image_mime(&bytes)
            .filter(|_| bytes.len() <= MAX_IMAGE_BYTES)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid stored tool image")
            })?;
        Ok(ReadToolImageResponse {
            image_id: image_id.to_owned(),
            mime_type: mime.to_owned(),
            byte_len: bytes.len() as u64,
            data_base64: STANDARD.encode(bytes),
        })
    }
}

fn valid_id(image_id: &str) -> bool {
    Uuid::parse_str(image_id)
        .ok()
        .map(|id| id.to_string())
        .as_deref()
        == Some(image_id)
}

/// Every stored image a transcript names: tools' results, and the pictures
/// sent with a turn.
pub(crate) fn named_images(events: &[synchord_protocol::SessionEvent]) -> Vec<String> {
    fn walk(value: &serde_json::Value, found: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(fields) => {
                for (key, value) in fields {
                    match value.as_str() {
                        Some(id) if key == "imageId" => found.push(id.to_owned()),
                        _ => walk(value, found),
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(|item| walk(item, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for event in events {
        if let Ok(value) = serde_json::to_value(event) {
            walk(&value, &mut found);
        }
    }
    found.sort();
    found.dedup();
    found
}

fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

fn check_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || crate::path_guard::is_redirect(&metadata) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid tool image directory",
        ));
    }
    Ok(())
}

fn create_private_directory(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    check_directory(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    let directory = root.join(DIRECTORY);
    match check_directory(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let retained: Vec<_> = retained
        .iter()
        .map(crate::event_journal::encoded_session_id)
        .collect();
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && !retained.iter().any(|id| entry.file_name() == id.as_str())
        {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    // One-pixel PNG, kept as source fixture; no external service is involved.
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";

    #[test]
    fn a_copied_transcript_takes_the_images_it_names_and_one_taken_back_is_gone() {
        let root = tempfile::tempdir().unwrap();
        let (source, fork) = (SessionId::new(), SessionId::new());
        let store = ToolImageStore::new(root.path(), &source);
        let id = |image: ToolImage| match image {
            ToolImage::Stored { image_id, .. } => image_id,
            _ => panic!(),
        };
        let named = id(store.save("image/png", PNG).unwrap());
        let unnamed = id(store.save("image/png", PNG).unwrap());
        let turn = synchord_protocol::TurnId::new();
        let events = [synchord_protocol::SessionEvent {
            session_id: source.clone(),
            seq: 1,
            turn_id: Some(turn),
            event: synchord_protocol::SessionEventKind::TurnStarted {
                prompt: "look".to_owned(),
                attachments: vec![synchord_protocol::AttachmentSummary {
                    name: "dot.png".to_owned(),
                    media_type: "image/png".to_owned(),
                    size_bytes: 68,
                    image: Some(ToolImage::Stored {
                        image_id: named.clone(),
                        mime_type: "image/png".to_owned(),
                        byte_len: 68,
                    }),
                    read_as_text: false,
                }],
                skill: None,
                origin: None,
                mentions: Vec::new(),
            },
        }];
        assert_eq!(named_images(&events), std::slice::from_ref(&named));
        let copy = ToolImageStore::new(root.path(), &fork);
        store.copy_named(
            &copy,
            &[
                named.clone(),
                "../escape".to_owned(),
                SessionId::new().to_string(),
            ],
        );
        assert_eq!(copy.read(&named).unwrap().data_base64, PNG);
        assert!(copy.read(&unnamed).is_err());
        // The source keeps its own.
        assert!(store.read(&named).is_ok());
        store.remove(&unnamed);
        assert!(store.read(&unnamed).is_err());
        store.remove("../escape");
        assert!(store.read(&named).is_ok());
    }

    #[test]
    fn references_survive_reopen_are_scoped_and_prune_with_sessions() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new();
        let other = SessionId::new();
        let image = ToolImageStore::new(root.path(), &session)
            .save("image/png", PNG)
            .unwrap();
        let ToolImage::Stored {
            image_id, byte_len, ..
        } = image
        else {
            panic!()
        };
        let reopened = ToolImageStore::new(root.path(), &session);
        let result = reopened.read(&image_id).unwrap();
        assert_eq!(result.data_base64, PNG);
        assert_eq!(result.byte_len, byte_len);
        assert!(
            ToolImageStore::new(root.path(), &other)
                .read(&image_id)
                .is_err()
        );
        assert!(reopened.read("../image").is_err());
        prune_except(root.path(), std::slice::from_ref(&session)).unwrap();
        assert!(reopened.read(&image_id).is_ok());
        prune_except(root.path(), &[]).unwrap();
        assert!(reopened.read(&image_id).is_err());
    }

    #[test]
    fn limits_and_invalid_images_are_explicit_without_writing_payloads() {
        use ToolImageUnavailableReason::*;
        let root = tempfile::tempdir().unwrap();
        let store = ToolImageStore::new(root.path(), &SessionId::new());
        assert_eq!(
            store.save("image/svg+xml", "PHN2Zy8+"),
            Err(UnsupportedFormat)
        );
        assert_eq!(store.save("image/png", "not base64"), Err(InvalidData));
        assert_eq!(store.save("image/jpeg", PNG), Err(InvalidData));
        assert_eq!(
            store.save(
                "image/png",
                &"A".repeat(MAX_IMAGE_BYTES.div_ceil(3) * 4 + 1)
            ),
            Err(TooLarge)
        );
        assert!(!store.directory.exists());
        store.save("image/png", PNG).unwrap();
        let file = File::create(store.directory.join("quota.image")).unwrap();
        file.set_len(MAX_SESSION_BYTES).unwrap();
        assert_eq!(store.save("image/png", PNG), Err(LimitReached));
    }

    #[test]
    fn a_saved_image_file_is_copied_in_only_when_it_is_an_image() {
        use ToolImageUnavailableReason::*;
        let root = tempfile::tempdir().unwrap();
        let store = ToolImageStore::new(root.path(), &SessionId::new());
        let saved = root.path().join("1.jpg");
        // Named .jpg, as Grok Build names what it saves, whatever the bytes.
        std::fs::write(&saved, STANDARD.decode(PNG).unwrap()).unwrap();
        let ToolImage::Stored { mime_type, .. } = store.save_file(&saved).unwrap() else {
            panic!()
        };
        assert_eq!(mime_type, "image/png");
        std::fs::write(&saved, b"not an image").unwrap();
        assert_eq!(store.save_file(&saved), Err(UnsupportedFormat));
        std::fs::write(&saved, vec![0xff; MAX_IMAGE_BYTES + 1]).unwrap();
        assert_eq!(store.save_file(&saved), Err(TooLarge));
        assert_eq!(
            store.save_file(&root.path().join("gone.jpg")),
            Err(InvalidData)
        );
        assert_eq!(store.save_file(root.path()), Err(InvalidData));
    }

    #[cfg(unix)]
    #[test]
    fn private_storage_does_not_follow_symlinks() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let store = ToolImageStore::new(root.path(), &SessionId::new());
        let ToolImage::Stored { image_id, .. } = store.save("image/png", PNG).unwrap() else {
            panic!()
        };
        let path = store.directory.join(format!("{image_id}.image"));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&store.directory).unwrap().permissions().mode() & 0o777,
            0o700
        );
        fs::remove_file(&path).unwrap();
        let target = outside.path().join("secret");
        fs::write(&target, STANDARD.decode(PNG).unwrap()).unwrap();
        symlink(&target, &path).unwrap();
        assert!(store.read(&image_id).is_err());
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&store.directory).unwrap();
        symlink(outside.path(), &store.directory).unwrap();
        assert_eq!(
            store.save("image/png", PNG),
            Err(ToolImageUnavailableReason::StorageFailed)
        );
        prune_except(root.path(), &[]).unwrap();
        assert!(target.exists());
    }

    #[cfg(windows)]
    #[test]
    fn windows_image_storage_refuses_a_junction_and_preserves_the_external_target() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let store = ToolImageStore::new(root.path(), &SessionId::new());
        let ToolImage::Stored { image_id, .. } = store.save("image/png", PNG).unwrap() else {
            panic!()
        };
        fs::remove_file(store.directory.join(format!("{image_id}.image"))).unwrap();
        fs::remove_dir(&store.directory).unwrap();
        fs::write(outside.path().join("sentinel"), "outside").unwrap();
        crate::test_paths::directory_link(outside.path(), &store.directory);
        assert!(store.read(&image_id).is_err());
        assert_eq!(
            store.save("image/png", PNG),
            Err(ToolImageUnavailableReason::StorageFailed)
        );
        prune_except(root.path(), &[]).unwrap();
        assert_eq!(
            fs::read_to_string(outside.path().join("sentinel")).unwrap(),
            "outside"
        );
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
    }
}

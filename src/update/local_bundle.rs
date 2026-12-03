use std::ffi::CString;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct FileIdentity {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    generation: Generation,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
enum Generation {
    Created(SystemTime),
    Changed(i64, i64),
}

impl FileIdentity {
    pub(super) fn capture(path: &Path) -> io::Result<Option<Self>> {
        if !is_bundle_name(path) {
            return Ok(None);
        }
        let Some(file) = open_entry(path)? else {
            return Ok(None);
        };
        let meta = file.metadata()?;
        Ok(meta.is_file().then(|| Self::from_meta(&meta)))
    }

    fn from_meta(meta: &Metadata) -> Self {
        let generation = match meta.created() {
            Ok(created) => Generation::Created(created),
            Err(_) => Generation::Changed(meta.ctime(), meta.ctime_nsec()),
        };
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.size(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            generation,
        }
    }

    fn staged_name(&self, name: &std::ffi::OsStr) -> String {
        let mut hash = Sha256::new();
        if let Generation::Changed(sec, nsec) = self.generation {
            hash.update(sec.to_le_bytes());
            hash.update(nsec.to_le_bytes());
        }
        hash.update(name.as_bytes());
        format!("{:x}-{:x}-{:x}", self.device, self.inode, hash.finalize())
    }

    fn matches_claimed(&self, meta: &Metadata) -> bool {
        // Renaming can advance ctime. The pinned inode and the private staging name,
        // which includes the original ctime, preserve identity across this rename.
        let observed = Self::from_meta(meta);
        meta.is_file()
            && self.device == observed.device
            && self.inode == observed.inode
            && self.size == observed.size
            && self.modified == observed.modified
            && (matches!(self.generation, Generation::Changed(..))
                || self.generation == observed.generation)
    }

    pub(super) fn remove_if_same(&self, path: &Path) -> io::Result<()> {
        if !is_bundle_name(path) {
            return Ok(());
        }
        let parent = path.parent().unwrap_or(Path::new("."));
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let directory = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(parent)
        {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(());
            }
            result => result?,
        };
        let name = path.file_name().unwrap();
        let source = fd_path(&directory).join(name);
        let pinned = open_entry(&source)?;
        let matches = match &pinned {
            Some(file) => {
                let meta = file.metadata()?;
                meta.is_file() && *self == Self::from_meta(&meta)
            }
            None => false,
        };
        // A fixed private directory also lets a restarted Core finish an interrupted unlink.
        let staging = fd_path(&directory).join(".naos-update-cleanup");
        if matches {
            match DirBuilder::new().mode(0o700).create(&staging) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                result => result?,
            }
        }
        let private = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&staging)
        {
            Err(error) if error.kind() == io::ErrorKind::NotFound && !matches => return Ok(()),
            result => result?,
        };
        let meta = private.metadata()?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unsafe bundle cleanup directory",
            ));
        }
        // All cleaners lock this directory before inspecting or modifying its entries.
        if unsafe { libc::flock(private.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let staged_name = self.staged_name(name);
        let staged = fd_path(&private).join(&staged_name);
        let reported = parent.join(".naos-update-cleanup").join(&staged_name);
        self.finish_staged(&staged, &source, &reported)?;
        if matches {
            match move_no_replace(&source, &staged) {
                Ok(()) => self.finish_staged(&staged, &source, &reported)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        private.sync_all()?;
        directory.sync_all()
    }

    fn finish_staged(&self, staged: &Path, original: &Path, reported: &Path) -> io::Result<()> {
        let Some(file) = open_entry(staged)? else {
            return Ok(());
        };
        if self.matches_claimed(&file.metadata()?) {
            fs::remove_file(staged)
        } else {
            move_no_replace(staged, original).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("preserved replacement at {}: {error}", reported.display()),
                )
            })
        }
    }
}

fn is_bundle_name(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "raucb")
}

fn open_entry(path: &Path) -> io::Result<Option<File>> {
    match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn fd_path(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

fn move_no_replace(source: &Path, destination: &Path) -> io::Result<()> {
    let source = CString::new(source.as_os_str().as_bytes())?;
    let destination = CString::new(destination.as_os_str().as_bytes())?;
    if unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } == 0
    {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[test]
    fn ignores_symlinks_and_only_removes_the_named_bundle() {
        let dir = tempdir().unwrap();
        let bundle = dir.path().join("image.raucb");
        let link = dir.path().join("other.raucb");
        let unrelated = dir.path().join("another.txt");
        fs::write(&bundle, b"original").unwrap();
        fs::hard_link(&bundle, &unrelated).unwrap();
        symlink(&bundle, &link).unwrap();
        assert!(FileIdentity::capture(&link).unwrap().is_none());
        assert!(FileIdentity::capture(&unrelated).unwrap().is_none());
        let identity = FileIdentity::capture(&bundle).unwrap().unwrap();
        identity.remove_if_same(&bundle).unwrap();
        identity.remove_if_same(&bundle).unwrap();
        assert!(!bundle.exists());
        assert_eq!(fs::read(&unrelated).unwrap(), b"original");
        assert!(link.is_symlink());
    }

    #[test]
    fn interrupted_unlink_finishes_when_only_ctime_was_available() {
        let dir = tempdir().unwrap();
        let bundle = dir.path().join("image.raucb");
        fs::write(&bundle, b"original").unwrap();
        let meta = fs::metadata(&bundle).unwrap();
        let mut identity = FileIdentity::from_meta(&meta);
        identity.generation = Generation::Changed(meta.ctime(), meta.ctime_nsec());
        let private = dir.path().join(".naos-update-cleanup");
        DirBuilder::new().mode(0o700).create(&private).unwrap();
        let staged = private.join(identity.staged_name(bundle.file_name().unwrap()));
        fs::rename(&bundle, &staged).unwrap();
        fs::write(&bundle, b"new package").unwrap();
        identity.remove_if_same(&bundle).unwrap();
        assert!(!staged.exists());
        assert_eq!(fs::read(&bundle).unwrap(), b"new package");
    }

    #[test]
    fn interrupted_cleanup_preserves_both_racing_replacements() {
        let dir = tempdir().unwrap();
        let bundle = dir.path().join("image.raucb");
        fs::write(&bundle, b"original").unwrap();
        let identity = FileIdentity::capture(&bundle).unwrap().unwrap();
        // A producer replaced the source before the cleaner's rename and again before restore.
        fs::rename(&bundle, dir.path().join("original")).unwrap();
        let private = dir.path().join(".naos-update-cleanup");
        DirBuilder::new().mode(0o700).create(&private).unwrap();
        let staged = private.join(identity.staged_name(bundle.file_name().unwrap()));
        fs::write(&staged, b"first replacement").unwrap();
        fs::write(&bundle, b"second replacement").unwrap();
        assert_eq!(
            identity.remove_if_same(&bundle).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&bundle).unwrap(), b"second replacement");
        assert_eq!(fs::read(&staged).unwrap(), b"first replacement");
        fs::remove_file(&bundle).unwrap();
        identity.remove_if_same(&bundle).unwrap();
        assert_eq!(fs::read(&bundle).unwrap(), b"first replacement");
        assert!(!staged.exists());
    }
}

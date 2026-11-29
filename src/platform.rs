#[allow(unused_imports)]
use std::fs;

use std::path::Path;

#[cfg(target_family = "unix")]
fn get_block_size() -> u64 {
    // All os specific implementations of MetadataExt seem to define a block as 512 bytes
    // https://doc.rust-lang.org/std/os/linux/fs/trait.MetadataExt.html#tymethod.st_blocks
    512
}

type InodeAndDevice = (u64, u64);
type FileTime = (i64, i64, i64);

/// The parsed stat fields the walker consumes.
pub type MetadataTuple = (u64, Option<InodeAndDevice>, FileTime);

#[cfg(target_family = "unix")]
pub fn get_metadata<P: AsRef<Path>>(
    path: P,
    use_apparent_size: bool,
    follow_links: bool,
) -> Option<MetadataTuple> {
    let metadata = if follow_links {
        path.as_ref().metadata()
    } else {
        path.as_ref().symlink_metadata()
    };
    match metadata {
        Ok(md) => tuple_from_metadata(&md, use_apparent_size),
        Err(_e) => None,
    }
}

/// Fetch metadata for a `DirEntry` directly via `DirEntry::metadata` (using
/// `fstatat` on Unix without needing an allocated `PathBuf`) unless we must
/// follow a symlink. Returns the parsed tuple plus whether the entry may have
/// hard links (`nlink > 1`).
#[cfg(target_family = "unix")]
pub fn get_entry_metadata(
    entry: &fs::DirEntry,
    path: Option<&Path>,
    use_apparent_size: bool,
    follow_links: bool,
    is_symlink: bool,
) -> Option<(MetadataTuple, bool)> {
    use std::os::unix::fs::MetadataExt;
    let md = if follow_links && is_symlink {
        match path {
            Some(p) => p.metadata(),
            None => entry.path().metadata(),
        }
    } else {
        entry.metadata()
    }
    .ok()?;
    let tuple = tuple_from_metadata(&md, use_apparent_size)?;
    Some((tuple, md.nlink() > 1))
}

/// Extract the data tuple from an already-fetched `Metadata`, no syscall.
#[cfg(target_family = "unix")]
pub fn tuple_from_metadata(
    md: &std::fs::Metadata,
    use_apparent_size: bool,
) -> Option<MetadataTuple> {
    use std::os::unix::fs::MetadataExt;
    let file_size = md.len();
    if use_apparent_size {
        Some((
            file_size,
            Some((md.ino(), md.dev())),
            (md.mtime(), md.atime(), md.ctime()),
        ))
    } else {
        // On NTFS mounts, the reported block count can be unexpectedly large.
        // To avoid overestimating disk usage, cap the allocated size to what the
        // file should occupy based on the file system I/O block size (blksize).
        // Related: https://github.com/bootandy/dust/issues/295
        let blksize = md.blksize();
        let target_size = file_size.div_ceil(blksize) * blksize;
        let reported_size = md.blocks() * get_block_size();

        // File systems can pre-allocate more space for a file than what would be necessary
        let pre_allocation_buffer = blksize * 65536;
        let max_size = target_size + pre_allocation_buffer;
        let allocated_size = if reported_size > max_size {
            target_size
        } else {
            reported_size
        };
        Some((
            allocated_size,
            Some((md.ino(), md.dev())),
            (md.mtime(), md.atime(), md.ctime()),
        ))
    }
}

#[cfg(target_family = "windows")]
fn filetime_to_unix_seconds(filetime: u64) -> i64 {
    const TICKS_PER_SECOND: i128 = 10_000_000;
    const UNIX_EPOCH_FILETIME: i128 = 116_444_736_000_000_000;

    ((i128::from(filetime) - UNIX_EPOCH_FILETIME).div_euclid(TICKS_PER_SECOND)) as i64
}

/// Volume serial number of `path`, following links. `get_metadata` usually
/// skips opening a handle, so its tuple carries no device on Windows.
#[cfg(target_family = "windows")]
pub fn get_volume_serial(path: &Path) -> Option<u64> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_READ_ATTRIBUTES: u32 = 0x0080;
    // Needed to open a handle to a directory.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let info = winapi_util::file::information(winapi_util::Handle::from_file(file)).ok()?;
    Some(info.volume_serial_number())
}

#[cfg(target_family = "windows")]
pub fn get_metadata<P: AsRef<Path>>(
    path: P,
    use_apparent_size: bool,
    follow_links: bool,
) -> Option<MetadataTuple> {
    // On windows opening the file to get size, file ID and volume can be very
    // expensive because 1) it causes a few system calls, and more importantly 2) it can cause
    // windows defender to scan the file.
    // Therefore we try to avoid doing that for common cases, mainly those of
    // plain files:

    // The idea is to make do with the file size that we get from the OS for
    // free as part of iterating a folder. Therefore we want to make sure that
    // it makes sense to use that free size information:

    // Volume boundaries:
    // The user can ask us not to cross volume boundaries. If the DirEntry is a
    // plain file and not a reparse point or other non-trivial stuff, we assume
    // that the file is located on the same volume as the directory that
    // contains it.

    // File ID:
    // This optimization does deprive us of access to a file ID. As a
    // workaround, we just make one up that hopefully does not collide with real
    // file IDs.
    // Hard links: Unresolved. We don't get inode/file index, so hard links
    // count once for each link. Hopefully they are not too commonly in use on
    // windows.

    // Size:
    // We assume (naively?) that for the common cases the free size info is the
    // same as one would get by doing the expensive thing. Sparse, encrypted and
    // compressed files are not included in the common cases, as one can image
    // there being more than view on their size.

    // Savings in orders of magnitude in terms of time, io and cpu have been
    // observed on hdd, windows 10, some 100Ks files taking up some hundreds of
    // GBs:
    // Consistently opening the file: 30 minutes.
    // With this optimization:         8 sec.

    use std::io;
    use winapi_util::Handle;
    fn handle_from_path_limited(path: &Path) -> io::Result<Handle> {
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;

        // So, it seems that it does does have to be that expensive to open
        // files to get their info: Avoiding opening the file with the full
        // GENERIC_READ is key:

        // https://docs.microsoft.com/en-us/windows/win32/secauthz/generic-access-rights:
        // "For example, a Windows file object maps the GENERIC_READ bit to the
        // READ_CONTROL and SYNCHRONIZE standard access rights and to the
        // FILE_READ_DATA, FILE_READ_EA, and FILE_READ_ATTRIBUTES
        // object-specific access rights"

        // The flag FILE_READ_DATA seems to be the expensive one, so we'll avoid
        // that, and a most of the other ones. Simply because it seems that we
        // don't need them.

        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .open(path)?;
        Ok(Handle::from_file(file))
    }

    fn get_metadata_expensive(path: &Path, use_apparent_size: bool) -> Option<MetadataTuple> {
        use winapi_util::file::information;

        let h = handle_from_path_limited(path).ok()?;
        let info = information(&h).ok()?;

        if use_apparent_size {
            use filesize::PathExt;
            Some((
                path.size_on_disk().ok()?,
                Some((info.file_index(), info.volume_serial_number())),
                (
                    filetime_to_unix_seconds(info.last_write_time().unwrap()),
                    filetime_to_unix_seconds(info.last_access_time().unwrap()),
                    filetime_to_unix_seconds(info.creation_time().unwrap()),
                ),
            ))
        } else {
            Some((
                info.file_size(),
                Some((info.file_index(), info.volume_serial_number())),
                (
                    filetime_to_unix_seconds(info.last_write_time().unwrap()),
                    filetime_to_unix_seconds(info.last_access_time().unwrap()),
                    filetime_to_unix_seconds(info.creation_time().unwrap()),
                ),
            ))
        }
    }

    let path = path.as_ref();
    let metadata = if follow_links {
        path.metadata()
    } else {
        path.symlink_metadata()
    };
    match metadata {
        Ok(ref md) => tuple_from_metadata(md, use_apparent_size)
            .or_else(|| get_metadata_expensive(path, use_apparent_size)),
        _ => get_metadata_expensive(path, use_apparent_size),
    }
}

/// Fetch metadata for a `DirEntry` directly via `DirEntry::metadata` (reusing
/// `FindNextFileW` data on Windows without an extra stat or `PathBuf`
/// allocation) unless we must follow a symlink or fall back to the handle path.
#[cfg(target_family = "windows")]
pub fn get_entry_metadata(
    entry: &fs::DirEntry,
    path: Option<&Path>,
    use_apparent_size: bool,
    follow_links: bool,
    is_symlink: bool,
) -> Option<(MetadataTuple, bool)> {
    let md = if follow_links && is_symlink {
        match path {
            Some(p) => p.metadata(),
            None => entry.path().metadata(),
        }
    } else {
        entry.metadata()
    };
    let tuple = match md {
        Ok(ref m) => tuple_from_metadata(m, use_apparent_size).or_else(|| match path {
            Some(p) => get_metadata(p, use_apparent_size, follow_links && is_symlink),
            None => get_metadata(entry.path(), use_apparent_size, follow_links && is_symlink),
        }),
        Err(_) => match path {
            Some(p) => get_metadata(p, use_apparent_size, follow_links && is_symlink),
            None => get_metadata(entry.path(), use_apparent_size, follow_links && is_symlink),
        },
    }?;
    let multiple_links = tuple.1.is_some();
    Some((tuple, multiple_links))
}

/// Extract the data tuple from an already-fetched `Metadata` on Windows.
/// Returns `None` when the file needs the expensive (handle-open) path —
/// the caller must fall back. Directories and normal files always return
/// `Some` (that's the cheap branch the current code already takes).
#[cfg(target_family = "windows")]
pub fn tuple_from_metadata(
    md: &std::fs::Metadata,
    use_apparent_size: bool,
) -> Option<MetadataTuple> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;
    const FILE_ATTRIBUTE_READONLY: u32 = 0x01;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x02;
    const FILE_ATTRIBUTE_SYSTEM: u32 = 0x04;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x00000200;
    const FILE_ATTRIBUTE_PINNED: u32 = 0x00080000;
    const FILE_ATTRIBUTE_UNPINNED: u32 = 0x00100000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x00040000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x00400000;
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x00001000;
    // normally FILE_ATTRIBUTE_SPARSE_FILE would be enough, however Windows sometimes likes to mask it out. see: https://stackoverflow.com/q/54560454
    const IS_PROBABLY_ONEDRIVE: u32 = FILE_ATTRIBUTE_SPARSE_FILE
        | FILE_ATTRIBUTE_PINNED
        | FILE_ATTRIBUTE_UNPINNED
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_OFFLINE;
    let attr_filtered = md.file_attributes()
        & !(FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_SYSTEM);
    if ((attr_filtered & FILE_ATTRIBUTE_ARCHIVE) != 0
        || (attr_filtered & FILE_ATTRIBUTE_DIRECTORY) != 0
        || md.file_attributes() == FILE_ATTRIBUTE_NORMAL)
        && !((attr_filtered & IS_PROBABLY_ONEDRIVE != 0) && use_apparent_size)
    {
        Some((
            md.len(),
            None,
            (
                filetime_to_unix_seconds(md.last_write_time()),
                filetime_to_unix_seconds(md.last_access_time()),
                filetime_to_unix_seconds(md.creation_time()),
            ),
        ))
    } else {
        None
    }
}

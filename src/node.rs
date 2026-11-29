use crate::dir_walker::WalkData;
use crate::platform::{MetadataTuple, get_metadata};
use crate::utils::is_filtered_out_due_to_file_time;
use crate::utils::is_filtered_out_due_to_invert_regex;
use crate::utils::is_filtered_out_due_to_regex;

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub enum NodeKind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Eq, Clone)]
pub struct Node {
    pub name: Box<Path>,
    pub size: u64,
    pub children: Vec<Node>,
    pub inode_device: Option<(u64, u64)>,
    pub depth: u32,
    pub kind: NodeKind,
}

impl Node {
    /// Returns true if this node is a regular file (or a symlink resolving to
    /// one), matching `Path::is_file()` without issuing a `stat` syscall for
    /// non-symlink entries whose type was already recorded during the walk.
    pub fn is_file(&self) -> bool {
        match self.kind {
            NodeKind::File => true,
            NodeKind::Dir | NodeKind::Other => false,
            NodeKind::Symlink => self.name.is_file(),
        }
    }

    /// Returns true if this node is a directory (or a symlink resolving to
    /// one), matching `Path::is_dir()` without issuing a `stat` syscall for
    /// non-symlink entries.
    pub fn is_dir(&self) -> bool {
        match self.kind {
            NodeKind::Dir => true,
            NodeKind::File | NodeKind::Other => false,
            NodeKind::Symlink => self.name.is_dir(),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum FileTime {
    Modified,
    Accessed,
    Changed,
}

impl From<crate::cli::FileTime> for FileTime {
    fn from(time: crate::cli::FileTime) -> Self {
        match time {
            crate::cli::FileTime::Modified => Self::Modified,
            crate::cli::FileTime::Accessed => Self::Accessed,
            crate::cli::FileTime::Changed => Self::Changed,
        }
    }
}

/// Compute the displayed metric (`size`, `1` for filecount, or timestamp) for
/// a single filesystem entry from its `MetadataTuple`.
///
/// When `walk_data.has_any_filter` is false, `path` is not inspected, allowing
/// callers to score non-hardlinked files without allocating a `PathBuf`.
pub fn compute_node_size(
    path: Option<&Path>,
    data: &MetadataTuple,
    is_file: bool,
    walk_data: &WalkData,
) -> u64 {
    let by_filecount = walk_data.by_filecount;
    let by_filetime = &walk_data.by_filetime;

    let regex_filtered = if let Some(p) = path {
        is_filtered_out_due_to_regex(walk_data.filter_regex, p)
            || is_filtered_out_due_to_invert_regex(walk_data.invert_filter_regex, p)
    } else {
        false
    };

    if regex_filtered
        || by_filecount && !is_file
        || [
            (&walk_data.filter_modified_time, data.2.0),
            (&walk_data.filter_accessed_time, data.2.1),
            (&walk_data.filter_changed_time, data.2.2),
        ]
        .iter()
        .any(|(filter_time, actual_time)| {
            is_filtered_out_due_to_file_time(filter_time, *actual_time)
        })
    {
        0
    } else if by_filecount {
        1
    } else if by_filetime.is_some() {
        match by_filetime {
            Some(FileTime::Modified) => data.2.0.unsigned_abs(),
            Some(FileTime::Accessed) => data.2.1.unsigned_abs(),
            Some(FileTime::Changed) => data.2.2.unsigned_abs(),
            None => unreachable!(),
        }
    } else {
        data.0
    }
}

/// Build a Node for a directory or file.
///
/// If `cached` is `Some`, reuse the already-extracted metadata tuple to
/// avoid a stat. `walk_dir` stats each directory once at entry and threads
/// the result through here via `finalize_chain`.
#[allow(clippy::too_many_arguments)]
pub fn build_node(
    dir: PathBuf,
    children: Vec<Node>,
    cached: Option<MetadataTuple>,
    is_symlink: bool,
    is_file: bool,
    kind: NodeKind,
    depth: usize,
    walk_data: &WalkData,
) -> Option<Node> {
    let data = match cached {
        Some(t) => t,
        None => get_metadata(
            &dir,
            walk_data.use_apparent_size,
            walk_data.follow_links && is_symlink,
        )?,
    };
    Some(node_from_tuple(
        dir, children, data, is_file, kind, depth, walk_data,
    ))
}

pub fn node_from_tuple(
    dir: PathBuf,
    children: Vec<Node>,
    data: MetadataTuple,
    is_file: bool,
    kind: NodeKind,
    depth: usize,
    walk_data: &WalkData,
) -> Node {
    let path_for_filter = if walk_data.has_any_filter {
        Some(dir.as_path())
    } else {
        None
    };
    let size = compute_node_size(path_for_filter, &data, is_file, walk_data);

    Node {
        name: dir.into_boxed_path(),
        size,
        children,
        inode_device: data.1,
        depth: depth as u32,
        kind,
    }
}

impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.size == other.size && self.children == other.children
    }
}

impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        self.size
            .cmp(&other.size)
            .then_with(|| self.name.cmp(&other.name))
            .then_with(|| self.children.cmp(&other.children))
    }
}

impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashSet};
use std::fs;
use std::fs::DirEntry;
use std::io::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::node::{FileTime, Node, NodeKind, build_node, compute_node_size};
use crate::platform::{MetadataTuple, get_entry_metadata, tuple_from_metadata};
use crate::progress::{ORDERING, Operation, PAtomicInfo, RuntimeErrors};
use crate::utils::{
    is_filtered_out_due_to_file_time, is_filtered_out_due_to_invert_regex,
    is_filtered_out_due_to_regex,
};
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
#[cfg(shared_extents)]
use std::collections::BTreeMap;
#[cfg(not(shared_extents))]
use std::num::NonZeroU64;

use crate::platform::{SharedBlocks, get_shared_blocks};

// Only pay rayon's per-directory parallel iterator overhead for wide
// directories; smaller directories already run in parallel across tasks via
// `rayon::scope`.
const PARALLEL_ENTRY_THRESHOLD: usize = 64;

#[derive(Debug)]
pub enum Operator {
    Equal = 0,
    LessThan = 1,
    GreaterThan = 2,
}

pub struct WalkData<'a> {
    pub ignore_directories: HashSet<PathBuf>,
    pub filter_regex: &'a [Regex],
    pub invert_filter_regex: &'a [Regex],
    pub allowed_filesystems: HashSet<u64>,
    pub filter_modified_time: Option<(Operator, i64)>,
    pub filter_accessed_time: Option<(Operator, i64)>,
    pub filter_changed_time: Option<(Operator, i64)>,
    pub use_apparent_size: bool,
    pub by_filecount: bool,
    pub by_filetime: &'a Option<FileTime>,
    pub ignore_hidden: bool,
    pub follow_links: bool,
    pub progress_data: Arc<PAtomicInfo>,
    pub errors: Arc<Mutex<RuntimeErrors>>,
    // True iff any of the filter-style WalkData fields (ignore_directories,
    // allowed_filesystems, filter_*_time, filter_regex, invert_filter_regex)
    // would do work in `ignore_file`. Computed once in main.rs so the hot
    // path in `process_entry` can skip the function call entirely when no
    // filter flags are set.
    pub has_any_filter: bool,
    // `--shared-blocks`: collects the `SharedBlocks` of each file that shares
    // blocks so `clean_inodes` can count blocks shared between files (clones)
    // only once. Kept out of `Node` so it costs nothing when the flag is off.
    // main.rs leaves it `None` for modes where it means nothing (apparent
    // size, counts, times).
    pub shared_blocks: Option<Mutex<SharedMap>>,
    // Maximum number of non-hardlinked direct file children to keep per
    // directory (`None` keeps all files). Direct files ranked below the top K
    // by `(size, name)` are folded directly into their parent directory's size
    // without allocating a `PathBuf` or `Node`.
    pub max_file_children_per_dir: Option<usize>,
    // Maximum display depth (`usize::MAX` when unbounded). At `depth >= max_depth`
    // non-hardlinked direct files can never be displayed and are folded.
    pub max_depth: usize,
    // Mirrors `--only-dir` (false when `--file-types` is active). Below depth 0
    // non-hardlinked direct files are never displayed and are folded.
    pub only_dir: bool,
}

// The `SharedBlocks` of files that share blocks, by (inode, device).
pub type SharedMap = FxHashMap<(u64, u64), SharedBlocks>;

// Shared blocks already counted: (device, clone id) pairs.
#[cfg(not(shared_extents))]
type CountedShared = FxHashSet<(u64, NonZeroU64)>;
// Device byte ranges already counted, per device: start -> end, disjoint.
#[cfg(shared_extents)]
type CountedShared = FxHashMap<u64, BTreeMap<u64, u64>>;

// Per-directory bookkeeping used during the parallel walk. Each directory gets
// one `PendingDir`. Subdirectory tasks hold an `Arc` back to their parent so
// they can push their finished `Node` into the parent's `children` and
// decrement `pending`. When `pending` reaches zero the directory is ready to
// be built and handed up to its own parent.
struct PendingDir {
    dir: PathBuf,
    depth: usize,
    is_symlink: bool,
    parent: Option<Arc<PendingDir>>,
    // Starts at 1 for the directory itself; incremented per spawned
    // subdirectory task. Each completion decrements by 1. Reaching 0
    // means this directory and all descendants are done.
    pending: AtomicUsize,
    // (child Nodes, folded size/max-time of pruned non-hardlinked direct files)
    children: Mutex<(Vec<Node>, u64)>,
    // Cached stat for this directory, set once at `walk_dir` entry and
    // consumed at `finalize_chain`. Avoids a second stat per directory
    // (one for the is_dir/is_file branching, one to build the Node).
    // We cache the parsed `MetadataTuple` rather than `std::fs::Metadata`
    // Just the info we need, ~120 B/dir smaller, and `Copy`.
    // `None` means the stat failed (broken symlink, raced deletion, ...).
    cached_metadata: OnceLock<Option<MetadataTuple>>,
    cached_kind: OnceLock<NodeKind>,
}

#[inline]
fn fold_size(acc: &mut u64, size: u64, by_filetime: bool) {
    if by_filetime {
        if size > *acc {
            *acc = size;
        }
    } else {
        *acc += size;
    }
}

#[inline]
fn join_exact_path(parent: &Path, entry: &DirEntry) -> PathBuf {
    let name = entry.file_name();
    let mut p = PathBuf::with_capacity(parent.as_os_str().len() + 1 + name.len());
    p.push(parent);
    p.push(&name);
    p
}

#[inline]
fn join_exact_boxed(parent: &Path, entry: &DirEntry) -> Box<Path> {
    join_exact_path(parent, entry).into_boxed_path()
}

#[inline]
fn effective_file_limit(dir_depth: usize, walk_data: &WalkData) -> Option<usize> {
    if walk_data.shared_blocks.is_some() {
        return None;
    }
    if dir_depth >= walk_data.max_depth || (walk_data.only_dir && dir_depth > 0) {
        Some(0)
    } else {
        walk_data.max_file_children_per_dir
    }
}

struct DirBatch {
    kept: Vec<Node>,
    top_k: BinaryHeap<Reverse<Node>>,
    folded_size: u64,
    file_count: u64,
    total_file_size: u64,
    spawned_subdirs: bool,
}

impl DirBatch {
    fn new(limit: Option<usize>) -> Self {
        Self {
            kept: Vec::new(),
            top_k: match limit {
                Some(k) if k > 0 => BinaryHeap::with_capacity(k.min(64)),
                _ => BinaryHeap::new(),
            },
            folded_size: 0,
            file_count: 0,
            total_file_size: 0,
            spawned_subdirs: false,
        }
    }

    fn merge(mut self, mut other: Self, limit: Option<usize>, by_filetime: bool) -> Self {
        if self.kept.len() < other.kept.len() {
            std::mem::swap(&mut self.kept, &mut other.kept);
        }
        self.kept.extend(other.kept);
        fold_size(&mut self.folded_size, other.folded_size, by_filetime);
        self.file_count += other.file_count;
        self.total_file_size += other.total_file_size;
        self.spawned_subdirs |= other.spawned_subdirs;

        if let Some(k) = limit
            && k > 0
        {
            if self.top_k.len() < other.top_k.len() {
                std::mem::swap(&mut self.top_k, &mut other.top_k);
            }
            for Reverse(node) in other.top_k {
                if self.top_k.len() < k {
                    self.top_k.push(Reverse(node));
                } else if let Some(min_node) = self.top_k.peek() {
                    if node > min_node.0 {
                        let Reverse(evicted) = self.top_k.pop().unwrap();
                        fold_size(&mut self.folded_size, evicted.size, by_filetime);
                        self.top_k.push(Reverse(node));
                    } else {
                        fold_size(&mut self.folded_size, node.size, by_filetime);
                    }
                }
            }
        }
        self
    }

    fn into_children(mut self) -> (Vec<Node>, u64) {
        if !self.top_k.is_empty() {
            self.kept.reserve(self.top_k.len());
            self.kept.extend(self.top_k.into_iter().map(|r| r.0));
        }
        (self.kept, self.folded_size)
    }
}

pub fn walk_it(dirs: HashSet<PathBuf>, walk_data: &WalkData) -> Vec<Node> {
    // FxHash is substantially faster than std's default SipHash on small
    // primitive keys. DoS resistance is irrelevant here; the keys are
    // (inode, device) pairs from the filesystem, not user input.
    let mut inodes: FxHashSet<(u64, u64)> = FxHashSet::default();
    let mut counted = CountedShared::default();
    let mut top_level_nodes: Vec<Node> = Vec::new();

    // Check symlink status of each root upfront so we know whether any root
    // could alias another root via a symlink when skipping nlink == 1 tracking.
    let roots: Vec<(PathBuf, bool)> = dirs
        .into_iter()
        .map(|d| {
            let is_sym = fs::symlink_metadata(&d)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            (d, is_sym)
        })
        .collect();
    let any_root_is_symlink = roots.iter().any(|(_, is_sym)| *is_sym);
    let skip_single_link_inodes = walk_data.use_apparent_size
        || (walk_data.shared_blocks.is_none() && !walk_data.follow_links && !any_root_is_symlink);

    for (d, root_is_symlink) in roots {
        walk_data.progress_data.clear_state(&d);

        // Synthetic outer parent above the root. Lets `finalize_chain` build
        // the root's Node via the same code path as every other directory: it
        // pushes the finished root Node into `outer.children`, then bubbles
        // one more time and stops at outer's `parent: None` early-return
        // before any further build_node call. We drain `outer.children`
        // afterwards.
        let outer = Arc::new(PendingDir {
            dir: PathBuf::new(),
            depth: 0,
            is_symlink: false,
            parent: None,
            pending: AtomicUsize::new(1),
            children: Mutex::new((Vec::new(), 0)),
            cached_metadata: OnceLock::new(),
            cached_kind: OnceLock::new(),
        });
        let root = Arc::new(PendingDir {
            dir: d,
            depth: 0,
            is_symlink: root_is_symlink,
            parent: Some(outer.clone()),
            // Sentinel +1: ensures subdirectory tasks can't bubble through
            // finalize_chain until the root's own scan is done.
            pending: AtomicUsize::new(1),
            children: Mutex::new((Vec::new(), 0)),
            cached_metadata: OnceLock::new(),
            cached_kind: OnceLock::new(),
        });

        // Single scope per root: all descendant work runs as flat tasks inside
        // it, so stack depth is O(1) regardless of tree depth.
        rayon::scope(|s| {
            s.spawn(move |s| walk_dir(s, root, walk_data, skip_single_link_inodes));
        });

        walk_data
            .progress_data
            .state
            .store(Operation::PREPARING, ORDERING);

        let shared = walk_data
            .shared_blocks
            .as_ref()
            .map(|m| std::mem::take(&mut *m.lock().unwrap()))
            .unwrap_or_default();
        let mut outer_children = std::mem::take(&mut outer.children.lock().unwrap().0);
        if let Some(node) = outer_children.pop()
            && let Some(cleaned) = clean_inodes(node, &mut inodes, &mut counted, &shared, walk_data)
        {
            top_level_nodes.push(cleaned);
        }
    }
    top_level_nodes
}

// Remove files which have the same inode, we don't want to double count them.
// Likewise, under `--shared-blocks`, subtract the blocks a file shares with a
// file already counted (clones); the first file visited owns them.
fn clean_inodes(
    mut x: Node,
    inodes: &mut FxHashSet<(u64, u64)>,
    counted: &mut CountedShared,
    shared: &SharedMap,
    walk_data: &WalkData,
) -> Option<Node> {
    if clean_inodes_in_place(&mut x, inodes, counted, shared, walk_data) {
        Some(x)
    } else {
        None
    }
}

fn clean_inodes_in_place(
    x: &mut Node,
    inodes: &mut FxHashSet<(u64, u64)>,
    counted: &mut CountedShared,
    shared: &SharedMap,
    walk_data: &WalkData,
) -> bool {
    if !walk_data.use_apparent_size
        && let Some(id) = x.inode_device
        && !inodes.insert(id)
    {
        return false;
    }

    let own_size = match x.inode_device.and_then(|id| Some((id.1, shared.get(&id)?))) {
        Some((dev, blocks)) => x
            .size
            .saturating_sub(already_counted(blocks, x.size, dev, counted)),
        None => x.size,
    };

    // Sort children for predictable hardlink dedup order only when dedup is
    // active. Non-hardlinked leaf files (`inode_device.is_none()` and empty
    // `children`) never touch `inodes`, so partition tracked/branch entries to
    // the front in O(n) and sort only that prefix. `sort_by_inode` is a strict
    // total order, so `sort_unstable_by` matches `sort_by` without allocating a
    // merge buffer.
    if !walk_data.use_apparent_size && x.children.len() > 1 {
        let mut tracked_len = 0;
        for i in 0..x.children.len() {
            if x.children[i].inode_device.is_some() || !x.children[i].children.is_empty() {
                x.children.swap(tracked_len, i);
                tracked_len += 1;
            }
        }
        if tracked_len > 1 {
            x.children[..tracked_len].sort_unstable_by(sort_by_inode);
        }
    }

    let by_filetime = walk_data.by_filetime.is_some();
    let mut agg = if by_filetime { x.size } else { own_size };
    x.children.retain_mut(|c| {
        if clean_inodes_in_place(c, inodes, counted, shared, walk_data) {
            fold_size(&mut agg, c.size, by_filetime);
            true
        } else {
            false
        }
    });
    x.size = agg;
    true
}

// How many bytes of `x` another file has already been charged for.
// A full clone of a file already counted shares all of its blocks.
#[cfg(not(shared_extents))]
fn already_counted(blocks: &SharedBlocks, size: u64, dev: u64, counted: &mut CountedShared) -> u64 {
    match *blocks {
        Some(clone_id) if !counted.insert((dev, clone_id)) => size,
        _ => 0,
    }
}

#[cfg(shared_extents)]
fn already_counted(
    blocks: &SharedBlocks,
    _size: u64,
    dev: u64,
    counted: &mut CountedShared,
) -> u64 {
    let ranges = counted.entry(dev).or_default();
    blocks.iter().map(|&(s, e)| count_range(ranges, s, e)).sum()
}

// Marks the device byte range `[start, end)` as counted and returns how many
// of its bytes had been counted already. Works on byte ranges rather than
// whole extents because two clones can split the same blocks into
// differently sized extents once either of them is partly rewritten.
#[cfg(shared_extents)]
fn count_range(ranges: &mut BTreeMap<u64, u64>, start: u64, end: u64) -> u64 {
    // The first range that can touch ours is the last one starting at or
    // before `start`, if it reaches `start`; the rest start inside ours.
    let from = ranges
        .range(..=start)
        .next_back()
        .filter(|&(_, &e)| e >= start)
        .map_or(start, |(&s, _)| s);
    let touching: Vec<(u64, u64)> = ranges.range(from..=end).map(|(&s, &e)| (s, e)).collect();

    // Merge everything touching into one range so the map stays small.
    let (mut merged_start, mut merged_end) = (start, end);
    let mut already_counted = 0;
    for (s, e) in touching {
        already_counted += e.min(end).saturating_sub(s.max(start));
        merged_start = merged_start.min(s);
        merged_end = merged_end.max(e);
        ranges.remove(&s);
    }
    ranges.insert(merged_start, merged_end);
    already_counted
}

fn sort_by_inode(a: &Node, b: &Node) -> std::cmp::Ordering {
    // Sorting by inode is quicker than by sorting by name/size
    match (a.inode_device, b.inode_device) {
        (Some(x), Some(y)) => {
            if x.0 != y.0 {
                x.0.cmp(&y.0)
            } else if x.1 != y.1 {
                x.1.cmp(&y.1)
            } else {
                a.name.cmp(&b.name)
            }
        }
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => a.name.cmp(&b.name),
    }
}

// Check if `path` is inside ignored directory
fn is_ignored_path(path: &Path, walk_data: &WalkData) -> bool {
    if walk_data.ignore_directories.contains(path) {
        return true;
    }

    // Entry is inside an ignored absolute path.
    // Absolute paths should be canonicalized before being added to
    // `WalkData.ignore_directories`. Canonicalize `path` at most once
    // (and only if there is at least one absolute ignore path), instead
    // of re-canonicalizing inside the loop per ignored entry.
    let mut absolute_entry_path: Option<PathBuf> = None;
    for ignored_path in walk_data.ignore_directories.iter() {
        if !ignored_path.is_absolute() {
            continue;
        }
        let canon = absolute_entry_path
            .get_or_insert_with(|| std::fs::canonicalize(path).unwrap_or_default());
        if canon.starts_with(ignored_path) {
            return true;
        }
    }

    false
}

// Predicate for whether `ignore_file`'s filter checks would consult any
// `MetadataTuple` field (dev or m/a/c times). Path-only filters (regex,
// `--ignore-directory`) don't need a stat.
fn filter_needs_metadata(walk_data: &WalkData) -> bool {
    !walk_data.allowed_filesystems.is_empty()
        || walk_data.filter_accessed_time.is_some()
        || walk_data.filter_modified_time.is_some()
        || walk_data.filter_changed_time.is_some()
}

// `metadata` is the entry's pre-fetched stat tuple (or `None` if nothing
// here would have needed it). The caller fetches it once and threads it
// through to `build_node` afterwards, so we never stat the same file
// twice on a filter-active walk.
fn ignore_file(
    path: &Path,
    file_type: std::fs::FileType,
    metadata: Option<&MetadataTuple>,
    walk_data: &WalkData,
) -> bool {
    // `is_ignored_path` is a no-op when no ignore dirs are configured, but the
    // guard still pays off: it skips the HashSet hash+probe on every entry.
    if !walk_data.ignore_directories.is_empty() && is_ignored_path(path, walk_data) {
        return true;
    }

    let is_dot_file = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|s| s.starts_with('.'));

    if !walk_data.allowed_filesystems.is_empty()
        && let Some((_size, Some((_id, dev)), _gunk)) = metadata
        && !walk_data.allowed_filesystems.contains(dev)
    {
        return true;
    }

    // The cheap Windows metadata path has no volume serial. Only a followed
    // link (symlink, junction, mounted folder) can lead to another volume, so
    // look the serial up for those.
    #[cfg(target_family = "windows")]
    if !walk_data.allowed_filesystems.is_empty()
        && walk_data.follow_links
        && file_type.is_symlink()
        && crate::platform::get_volume_serial(path)
            .is_some_and(|dev| !walk_data.allowed_filesystems.contains(&dev))
    {
        return true;
    }

    let has_time_filter = walk_data.filter_accessed_time.is_some()
        || walk_data.filter_modified_time.is_some()
        || walk_data.filter_changed_time.is_some();

    // `file_type` from the d_type-based DirEntry::file_type already tells
    // us whether this is a regular file. For symlinks we still need one
    // `path.is_file()` syscall (metadata follows the link) to match the
    // previous behavior so do it at most once and cache it.
    let is_file_for_filter = file_type.is_file() || (file_type.is_symlink() && path.is_file());

    if has_time_filter
        && let Some((_, _, (modified_time, accessed_time, changed_time))) = metadata
        && is_file_for_filter
        && [
            (&walk_data.filter_modified_time, *modified_time),
            (&walk_data.filter_accessed_time, *accessed_time),
            (&walk_data.filter_changed_time, *changed_time),
        ]
        .iter()
        .any(|(filter_time, actual_time)| {
            is_filtered_out_due_to_file_time(filter_time, *actual_time)
        })
    {
        return true;
    }

    // Keeping `walk_data.filter_regex.is_empty()` is important for performance reasons, it stops unnecessary work
    if !walk_data.filter_regex.is_empty()
        && is_file_for_filter
        && is_filtered_out_due_to_regex(walk_data.filter_regex, path)
    {
        return true;
    }

    if !walk_data.invert_filter_regex.is_empty()
        && is_file_for_filter
        && is_filtered_out_due_to_invert_regex(walk_data.invert_filter_regex, path)
    {
        return true;
    }

    is_dot_file && walk_data.ignore_hidden
}

fn walk_dir<'scope>(
    scope: &rayon::Scope<'scope>,
    pending: Arc<PendingDir>,
    walk_data: &'scope WalkData<'scope>,
    skip_single_link_inodes: bool,
) {
    let md_result = if pending.is_symlink {
        fs::metadata(&pending.dir)
    } else {
        fs::symlink_metadata(&pending.dir)
    };
    let (is_dir_path, is_file_path, tuple) = match &md_result {
        Ok(m) => (
            m.is_dir(),
            m.is_file(),
            tuple_from_metadata(m, walk_data.use_apparent_size),
        ),
        Err(_) => (false, false, None),
    };
    let dir_kind = if is_dir_path {
        NodeKind::Dir
    } else if is_file_path {
        NodeKind::File
    } else {
        NodeKind::Other
    };
    let _ = pending.cached_metadata.set(tuple);
    let _ = pending.cached_kind.set(dir_kind);

    let mut leaf_batch: Option<(Vec<Node>, u64)> = None;

    if is_dir_path {
        // EINTR is the only retryable error. Looping iteratively (rather than
        // recursing on retry, like the old code) keeps stack depth O(1).
        loop {
            let entries = match fs::read_dir(&pending.dir) {
                Ok(entries) => entries,
                Err(ref failed) => {
                    record_error(failed, &pending.dir, walk_data);
                    if is_retryable(failed) {
                        continue;
                    }
                    break;
                }
            };

            // Drain into a Vec before doing anything observable on `pending`.
            // This is the load-bearing structural choice for retry safety: if
            // we decide to retry, we throw the Vec away and re-list, with no
            // spawned subdir tasks or pushed file nodes to roll back.
            let collected: Vec<_> = entries.collect();

            // If any entry yielded a retryable error, throw the Vec away and
            // re-list. We record only that one error (which bumps the EINTR
            // counter and trips a panic threshold if retries are runaway);
            // other errors aren't recorded yet because they'll resurface on
            // retry if they're real, and recording them now would log
            // phantoms when the retry succeeds cleanly.
            if let Some(failed) = collected
                .iter()
                .filter_map(|r| r.as_ref().err())
                .find(|e| is_retryable(e))
            {
                record_error(failed, &pending.dir, walk_data);
                continue;
            }

            let file_limit = effective_file_limit(pending.depth, walk_data);
            let by_filetime = walk_data.by_filetime.is_some();

            let batch = if collected.len() < PARALLEL_ENTRY_THRESHOLD {
                let mut batch = DirBatch::new(file_limit);
                for r in collected {
                    match r {
                        Ok(entry) => process_entry(
                            scope,
                            &pending,
                            &entry,
                            walk_data,
                            skip_single_link_inodes,
                            file_limit,
                            by_filetime,
                            &mut batch,
                        ),
                        Err(failed) => record_error(&failed, &pending.dir, walk_data),
                    }
                }
                batch
            } else {
                collected
                    .into_par_iter()
                    .fold(
                        || DirBatch::new(file_limit),
                        |mut batch, r| {
                            match r {
                                Ok(entry) => process_entry(
                                    scope,
                                    &pending,
                                    &entry,
                                    walk_data,
                                    skip_single_link_inodes,
                                    file_limit,
                                    by_filetime,
                                    &mut batch,
                                ),
                                Err(failed) => record_error(&failed, &pending.dir, walk_data),
                            }
                            batch
                        },
                    )
                    .reduce(
                        || DirBatch::new(file_limit),
                        |a, b| a.merge(b, file_limit, by_filetime),
                    )
            };

            if batch.file_count > 0 {
                let prog_data = &walk_data.progress_data;
                prog_data
                    .num_files
                    .fetch_add(batch.file_count as usize, ORDERING);
                if batch.total_file_size > 0 {
                    prog_data
                        .total_file_size
                        .fetch_add(batch.total_file_size, ORDERING);
                }
            }

            let spawned_subdirs = batch.spawned_subdirs;
            let (file_nodes, folded_size) = batch.into_children();

            if !spawned_subdirs {
                // Leaf directory: no child tasks hold a reference to `pending`,
                // so we can build its Node without touching `pending.children`.
                leaf_batch = Some((file_nodes, folded_size));
            } else {
                let (parent, children, total_folded) = {
                    let mut children_guard = pending.children.lock().unwrap();
                    if children_guard.0.is_empty() {
                        children_guard.0 = file_nodes;
                    } else if !file_nodes.is_empty() {
                        children_guard.0.extend(file_nodes);
                    }
                    children_guard.1 = folded_size;
                    if pending.pending.fetch_sub(1, AtomicOrdering::Relaxed) != 1 {
                        return;
                    }
                    let Some(parent) = pending.parent.clone() else {
                        return;
                    };
                    let (children, folded) = std::mem::take(&mut *children_guard);
                    (parent, children, folded)
                };
                let node = finish_pending_node(pending, children, total_folded, walk_data);
                finalize_chain_from_parent(parent, node, walk_data);
                return;
            }
            break;
        }
    } else if !is_file_path {
        let mut editable_error = walk_data.errors.lock().unwrap();
        let bad_file = pending.dir.as_os_str().to_string_lossy().into();
        editable_error.file_not_found.insert(bad_file);
    }

    if let Some((children, folded_size)) = leaf_batch {
        let Some(parent) = pending.parent.clone() else {
            return;
        };
        let node = finish_pending_node(pending, children, folded_size, walk_data);
        finalize_chain_from_parent(parent, node, walk_data);
        return;
    }

    finalize_chain(pending, walk_data);
}

#[allow(clippy::too_many_arguments)]
fn process_entry<'scope>(
    scope: &rayon::Scope<'scope>,
    pending: &Arc<PendingDir>,
    entry: &DirEntry,
    walk_data: &'scope WalkData<'scope>,
    skip_single_link_inodes: bool,
    file_limit: Option<usize>,
    by_filetime: bool,
    batch: &mut DirBatch,
) {
    let Ok(file_type) = entry.file_type() else {
        return;
    };
    let is_symlink = file_type.is_symlink();
    let mut path_opt: Option<PathBuf> = None;
    let mut prefetched: Option<(MetadataTuple, bool)> = None;

    // Fast path: no filters means `ignore_file` has nothing to do and we can
    // avoid allocating `entry.path()` entirely for files that get folded.
    if walk_data.has_any_filter {
        let path = entry.path();
        if filter_needs_metadata(walk_data) {
            prefetched = get_entry_metadata(
                entry,
                Some(&path),
                walk_data.use_apparent_size,
                walk_data.follow_links,
                is_symlink,
            );
        }
        if ignore_file(
            &path,
            file_type,
            prefetched.as_ref().map(|(t, _)| t),
            walk_data,
        ) {
            return;
        }
        path_opt = Some(path);
    } else if walk_data.ignore_hidden && entry.file_name().to_str().unwrap_or("").starts_with('.') {
        return;
    }

    // If the entry is a directory we'll spawn off a new task to walk it.
    if file_type.is_dir() || (walk_data.follow_links && is_symlink) {
        // Increment must happen before scope.spawn so a fast child's decrement
        // can never observe pending = 0 before this walk_dir's finalize_chain
        // runs. It can be Relaxed ordering because rayon's scope spawn does
        // its own fencing.
        pending.pending.fetch_add(1, AtomicOrdering::Relaxed);
        batch.spawned_subdirs = true;

        let dir_path = path_opt.unwrap_or_else(|| join_exact_path(&pending.dir, entry));
        let child = Arc::new(PendingDir {
            dir: dir_path,
            depth: pending.depth + 1,
            is_symlink,
            parent: Some(pending.clone()),
            pending: AtomicUsize::new(1),
            children: Mutex::new((Vec::new(), 0)),
            cached_metadata: OnceLock::new(),
            cached_kind: OnceLock::new(),
        });
        scope.spawn(move |s| walk_dir(s, child, walk_data, skip_single_link_inodes));
        return;
    }

    // Under `-f` / `--filecount` without metadata-needing filters, synthesize
    // the tuple from `d_ino` + parent dev to avoid per-file `statx`. Because we
    // don't read `st_nlink`, mark `multiple_links = true` so hardlinks still go
    // through `clean_inodes`.
    #[cfg(target_family = "unix")]
    if prefetched.is_none() && walk_data.by_filecount && !walk_data.follow_links {
        use std::os::unix::fs::DirEntryExt;
        let parent_dev = pending
            .cached_metadata
            .get()
            .copied()
            .flatten()
            .and_then(|t| t.1.map(|(_, dev)| dev))
            .unwrap_or(0);
        prefetched = Some(((0, Some((entry.ino(), parent_dev)), (0, 0, 0)), true));
    }

    let Some((mut tuple, multiple_links)) = prefetched.or_else(|| {
        get_entry_metadata(
            entry,
            path_opt.as_deref(),
            walk_data.use_apparent_size,
            walk_data.follow_links,
            is_symlink,
        )
    }) else {
        batch.file_count += 1;
        return;
    };

    // When `follow_links` is off and no root is a symlink, `lstat` returns each
    // entry's own inode (including symlinks); `nlink == 1` means no other path
    // in the walk can share that inode, so it can skip `clean_inodes` tracking.
    let needs_inode_dedup = !walk_data.use_apparent_size
        && tuple.1.is_some()
        && (!skip_single_link_inodes || multiple_links);
    if !needs_inode_dedup {
        tuple.1 = None;
    }

    let path_for_filter = if walk_data.has_any_filter {
        path_opt.as_deref()
    } else {
        None
    };
    let is_regular_file = file_type.is_file();
    let file_size = compute_node_size(path_for_filter, &tuple, is_regular_file, walk_data);

    // Skip files a filter zeroed out: their blocks must stay unclaimed so a
    // clone that is shown gets charged for them.
    if let Some(shared) = &walk_data.shared_blocks
        && is_regular_file
        && file_size > 0
        && let Some(id) = tuple.1
    {
        let p = path_opt.get_or_insert_with(|| join_exact_path(&pending.dir, entry));
        let blocks = get_shared_blocks(p, id.1);
        if blocks != SharedBlocks::default() {
            shared.lock().unwrap().insert(id, blocks);
        }
    }

    batch.file_count += 1;
    batch.total_file_size += file_size;

    let kind = if is_symlink {
        NodeKind::Symlink
    } else if is_regular_file {
        NodeKind::File
    } else {
        NodeKind::Other
    };

    if needs_inode_dedup || file_limit.is_none() {
        let name = path_opt
            .map(PathBuf::into_boxed_path)
            .unwrap_or_else(|| join_exact_boxed(&pending.dir, entry));
        batch.kept.push(Node {
            name,
            size: file_size,
            children: Vec::new(),
            inode_device: tuple.1,
            depth: pending.depth as u32,
            kind,
        });
        return;
    }

    let k = file_limit.unwrap();
    if k == 0 {
        fold_size(&mut batch.folded_size, file_size, by_filetime);
        return;
    }

    if batch.top_k.len() < k {
        let name = path_opt
            .map(PathBuf::into_boxed_path)
            .unwrap_or_else(|| join_exact_boxed(&pending.dir, entry));
        batch.top_k.push(Reverse(Node {
            name,
            size: file_size,
            children: Vec::new(),
            inode_device: None,
            depth: pending.depth as u32,
            kind,
        }));
        return;
    }

    // Compare against the smallest retained entry before allocating a full
    // `PathBuf`. Because all siblings in `pending` share the same parent
    // directory, comparing file names breaks size ties identically to `Path::cmp`.
    let dominates_min = {
        let min_node = &batch.top_k.peek().unwrap().0;
        if file_size != min_node.size {
            file_size > min_node.size
        } else {
            match &path_opt {
                Some(p) => p.as_path() > &*min_node.name,
                None => {
                    entry.file_name().as_os_str() > min_node.name.file_name().unwrap_or_default()
                }
            }
        }
    };

    if !dominates_min {
        fold_size(&mut batch.folded_size, file_size, by_filetime);
        return;
    }

    let name = path_opt
        .map(PathBuf::into_boxed_path)
        .unwrap_or_else(|| join_exact_boxed(&pending.dir, entry));
    let Reverse(evicted) = batch.top_k.pop().unwrap();
    fold_size(&mut batch.folded_size, evicted.size, by_filetime);
    batch.top_k.push(Reverse(Node {
        name,
        size: file_size,
        children: Vec::new(),
        inode_device: None,
        depth: pending.depth as u32,
        kind,
    }));
}

fn finish_pending_node(
    pending: Arc<PendingDir>,
    children: Vec<Node>,
    folded_size: u64,
    walk_data: &WalkData,
) -> Option<Node> {
    let cached = pending.cached_metadata.get().copied().flatten();
    let kind = pending
        .cached_kind
        .get()
        .copied()
        .unwrap_or(NodeKind::Other);
    let is_symlink = pending.is_symlink;
    let depth = pending.depth;
    let dir = match Arc::try_unwrap(pending) {
        Ok(owned) => owned.dir,
        Err(arc) => arc.dir.clone(),
    };
    let mut node = build_node(
        dir, children, cached, is_symlink, false, kind, depth, walk_data,
    )?;
    if folded_size > 0 {
        fold_size(&mut node.size, folded_size, walk_data.by_filetime.is_some());
    }
    Some(node)
}

// Iteratively bubbles completions up the parent chain, taking exactly one
// lock per directory along the way.
fn finalize_chain(pending: Arc<PendingDir>, walk_data: &WalkData) {
    finalize_chain_inner(pending, None, walk_data);
}

fn finalize_chain_from_parent(
    parent: Arc<PendingDir>,
    node_to_push: Option<Node>,
    walk_data: &WalkData,
) {
    finalize_chain_inner(parent, node_to_push, walk_data);
}

fn finalize_chain_inner(
    mut pending: Arc<PendingDir>,
    mut node_to_push: Option<Node>,
    walk_data: &WalkData,
) {
    loop {
        let (parent, children, folded_size) = {
            let mut children_guard = pending.children.lock().unwrap();
            if let Some(n) = node_to_push.take() {
                children_guard.0.push(n);
            }
            // Relaxed: the children mutex carries the happens-before edge
            // an Acquire fence would otherwise provide.
            if pending.pending.fetch_sub(1, AtomicOrdering::Relaxed) != 1 {
                return;
            }
            let Some(parent) = pending.parent.clone() else {
                return;
            };
            let (children, folded) = std::mem::take(&mut *children_guard);
            (parent, children, folded)
        };
        node_to_push = finish_pending_node(pending, children, folded_size, walk_data);
        pending = parent;
    }
}

fn is_retryable(failed: &Error) -> bool {
    failed.kind() == std::io::ErrorKind::Interrupted
}

fn record_error(failed: &Error, dir: &Path, walk_data: &WalkData) {
    let mut editable_error = walk_data.errors.lock().unwrap();
    match failed.kind() {
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::InvalidInput => {
            editable_error
                .no_permissions
                .insert(dir.to_string_lossy().into());
        }
        std::io::ErrorKind::NotFound => {
            editable_error.file_not_found.insert(failed.to_string());
        }
        std::io::ErrorKind::Interrupted => {
            editable_error.interrupted_error += 1;
            // This does happen on some systems. It was set to 3 but sometimes dust runs would exceed this
            // However, if there is no limit this results in infinite retrys and dust never finishes
            if editable_error.interrupted_error > 999 {
                eprintln!(
                    "Too many Interrupted Errors occurred while scanning filesystem, skipping: {}",
                    dir.to_string_lossy()
                );
            }
        }
        _ => {
            editable_error.unknown_error.insert(failed.to_string());
        }
    }
}

mod tests {

    #[allow(unused_imports)]
    use super::*;

    #[cfg(test)]
    fn create_node() -> Node {
        Node {
            name: PathBuf::new().into_boxed_path(),
            size: 10,
            children: vec![],
            inode_device: Some((5, 6)),
            depth: 0,
            kind: NodeKind::File,
        }
    }

    #[cfg(test)]
    fn create_walker<'a>(use_apparent_size: bool) -> WalkData<'a> {
        use crate::PIndicator;
        let indicator = PIndicator::build_me();
        WalkData {
            ignore_directories: HashSet::new(),
            filter_regex: &[],
            invert_filter_regex: &[],
            allowed_filesystems: HashSet::new(),
            filter_modified_time: Some((Operator::GreaterThan, 0)),
            filter_accessed_time: Some((Operator::GreaterThan, 0)),
            filter_changed_time: Some((Operator::GreaterThan, 0)),
            use_apparent_size,
            by_filecount: false,
            by_filetime: &None,
            ignore_hidden: false,
            follow_links: false,
            progress_data: indicator.data.clone(),
            errors: Arc::new(Mutex::new(RuntimeErrors::default())),
            has_any_filter: true,
            shared_blocks: None,
            max_file_children_per_dir: None,
            max_depth: usize::MAX,
            only_dir: false,
        }
    }

    #[test]
    #[allow(clippy::redundant_clone)]
    fn test_should_ignore_file() {
        let mut inodes = FxHashSet::default();
        let mut counted = CountedShared::default();
        let shared = SharedMap::default();
        let n = create_node();
        let walkdata = create_walker(false);

        // First time we insert the node
        assert_eq!(
            clean_inodes(n.clone(), &mut inodes, &mut counted, &shared, &walkdata),
            Some(n.clone())
        );

        // Second time is a duplicate - we ignore it
        assert_eq!(
            clean_inodes(n.clone(), &mut inodes, &mut counted, &shared, &walkdata),
            None
        );
    }

    #[test]
    #[allow(clippy::redundant_clone)]
    fn test_should_not_ignore_files_if_using_apparent_size() {
        let mut inodes = FxHashSet::default();
        let mut counted = CountedShared::default();
        let shared = SharedMap::default();
        let n = create_node();
        let walkdata = create_walker(true);

        // If using apparent size we include Nodes, even if duplicate inodes
        assert_eq!(
            clean_inodes(n.clone(), &mut inodes, &mut counted, &shared, &walkdata),
            Some(n.clone())
        );
        assert_eq!(
            clean_inodes(n.clone(), &mut inodes, &mut counted, &shared, &walkdata),
            Some(n.clone())
        );
    }

    #[cfg(not(shared_extents))]
    #[test]
    fn test_full_clones_counted_once() {
        let file = |name: &str, ino| Node {
            name: PathBuf::from(name).into_boxed_path(),
            size: 4096,
            children: vec![],
            inode_device: Some((ino, 1)),
            depth: 1,
            kind: NodeKind::File,
        };
        let dir = Node {
            name: PathBuf::from("dir").into_boxed_path(),
            size: 0,
            children: vec![
                file("original", 1),
                file("clone", 2),
                // Not a full clone of anything: no clone id recorded.
                file("other", 3),
            ],
            inode_device: Some((10, 1)),
            depth: 0,
            kind: NodeKind::Dir,
        };
        let shared =
            SharedMap::from_iter([((1, 1), NonZeroU64::new(1)), ((2, 1), NonZeroU64::new(1))]);

        let walkdata = create_walker(false);
        let cleaned = clean_inodes(
            dir,
            &mut FxHashSet::default(),
            &mut CountedShared::default(),
            &shared,
            &walkdata,
        )
        .unwrap();

        let sizes: Vec<u64> = cleaned.children.iter().map(|c| c.size).collect();
        assert_eq!(sizes, vec![4096, 0, 4096]);
        assert_eq!(cleaned.size, 4096 * 2);
    }

    #[cfg(shared_extents)]
    #[test]
    fn test_count_range() {
        let mut ranges = BTreeMap::new();
        assert_eq!(count_range(&mut ranges, 100, 200), 0);
        // Same range again: all of it was counted.
        assert_eq!(count_range(&mut ranges, 100, 200), 100);
        // Split differently from the first: still all counted.
        assert_eq!(count_range(&mut ranges, 100, 140), 40);
        assert_eq!(count_range(&mut ranges, 140, 200), 60);
        // Partial overlap at either end.
        assert_eq!(count_range(&mut ranges, 50, 120), 20);
        assert_eq!(count_range(&mut ranges, 180, 260), 20);
        // Disjoint, then a range spanning it and the gap before it.
        assert_eq!(count_range(&mut ranges, 300, 400), 0);
        assert_eq!(count_range(&mut ranges, 0, 500), 310);
        // Everything collapsed into one range.
        assert_eq!(ranges, BTreeMap::from([(0, 500)]));
    }

    #[cfg(shared_extents)]
    #[test]
    fn test_shared_extents_counted_once() {
        let file = |name: &str, ino| Node {
            name: PathBuf::from(name).into_boxed_path(),
            size: 4096 * 4,
            children: vec![],
            inode_device: Some((ino, 1)),
            depth: 1,
            kind: NodeKind::File,
        };
        let dir = Node {
            name: PathBuf::from("dir").into_boxed_path(),
            size: 0,
            children: vec![file("original", 1), file("clone", 2), file("partial", 3)],
            inode_device: Some((10, 1)),
            depth: 0,
            kind: NodeKind::Dir,
        };
        let shared = SharedMap::from_iter([
            ((1, 1), [(0, 4096 * 4)].into()),
            // Full clone of original, mapped as two extents.
            ((2, 1), [(0, 4096 * 2), (4096 * 2, 4096 * 4)].into()),
            // Clone with its last block rewritten elsewhere on disk.
            ((3, 1), [(0, 4096 * 3), (4096 * 100, 4096 * 101)].into()),
        ]);

        let walkdata = create_walker(false);
        let cleaned = clean_inodes(
            dir,
            &mut FxHashSet::default(),
            &mut CountedShared::default(),
            &shared,
            &walkdata,
        )
        .unwrap();

        let sizes: Vec<u64> = cleaned.children.iter().map(|c| c.size).collect();
        assert_eq!(sizes, vec![4096 * 4, 0, 4096]);
        assert_eq!(cleaned.size, 4096 * 5);
    }

    #[test]
    fn test_total_ordering_of_sort_by_inode() {
        use std::str::FromStr;

        let a = Node {
            name: PathBuf::from_str("a").unwrap().into_boxed_path(),
            size: 0,
            children: vec![],
            inode_device: Some((3, 66310)),
            depth: 0,
            kind: NodeKind::File,
        };

        let b = Node {
            name: PathBuf::from_str("b").unwrap().into_boxed_path(),
            size: 0,
            children: vec![],
            inode_device: None,
            depth: 0,
            kind: NodeKind::File,
        };

        let c = Node {
            name: PathBuf::from_str("c").unwrap().into_boxed_path(),
            size: 0,
            children: vec![],
            inode_device: Some((1, 66310)),
            depth: 0,
            kind: NodeKind::File,
        };

        assert_eq!(sort_by_inode(&a, &b), Ordering::Greater);
        assert_eq!(sort_by_inode(&a, &c), Ordering::Greater);
        assert_eq!(sort_by_inode(&c, &b), Ordering::Greater);

        assert_eq!(sort_by_inode(&b, &a), Ordering::Less);
        assert_eq!(sort_by_inode(&c, &a), Ordering::Less);
        assert_eq!(sort_by_inode(&b, &c), Ordering::Less);
    }

    #[cfg(test)]
    fn count_nodes(node: &Node) -> usize {
        let mut count = 0;
        let mut stack: Vec<&Node> = vec![node];
        while let Some(n) = stack.pop() {
            count += 1;
            stack.extend(n.children.iter());
        }
        count
    }

    #[cfg(test)]
    fn max_depth(node: &Node) -> usize {
        let mut max = node.depth as usize;
        let mut stack: Vec<&Node> = vec![node];
        while let Some(n) = stack.pop() {
            if n.depth as usize > max {
                max = n.depth as usize;
            }
            stack.extend(n.children.iter());
        }
        max
    }

    // Mac cannot handle long files names, with DEPTH levels the path becomes too long
    #[cfg_attr(target_os = "macos", ignore)]
    #[test]
    fn test_walk_deeply_nested_tree() {
        // Builds tmp/a/a/.../a (DEPTH levels) and walks it. Catches regressions
        // back to a recursive walker, which would risk stack overflow on deep
        // trees (the original motivation for the removed -S flag).
        const DEPTH: usize = 500;
        let tmp = tempfile::tempdir().unwrap();
        let mut path = tmp.path().to_path_buf();
        for _ in 0..DEPTH {
            path.push("a");
            std::fs::create_dir(&path).unwrap();
        }

        let walkdata = create_walker(true);
        let mut roots = HashSet::new();
        roots.insert(tmp.path().to_path_buf());

        let result = walk_it(roots, &walkdata);
        assert_eq!(result.len(), 1);
        assert_eq!(max_depth(&result[0]), DEPTH);
        // Root + DEPTH descendants, each holding exactly one child.
        assert_eq!(count_nodes(&result[0]), DEPTH + 1);
    }

    #[test]
    fn test_walk_wide_directory() {
        // Many sibling files in one directory exercise the per-directory
        // parallel iteration: every file pushes into the same parent's
        // `children` Mutex, and finalize_chain is the sole reader.
        use std::io::Write;
        const N: usize = 500;
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..N {
            let mut f = std::fs::File::create(tmp.path().join(format!("f{i}"))).unwrap();
            writeln!(f, "{i}").unwrap();
        }

        let walkdata = create_walker(true);
        let mut roots = HashSet::new();
        roots.insert(tmp.path().to_path_buf());

        let result = walk_it(roots, &walkdata);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].children.len(), N);
        assert_eq!(count_nodes(&result[0]), N + 1);
    }

    #[test]
    fn test_walk_missing_root_records_file_not_found() {
        // A root that is neither a dir nor a file hits the `else if
        // !pending.dir.is_file()` branch in walk_dir and should be recorded
        // under `file_not_found`.
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("does-not-exist");

        let walkdata = create_walker(true);
        let mut roots = HashSet::new();
        roots.insert(missing.clone());

        let _ = walk_it(roots, &walkdata);
        let errors = walkdata.errors.lock().unwrap();
        assert!(
            errors
                .file_not_found
                .contains(&missing.to_string_lossy().into_owned()),
            "expected file_not_found to contain {missing:?}, got {:?}",
            errors.file_not_found
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_walk_permission_denied_subdir_is_recorded() {
        // A subdirectory we can't read should land in `no_permissions` via
        // record_error's PermissionDenied arm. Skipped when running as root,
        // since chmod 000 doesn't deny root.
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let locked = tmp.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        // Probe: if we can still list it, we're effectively root (or the FS
        // ignores mode bits) and the test can't observe a PermissionDenied.
        if std::fs::read_dir(&locked).is_ok() {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }

        let walkdata = create_walker(true);
        let mut roots = HashSet::new();
        roots.insert(tmp.path().to_path_buf());

        let _ = walk_it(roots, &walkdata);

        // Restore permissions before tempdir's Drop tries to clean up.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        let errors = walkdata.errors.lock().unwrap();
        assert!(
            errors
                .no_permissions
                .contains(&locked.to_string_lossy().into_owned()),
            "expected no_permissions to contain {locked:?}, got {:?}",
            errors.no_permissions
        );
    }

    #[test]
    fn test_walk_top_k_folding_matches_unbounded_aggregate() {
        use crate::filter::{AggregateData, get_biggest};
        use std::io::Write;

        let tmp = tempfile::tempdir().unwrap();
        // Create 120 files (triggers the parallel wide-directory fold/reduce path)
        // with duplicate sizes to exercise lexicographic tie-breaking.
        for i in 0..120usize {
            let mut f = std::fs::File::create(tmp.path().join(format!("file_{i:03}"))).unwrap();
            let payload = vec![b'x'; (i % 17) * 512 + 100];
            f.write_all(&payload).unwrap();
        }
        let sub = tmp.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        for i in 0..80usize {
            let mut f = std::fs::File::create(sub.join(format!("s_{i:03}"))).unwrap();
            let payload = vec![b'y'; (i % 7) * 256 + 50];
            f.write_all(&payload).unwrap();
        }

        let mut full_walk = create_walker(true);
        full_walk.has_any_filter = false;
        full_walk.filter_modified_time = None;
        full_walk.filter_accessed_time = None;
        full_walk.filter_changed_time = None;

        let mut folded_walk = create_walker(true);
        folded_walk.has_any_filter = false;
        folded_walk.filter_modified_time = None;
        folded_walk.filter_accessed_time = None;
        folded_walk.filter_changed_time = None;
        folded_walk.max_file_children_per_dir = Some(10);

        let mut roots1 = HashSet::new();
        roots1.insert(tmp.path().to_path_buf());
        let mut roots2 = HashSet::new();
        roots2.insert(tmp.path().to_path_buf());

        let full_nodes = walk_it(roots1, &full_walk);
        let folded_nodes = walk_it(roots2, &folded_walk);

        assert_eq!(full_nodes[0].size, folded_nodes[0].size);
        assert!(count_nodes(&folded_nodes[0]) < count_nodes(&full_nodes[0]));

        let make_agg = || AggregateData {
            min_size: None,
            only_dir: false,
            only_file: false,
            number_of_lines: 10,
            depth: usize::MAX,
            using_a_filter: false,
            short_paths: true,
        };
        let full_tree = get_biggest(full_nodes, make_agg(), &None, HashSet::new());
        let folded_tree = get_biggest(folded_nodes, make_agg(), &None, HashSet::new());
        assert_eq!(full_tree, folded_tree);
    }

    #[cfg(unix)]
    #[test]
    fn test_walk_top_k_folding_preserves_hardlink_dedup() {
        use std::io::Write;

        let tmp = tempfile::tempdir().unwrap();
        let d1 = tmp.path().join("d1");
        let d2 = tmp.path().join("d2");
        std::fs::create_dir(&d1).unwrap();
        std::fs::create_dir(&d2).unwrap();

        let orig = d1.join("shared.bin");
        {
            let mut f = std::fs::File::create(&orig).unwrap();
            f.write_all(&vec![b'a'; 16 * 1024]).unwrap();
        }
        std::fs::hard_link(&orig, d2.join("shared_link.bin")).unwrap();

        // Add smaller and larger regular files in both directories so folding
        // is actively evicting regular files while keeping hardlinked entries.
        for i in 0..20usize {
            let mut f1 = std::fs::File::create(d1.join(format!("reg_{i:02}"))).unwrap();
            f1.write_all(&vec![b'b'; (i + 1) * 4096]).unwrap();
            let mut f2 = std::fs::File::create(d2.join(format!("reg_{i:02}"))).unwrap();
            f2.write_all(&vec![b'c'; (i + 1) * 4096]).unwrap();
        }

        let make_walk = |limit: Option<usize>| {
            let mut w = create_walker(false);
            w.has_any_filter = false;
            w.filter_modified_time = None;
            w.filter_accessed_time = None;
            w.filter_changed_time = None;
            w.max_file_children_per_dir = limit;
            w
        };

        let mut r1 = HashSet::new();
        r1.insert(tmp.path().to_path_buf());
        let mut r2 = HashSet::new();
        r2.insert(tmp.path().to_path_buf());

        let full_nodes = walk_it(r1, &make_walk(None));
        let folded_nodes = walk_it(r2, &make_walk(Some(3)));

        assert_eq!(full_nodes[0].size, folded_nodes[0].size);
    }
}

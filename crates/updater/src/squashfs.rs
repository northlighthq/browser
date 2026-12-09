//! A reader for the squashfs 4.0 image inside an AppImage, written for one purpose:
//! listing and reading the files the root-owned installer puts in place
//! (`docs/adr/0056-distribution-and-updates.md`).
//!
//! The installer only parses an image whose SHA-256 a signed release manifest names,
//! but the reader still treats every byte as hostile: it runs as root. So it reads far
//! less than the format allows and refuses the rest. Only gzip (zlib) compression, the
//! one decoder already in the build, and uncompressed blocks are read. Only directories
//! and regular files exist: symlinks, devices, FIFOs and sockets refuse the image, as
//! do extended attributes, a name that is empty, `.`, `..` or holds a `/` or a NUL, the
//! same name twice in a directory, and an inode reached twice (a hard link or a loop).
//! Every offset is checked against the image's own length before it is read, every
//! decompressed block against the size the format promises, and the number of entries,
//! the depth, each file's size and the total are bounded ([`Limits`]). Permission bits
//! other than the setuid, setgid and sticky bits (which refuse the image) and owners are
//! ignored: the installer applies a fixed list of its own.
//!
//! Layout reference: the squashfs format as written by squashfs-tools 4.x
//! (`squashfs_fs.h`); all integers are little-endian.

// This module reads hostile input, and a panic ends the whole process (the release
// profile aborts on panic): indexing and slicing that can panic are refused here.
#![deny(clippy::indexing_slicing, clippy::string_slice)]

use std::collections::HashSet;
use std::fmt;
use std::io::Write;

/// Why an image is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the file system image is refused: {}", self.0)
    }
}

impl std::error::Error for Refusal {}

fn refuse<T>(why: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(why.into()))
}

/// Positioned reads of the bytes that hold the image.
pub trait Source {
    /// Fills `buf` from `offset`; fails if the source ends before.
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()>;
    /// The source's length in bytes.
    fn len(&self) -> u64;
    /// Whether the source holds no bytes.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Source for [u8] {
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
        let start = usize::try_from(offset).map_err(|_| std::io::ErrorKind::UnexpectedEof)?;
        let end = start
            .checked_add(buf.len())
            .filter(|&end| end <= <[u8]>::len(self))
            .ok_or(std::io::ErrorKind::UnexpectedEof)?;
        buf.copy_from_slice(
            self.get(start..end)
                .ok_or(std::io::ErrorKind::UnexpectedEof)?,
        );
        Ok(())
    }

    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }
}

/// A file read with `pread`, its length taken once when it is wrapped.
pub struct FileSource {
    file: std::fs::File,
    len: u64,
}

impl FileSource {
    /// Wraps `file`, whose length must not change while it is read (the installer only
    /// reads its own copy, in a directory only root can write).
    pub fn new(file: std::fs::File) -> std::io::Result<FileSource> {
        let len = file.metadata()?.len();
        Ok(FileSource { file, len })
    }
}

impl Source for FileSource {
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
        use std::os::unix::fs::FileExt;
        self.file.read_exact_at(buf, offset)
    }

    fn len(&self) -> u64 {
        self.len
    }
}

/// Bounds on what an image may hold.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Files and directories, the root excluded.
    pub entries: usize,
    /// Directories below the root on the way to an entry.
    pub depth: usize,
    /// One file's size in bytes.
    pub file: u64,
    /// All files' sizes together.
    pub total: u64,
}

/// The limits of an AppImage of the browser: its tree holds about 80 files, the
/// largest `libcef.so` at about 540 MB.
pub const LIMITS: Limits = Limits {
    entries: 4096,
    depth: 16,
    file: 1 << 30,
    total: 2 << 30,
};

/// The squashfs magic, "hsqs".
const MAGIC: u32 = 0x7371_7368;
const SUPERBLOCK_LEN: usize = 96;
/// Largest metadata block, uncompressed and on disk.
const METADATA_SIZE: usize = 8192;
/// An absent table's start.
const ABSENT: u64 = u64::MAX;
/// An inode's absent extended attribute index or fragment.
const NONE32: u32 = u32::MAX;
/// The block size word's flag for a block stored uncompressed.
const BLOCK_UNCOMPRESSED: u32 = 1 << 24;
/// Most entries one directory header may introduce (squashfs-tools writes at most 256).
const HEADER_ENTRIES: u32 = 256;
/// Compressor id of gzip (zlib streams).
const GZIP: u16 = 1;

/// Superblock flags this reader knows; any other bit refuses the image.
const KNOWN_FLAGS: u16 = 0x0fff;
/// The flag saying compressor options follow the superblock.
const COMPRESSOR_OPTIONS: u16 = 0x0400;

#[derive(Debug, Clone, Copy)]
struct Superblock {
    block_size: u32,
    fragment_count: u32,
    compression: u16,
    root: u64,
    bytes_used: u64,
    inode_table: u64,
    directory_table: u64,
    fragment_table: u64,
    xattr_table: u64,
}

/// Where a regular file's bytes are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileData {
    pub size: u64,
    blocks_start: u64,
    /// The size word of each full or final block.
    blocks: Vec<u32>,
    /// The fragment holding the file's tail and the tail's offset in it.
    fragment: Option<(u32, u32)>,
}

/// One entry of the image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Directory,
    File(FileData),
}

/// An entry and its path below the root, one name per component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: Vec<String>,
    pub node: Node,
}

impl Entry {
    /// The path joined with `/`.
    pub fn path_string(&self) -> String {
        self.path.join("/")
    }
}

/// An opened image.
pub struct Image<'a, S: Source + ?Sized> {
    source: &'a S,
    /// Where the image starts in the source (after the AppImage runtime).
    base: u64,
    sb: Superblock,
}

/// The `N` bytes at `at`; refused if `bytes` ends before them.
fn bytes_at<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], Refusal> {
    bytes
        .get(at..)
        .and_then(<[u8]>::first_chunk::<N>)
        .copied()
        .ok_or_else(|| Refusal("a field lies past the end of its structure".to_string()))
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16, Refusal> {
    bytes_at(bytes, at).map(u16::from_le_bytes)
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, Refusal> {
    bytes_at(bytes, at).map(u32::from_le_bytes)
}

fn u64_at(bytes: &[u8], at: usize) -> Result<u64, Refusal> {
    bytes_at(bytes, at).map(u64::from_le_bytes)
}

/// Inflates a zlib stream that must come out at most `max` bytes long.
fn inflate(input: &[u8], max: usize) -> Result<Vec<u8>, Refusal> {
    miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(input, max)
        .or_else(|_| refuse("a compressed block does not inflate within its size"))
}

impl<'a, S: Source + ?Sized> Image<'a, S> {
    /// Opens the image that starts at `base` in `source`, checking its superblock.
    pub fn open(source: &'a S, base: u64) -> Result<Image<'a, S>, Refusal> {
        let mut raw = [0u8; SUPERBLOCK_LEN];
        if base
            .checked_add(SUPERBLOCK_LEN as u64)
            .is_none_or(|end| end > source.len())
        {
            return refuse("the file ends before the superblock");
        }
        source
            .read_exact_at(&mut raw, base)
            .or_else(|e| refuse(format!("cannot read the superblock: {e}")))?;
        if u32_at(&raw, 0)? != MAGIC {
            return refuse("it is not a squashfs image");
        }
        let (major, minor) = (u16_at(&raw, 28)?, u16_at(&raw, 30)?);
        if (major, minor) != (4, 0) {
            return refuse(format!("it is squashfs {major}.{minor}, not 4.0"));
        }
        let block_size = u32_at(&raw, 12)?;
        let block_log = u16_at(&raw, 22)?;
        if !(12..=20).contains(&block_log) || block_size != 1 << block_log {
            return refuse(format!(
                "its block size {block_size} is not a power of two from 4 KiB to 1 MiB \
                 matching its logarithm {block_log}"
            ));
        }
        let flags = u16_at(&raw, 24)?;
        if flags & !KNOWN_FLAGS != 0 {
            return refuse(format!("it has unknown flags {flags:#06x}"));
        }
        let compression = u16_at(&raw, 20)?;
        if compression != GZIP {
            return refuse(format!(
                "it is compressed with method {compression}; only gzip is read"
            ));
        }
        let sb = Superblock {
            block_size,
            fragment_count: u32_at(&raw, 16)?,
            compression,
            root: u64_at(&raw, 32)?,
            bytes_used: u64_at(&raw, 40)?,
            inode_table: u64_at(&raw, 64)?,
            directory_table: u64_at(&raw, 72)?,
            fragment_table: u64_at(&raw, 80)?,
            xattr_table: u64_at(&raw, 56)?,
        };
        if base
            .checked_add(sb.bytes_used)
            .is_none_or(|end| end > source.len())
            || sb.bytes_used < SUPERBLOCK_LEN as u64
        {
            return refuse(format!(
                "it says it is {} bytes long, more than the file holds",
                sb.bytes_used
            ));
        }
        if sb.xattr_table != ABSENT {
            return refuse("it has extended attributes");
        }
        let first_table = if flags & COMPRESSOR_OPTIONS != 0 {
            // Two-byte header and the options' metadata block, at most a block long.
            SUPERBLOCK_LEN as u64 + 2
        } else {
            SUPERBLOCK_LEN as u64
        };
        if sb.inode_table < first_table
            || sb.directory_table <= sb.inode_table
            || sb.directory_table >= sb.bytes_used
        {
            return refuse("its inode and directory tables are out of place");
        }
        if sb.fragment_count > 0
            && (sb.fragment_table == ABSENT || sb.fragment_table >= sb.bytes_used)
        {
            return refuse("its fragment table is out of place");
        }
        if sb.fragment_count > 1 << 20 {
            return refuse(format!("it has {} fragments", sb.fragment_count));
        }
        Ok(Image { source, base, sb })
    }

    /// Reads `len` bytes at `offset` from the image's start, which must lie inside the
    /// image.
    fn read(&self, offset: u64, len: usize) -> Result<Vec<u8>, Refusal> {
        if offset
            .checked_add(len as u64)
            .is_none_or(|end| end > self.sb.bytes_used)
        {
            return refuse(format!(
                "it points at {len} bytes at {offset}, past its end"
            ));
        }
        let mut buf = vec![0u8; len];
        self.source
            .read_exact_at(&mut buf, self.base + offset)
            .or_else(|e| refuse(format!("cannot read {len} bytes at {offset}: {e}")))?;
        Ok(buf)
    }

    /// Reads the metadata block at `offset` (before `end`): its data and where the next
    /// one starts.
    fn metadata_block(&self, offset: u64, end: u64) -> Result<(Vec<u8>, u64), Refusal> {
        if offset.checked_add(2).is_none_or(|e| e > end) {
            return refuse("a metadata block lies outside its table");
        }
        let header = self.read(offset, 2)?;
        let header = u16_at(&header, 0)?;
        let size = usize::from(header & 0x7fff);
        let compressed = header & 0x8000 == 0;
        if size == 0 || size > METADATA_SIZE {
            return refuse(format!("a metadata block is {size} bytes"));
        }
        let next = offset + 2 + size as u64;
        if next > end {
            return refuse("a metadata block runs past its table");
        }
        let stored = self.read(offset + 2, size)?;
        let data = if compressed {
            inflate(&stored, METADATA_SIZE)?
        } else {
            stored
        };
        if data.is_empty() {
            return refuse("a metadata block is empty");
        }
        Ok((data, next))
    }

    /// A reader of the metadata at `block` (relative to `table`), `inner` bytes into
    /// that block once uncompressed.
    fn metadata(
        &self,
        table: u64,
        end: u64,
        block: u64,
        inner: u16,
    ) -> Result<Meta<'_, 'a, S>, Refusal> {
        let start = table
            .checked_add(block)
            .filter(|&start| start < end)
            .ok_or_else(|| Refusal("a reference points outside its table".to_string()))?;
        let (data, next) = self.metadata_block(start, end)?;
        if usize::from(inner) > data.len() {
            return refuse("a reference points past its metadata block");
        }
        Ok(Meta {
            image: self,
            end,
            data,
            pos: usize::from(inner),
            next,
        })
    }

    /// A reader of the inode table at the inode reference `reference`.
    fn inode_reader(&self, reference: u64) -> Result<Meta<'_, 'a, S>, Refusal> {
        if reference >> 48 != 0 {
            return refuse("an inode reference is out of range");
        }
        self.metadata(
            self.sb.inode_table,
            self.sb.directory_table,
            reference >> 16,
            (reference & 0xffff) as u16,
        )
    }

    /// Reads the inode at `reference`.
    fn inode(&self, reference: u64) -> Result<Inode, Refusal> {
        let mut meta = self.inode_reader(reference)?;
        let header = meta.take(16)?;
        let kind = u16_at(&header, 0)?;
        let mode = u16_at(&header, 2)?;
        let number = u32_at(&header, 12)?;
        if mode & 0o7000 != 0 {
            return refuse(format!(
                "inode {number} has the setuid, setgid or sticky bit ({mode:o})"
            ));
        }
        match kind {
            1 => {
                let body = meta.take(16)?;
                Ok(Inode {
                    number,
                    kind: InodeKind::Directory {
                        block: u64::from(u32_at(&body, 0)?),
                        size: u32::from(u16_at(&body, 8)?),
                        offset: u16_at(&body, 10)?,
                    },
                })
            }
            8 => {
                let body = meta.take(24)?;
                if u32_at(&body, 20)? != NONE32 {
                    return refuse(format!("inode {number} has extended attributes"));
                }
                Ok(Inode {
                    number,
                    kind: InodeKind::Directory {
                        block: u64::from(u32_at(&body, 8)?),
                        size: u32_at(&body, 4)?,
                        offset: u16_at(&body, 18)?,
                    },
                })
            }
            2 => {
                let body = meta.take(16)?;
                let data = self.file_data(
                    number,
                    u64::from(u32_at(&body, 0)?),
                    u64::from(u32_at(&body, 12)?),
                    u32_at(&body, 4)?,
                    u32_at(&body, 8)?,
                    &mut meta,
                )?;
                Ok(Inode {
                    number,
                    kind: InodeKind::File(data),
                })
            }
            9 => {
                // Bytes 16..24 count the bytes of zero blocks squashfs-tools did not
                // store (size word 0), which `read_file` writes as zeros.
                let body = meta.take(40)?;
                if u32_at(&body, 24)? != 1 {
                    return refuse(format!("inode {number} has hard links"));
                }
                if u32_at(&body, 36)? != NONE32 {
                    return refuse(format!("inode {number} has extended attributes"));
                }
                let data = self.file_data(
                    number,
                    u64_at(&body, 0)?,
                    u64_at(&body, 8)?,
                    u32_at(&body, 28)?,
                    u32_at(&body, 32)?,
                    &mut meta,
                )?;
                Ok(Inode {
                    number,
                    kind: InodeKind::File(data),
                })
            }
            3 | 10 => refuse(format!("inode {number} is a symbolic link")),
            4 | 5 | 11 | 12 => refuse(format!("inode {number} is a device")),
            6 | 13 => refuse(format!("inode {number} is a FIFO")),
            7 | 14 => refuse(format!("inode {number} is a socket")),
            other => refuse(format!("inode {number} has the unknown type {other}")),
        }
    }

    /// A regular file's blocks, read from `meta` after its inode's fixed part.
    fn file_data(
        &self,
        number: u32,
        blocks_start: u64,
        size: u64,
        fragment: u32,
        fragment_offset: u32,
        meta: &mut Meta<'_, 'a, S>,
    ) -> Result<FileData, Refusal> {
        if size > LIMITS.file {
            return refuse(format!("inode {number} is {size} bytes, too large"));
        }
        let block_size = u64::from(self.sb.block_size);
        let has_fragment = fragment != NONE32;
        let count = if has_fragment {
            if size.is_multiple_of(block_size) {
                return refuse(format!(
                    "inode {number} has a fragment but no tail to put in it"
                ));
            }
            if fragment >= self.sb.fragment_count {
                return refuse(format!(
                    "inode {number} names a fragment that does not exist"
                ));
            }
            size / block_size
        } else {
            size.div_ceil(block_size)
        };
        if blocks_start >= self.sb.bytes_used && count > 0 {
            return refuse(format!("inode {number}'s data lies past the image"));
        }
        // `size` is at most 1 GiB and the block size at least 4 KiB, so at most 262 144
        // words are read here.
        let words = meta.take(count as usize * 4)?;
        let blocks = words
            .as_chunks::<4>()
            .0
            .iter()
            .map(|w| u32::from_le_bytes(*w))
            .collect();
        Ok(FileData {
            size,
            blocks_start,
            blocks,
            fragment: has_fragment.then_some((fragment, fragment_offset)),
        })
    }

    /// Lists a directory: each entry's name, inode reference, inode number and type.
    fn list(&self, block: u64, size: u32, offset: u16) -> Result<Vec<DirEntry>, Refusal> {
        // The stored size counts three bytes more than the listing (squashfs-tools
        // accounts for "." and "..").
        let Some(mut left) = size.checked_sub(3).map(|n| n as usize) else {
            return refuse("a directory's size is below 3");
        };
        let mut entries = Vec::new();
        if left == 0 {
            return Ok(entries);
        }
        let mut meta = self.metadata(self.sb.directory_table, self.sb.bytes_used, block, offset)?;
        while left > 0 {
            if left < 12 {
                return refuse("a directory listing ends inside a header");
            }
            let header = meta.take(12)?;
            left -= 12;
            let count = u32_at(&header, 0)? + 1;
            let start = u32_at(&header, 4)?;
            let base_number = u32_at(&header, 8)?;
            if count > HEADER_ENTRIES {
                return refuse(format!("a directory header introduces {count} entries"));
            }
            for _ in 0..count {
                if left < 8 {
                    return refuse("a directory listing ends inside an entry");
                }
                let fixed = meta.take(8)?;
                let name_len = usize::from(u16_at(&fixed, 6)?) + 1;
                left -= 8;
                if left < name_len {
                    return refuse("a directory listing ends inside a name");
                }
                let name = meta.take(name_len)?;
                left -= name_len;
                let delta = i32::from(u16_at(&fixed, 2)? as i16);
                let number = base_number.checked_add_signed(delta).ok_or_else(|| {
                    Refusal("a directory entry's inode number is out of range".to_string())
                })?;
                entries.push(DirEntry {
                    name,
                    reference: (u64::from(start) << 16) | u64::from(u16_at(&fixed, 0)?),
                    number,
                    kind: u16_at(&fixed, 4)?,
                });
            }
        }
        Ok(entries)
    }

    /// Every entry below the root, parents before children, checked against `limits`.
    pub fn entries(&self, limits: &Limits) -> Result<Vec<Entry>, Refusal> {
        let root = self.inode(self.sb.root)?;
        let InodeKind::Directory {
            block,
            size,
            offset,
        } = root.kind
        else {
            return refuse("its root is not a directory");
        };
        let mut seen: HashSet<u32> = HashSet::from([root.number]);
        let mut out: Vec<Entry> = Vec::new();
        let mut total: u64 = 0;
        // Directories still to list: their path and listing.
        let mut pending: Vec<(Vec<String>, u64, u32, u16)> =
            vec![(Vec::new(), block, size, offset)];
        while let Some((path, block, size, offset)) = pending.pop() {
            let listing = self.list(block, size, offset)?;
            let mut names: HashSet<String> = HashSet::new();
            for item in listing {
                let name = check_name(&item.name)?;
                if !names.insert(name.clone()) {
                    return refuse(format!(
                        "{} holds {} twice",
                        display_dir(&path),
                        crate::quoted(&name)
                    ));
                }
                if !seen.insert(item.number) {
                    return refuse(format!(
                        "{}/{} reaches an inode seen before (a hard link or a loop)",
                        display_dir(&path),
                        crate::quoted(&name)
                    ));
                }
                let inode = self.inode(item.reference)?;
                if inode.number != item.number {
                    return refuse(format!(
                        "{}/{}: the directory and the inode disagree on its number",
                        display_dir(&path),
                        crate::quoted(&name)
                    ));
                }
                let mut child = path.clone();
                child.push(name);
                if out.len() >= limits.entries {
                    return refuse(format!("it holds more than {} entries", limits.entries));
                }
                match inode.kind {
                    InodeKind::Directory {
                        block,
                        size,
                        offset,
                    } => {
                        if item.kind != 1 {
                            return refuse("a directory entry's type disagrees with its inode");
                        }
                        if child.len() > limits.depth {
                            return refuse(format!(
                                "it nests directories more than {} deep",
                                limits.depth
                            ));
                        }
                        pending.push((child.clone(), block, size, offset));
                        out.push(Entry {
                            path: child,
                            node: Node::Directory,
                        });
                    }
                    InodeKind::File(data) => {
                        if item.kind != 2 {
                            return refuse("a directory entry's type disagrees with its inode");
                        }
                        if data.size > limits.file {
                            return refuse(format!(
                                "{} is {} bytes, more than {}",
                                child.join("/"),
                                data.size,
                                limits.file
                            ));
                        }
                        total = total.saturating_add(data.size);
                        if total > limits.total {
                            return refuse(format!(
                                "its files hold more than {} bytes",
                                limits.total
                            ));
                        }
                        out.push(Entry {
                            path: child,
                            node: Node::File(data),
                        });
                    }
                }
            }
        }
        Ok(out)
    }

    /// The fragment entry `index`: where its block is and its size word.
    fn fragment(&self, index: u32) -> Result<(u64, u32), Refusal> {
        if index >= self.sb.fragment_count {
            return refuse("a file names a fragment that does not exist");
        }
        let pointer_at = self.sb.fragment_table + u64::from(index / 512) * 8;
        let pointer = u64_at(&self.read(pointer_at, 8)?, 0)?;
        if pointer >= self.sb.fragment_table {
            return refuse("a fragment table block lies after the table's index");
        }
        let inner = (index % 512) * 16;
        let mut meta = self.metadata(0, self.sb.fragment_table, pointer, 0)?;
        meta.skip(inner as usize)?;
        let entry = meta.take(16)?;
        Ok((u64_at(&entry, 0)?, u32_at(&entry, 8)?))
    }

    /// Reads a data block stored at `offset` with size word `word`, which must inflate
    /// to exactly `expected` bytes.
    fn block(&self, offset: u64, word: u32, expected: usize) -> Result<Vec<u8>, Refusal> {
        let stored = (word & !BLOCK_UNCOMPRESSED) as usize;
        if word & !(BLOCK_UNCOMPRESSED | 0x00ff_ffff) != 0 || stored > self.sb.block_size as usize {
            return refuse(format!(
                "a data block's size word {word:#x} is out of range"
            ));
        }
        let bytes = self.read(offset, stored)?;
        let data = if word & BLOCK_UNCOMPRESSED != 0 {
            bytes
        } else {
            debug_assert_eq!(self.sb.compression, GZIP);
            inflate(&bytes, expected)?
        };
        if data.len() != expected {
            return refuse(format!(
                "a data block holds {} bytes, not {expected}",
                data.len()
            ));
        }
        Ok(data)
    }

    /// Writes a file's contents to `out`, checking every block against the sizes its
    /// inode gives.
    pub fn read_file(&self, data: &FileData, out: &mut dyn Write) -> Result<(), Refusal> {
        let block_size = u64::from(self.sb.block_size);
        let mut offset = data.blocks_start;
        let mut left = data.size;
        let write = |out: &mut dyn Write, bytes: &[u8]| {
            out.write_all(bytes)
                .or_else(|e| refuse(format!("cannot write a file out: {e}")))
        };
        for &word in &data.blocks {
            let expected = left.min(block_size) as usize;
            if word == 0 {
                // A block of zeros that squashfs-tools did not store.
                write(out, &vec![0u8; expected])?;
            } else {
                let block = self.block(offset, word, expected)?;
                write(out, &block)?;
                offset += u64::from(word & !BLOCK_UNCOMPRESSED);
            }
            left -= expected as u64;
        }
        if let Some((index, tail_offset)) = data.fragment {
            let (start, word) = self.fragment(index)?;
            let stored = (word & !BLOCK_UNCOMPRESSED) as usize;
            let fragment = if word & BLOCK_UNCOMPRESSED != 0 {
                if stored > self.sb.block_size as usize {
                    return refuse("a fragment is larger than a block");
                }
                self.read(start, stored)?
            } else {
                if stored > self.sb.block_size as usize {
                    return refuse("a fragment is larger than a block");
                }
                inflate(&self.read(start, stored)?, self.sb.block_size as usize)?
            };
            let from = tail_offset as usize;
            let to = from
                .checked_add(left as usize)
                .filter(|&to| to <= fragment.len())
                .ok_or_else(|| Refusal("a file's tail lies outside its fragment".to_string()))?;
            let tail = fragment
                .get(from..to)
                .ok_or_else(|| Refusal("a file's tail lies outside its fragment".to_string()))?;
            write(out, tail)?;
            left = 0;
        }
        if left != 0 {
            return refuse("a file's blocks hold less than its size");
        }
        Ok(())
    }
}

/// Sequential reads through metadata blocks.
struct Meta<'i, 'a, S: Source + ?Sized> {
    image: &'i Image<'a, S>,
    end: u64,
    data: Vec<u8>,
    pos: usize,
    next: u64,
}

impl<S: Source + ?Sized> Meta<'_, '_, S> {
    fn take(&mut self, mut len: usize) -> Result<Vec<u8>, Refusal> {
        let mut out = Vec::with_capacity(len.min(1 << 20));
        while len > 0 {
            if self.pos == self.data.len() {
                let (data, next) = self.image.metadata_block(self.next, self.end)?;
                self.data = data;
                self.pos = 0;
                self.next = next;
            }
            let n = len.min(self.data.len() - self.pos);
            let chunk = self
                .data
                .get(self.pos..self.pos + n)
                .ok_or_else(|| Refusal("a metadata read ran past its block".to_string()))?;
            out.extend_from_slice(chunk);
            self.pos += n;
            len -= n;
        }
        Ok(out)
    }

    fn skip(&mut self, len: usize) -> Result<(), Refusal> {
        self.take(len).map(drop)
    }
}

#[derive(Debug)]
struct Inode {
    number: u32,
    kind: InodeKind,
}

#[derive(Debug)]
enum InodeKind {
    Directory { block: u64, size: u32, offset: u16 },
    File(FileData),
}

struct DirEntry {
    name: Vec<u8>,
    reference: u64,
    number: u32,
    kind: u16,
}

/// Checks an entry's name: 1 to 255 bytes of ASCII letters, digits and `._+-@`, not `.`
/// or `..`. Stricter than squashfs: the tree holds no other names.
fn check_name(name: &[u8]) -> Result<String, Refusal> {
    let fine = !name.is_empty()
        && name.len() <= 255
        && name != b"."
        && name != b".."
        && name
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-' | b'@'));
    if !fine {
        return refuse(format!(
            "it holds the name {}, which is not 1 to 255 ASCII letters, digits and ._+-@ \
             (nor . or ..)",
            crate::quoted(&String::from_utf8_lossy(name))
        ));
    }
    // Only ASCII bytes passed the check above.
    Ok(String::from_utf8_lossy(name).into_owned())
}

fn display_dir(path: &[String]) -> String {
    if path.is_empty() {
        "the root".to_string()
    } else {
        path.join("/")
    }
}

#[cfg(test)]
pub(crate) mod tests;

use super::*;

// ------------------------------------------------------------------ fixtures

/// Made by squashfs-tools 4.7.5 from a directory written by hand:
/// `mksquashfs src small.squashfs -comp gzip -b 4096 -all-root -noappend -no-xattrs
/// -mkfs-time 0 -all-time 0`. Its contents are listed in `the_real_image_reads_back`.
const SMALL: &[u8] = include_bytes!("small.squashfs");
/// The same tool's image of `a.txt` and `b`, a symbolic link to it.
const SYMLINK: &[u8] = include_bytes!("symlink.squashfs");
/// The same tool's image of `a.txt` and `b.txt`, a hard link to it.
const HARDLINK: &[u8] = include_bytes!("hardlink.squashfs");

fn read_all(image: &Image<'_, [u8]>) -> Vec<(String, Option<Vec<u8>>)> {
    image
        .entries(&LIMITS)
        .unwrap()
        .into_iter()
        .map(|e| {
            let data = match &e.node {
                Node::Directory => None,
                Node::File(data) => {
                    let mut out = Vec::new();
                    image.read_file(data, &mut out).unwrap();
                    Some(out)
                }
            };
            (e.path_string(), data)
        })
        .collect()
}

fn sorted(mut v: Vec<(String, Option<Vec<u8>>)>) -> Vec<(String, Option<Vec<u8>>)> {
    v.sort();
    v
}

#[test]
fn the_real_image_reads_back() {
    let image = Image::open(SMALL, 0).unwrap();
    let big: Vec<u8> = (0..10_000u32).map(|i| ((i * 7 + 3) % 251) as u8).collect();
    let mut zeros = vec![0u8; 8192];
    zeros.extend_from_slice(b"tail");
    let want = vec![
        ("big.bin".to_string(), Some(big)),
        ("dir".to_string(), None),
        ("dir/sub".to_string(), None),
        ("dir/sub/deep.txt".to_string(), Some(b"deep\n".to_vec())),
        ("dir/two.txt".to_string(), Some(b"two\n".to_vec())),
        ("empty".to_string(), None),
        ("empty.txt".to_string(), Some(Vec::new())),
        ("small.txt".to_string(), Some(b"hello\n".to_vec())),
        ("zeros.bin".to_string(), Some(zeros)),
    ];
    assert_eq!(sorted(read_all(&image)), want);
}

#[test]
fn parents_come_before_their_children() {
    let image = Image::open(SMALL, 0).unwrap();
    let entries = image.entries(&LIMITS).unwrap();
    for (i, e) in entries.iter().enumerate() {
        if e.path.len() > 1 {
            let parent = &e.path[..e.path.len() - 1];
            assert!(
                entries[..i].iter().any(|p| p.path == parent),
                "{} before its parent",
                e.path_string()
            );
        }
    }
}

#[test]
fn an_image_after_an_offset_is_read_there() {
    let mut file = b"\x7fELF runtime".repeat(100);
    let base = file.len() as u64;
    file.extend_from_slice(SMALL);
    // Bytes after the image (an embedded manifest) are never read.
    file.extend_from_slice(&[0xff; 300]);
    let image = Image::open(file.as_slice(), base).unwrap();
    assert_eq!(read_all(&image).len(), 9);
    assert!(Image::open(file.as_slice(), 0).is_err());
}

#[test]
fn real_symlinks_and_hard_links_are_refused() {
    let err = Image::open(SYMLINK, 0)
        .unwrap()
        .entries(&LIMITS)
        .unwrap_err();
    assert!(err.0.contains("symbolic link"), "{err}");
    let err = Image::open(HARDLINK, 0)
        .unwrap()
        .entries(&LIMITS)
        .unwrap_err();
    // squashfs-tools writes the linked file's inode once, with a link count of 2.
    assert!(err.0.contains("hard link"), "{err}");
}

/// Every truncation and every single-byte change of the real image is either read or
/// refused, never a panic, a hang or a huge allocation.
#[test]
fn every_truncation_and_byte_flip_is_handled() {
    for len in 0..SMALL.len() {
        if let Ok(image) = Image::open(&SMALL[..len], 0)
            && let Ok(entries) = image.entries(&LIMITS)
        {
            for e in entries {
                if let Node::File(data) = &e.node {
                    let _ = image.read_file(data, &mut std::io::sink());
                }
            }
        }
    }
    for at in 0..SMALL.len() {
        for flip in [0x01u8, 0x80, 0xff] {
            let mut bytes = SMALL.to_vec();
            bytes[at] ^= flip;
            if let Ok(image) = Image::open(bytes.as_slice(), 0)
                && let Ok(entries) = image.entries(&LIMITS)
            {
                for e in entries {
                    if let Node::File(data) = &e.node {
                        let _ = image.read_file(data, &mut std::io::sink());
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ a writer

/// A child of a directory being written: its inode number and reference, and the type
/// its directory entry gives.
#[derive(Clone, Copy)]
pub(crate) struct Child {
    number: u32,
    reference: u64,
    kind: u16,
}

/// Writes squashfs 4.0 images by hand, with uncompressed metadata (so inode
/// references are known while writing) and plain or zlib-compressed data, including
/// what squashfs-tools never writes.
pub(crate) struct Writer {
    block_size: u32,
    /// Everything after the superblock up to the inode table: data blocks.
    data: Vec<u8>,
    inodes: Vec<u8>,
    dirs: Vec<u8>,
    fragments: Vec<(u64, u32)>,
    next_number: u32,
    pub(crate) compression: u16,
    pub(crate) xattr_table: u64,
}

const METADATA_DISK: u64 = METADATA_SIZE as u64 + 2;

impl Writer {
    pub(crate) fn new() -> Writer {
        Writer {
            block_size: 4096,
            data: Vec::new(),
            inodes: Vec::new(),
            dirs: Vec::new(),
            fragments: Vec::new(),
            next_number: 1,
            compression: GZIP,
            xattr_table: ABSENT,
        }
    }

    fn number(&mut self) -> u32 {
        let n = self.next_number;
        self.next_number += 1;
        n
    }

    /// The reference of the next inode written.
    fn next_reference(&self) -> u64 {
        let logical = self.inodes.len() as u64;
        ((logical / METADATA_SIZE as u64 * METADATA_DISK) << 16) | (logical % METADATA_SIZE as u64)
    }

    fn header(kind: u16, mode: u16, number: u32) -> Vec<u8> {
        let mut h = Vec::new();
        h.extend_from_slice(&kind.to_le_bytes());
        h.extend_from_slice(&mode.to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes());
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(&number.to_le_bytes());
        h
    }

    /// An inode of any type with the given body after the common header.
    pub(crate) fn raw(&mut self, kind: u16, mode: u16, body: &[u8], dirent_kind: u16) -> Child {
        let number = self.number();
        let reference = self.next_reference();
        self.inodes.extend(Writer::header(kind, mode, number));
        self.inodes.extend_from_slice(body);
        Child {
            number,
            reference,
            kind: dirent_kind,
        }
    }

    fn data_start(&self) -> u64 {
        SUPERBLOCK_LEN as u64 + self.data.len() as u64
    }

    /// Stores `bytes` as data blocks; their size words.
    fn blocks(&mut self, bytes: &[u8], compress: bool) -> Vec<u32> {
        bytes
            .chunks(self.block_size as usize)
            .map(|chunk| {
                if compress {
                    let packed = miniz_oxide::deflate::compress_to_vec_zlib(chunk, 6);
                    self.data.extend_from_slice(&packed);
                    packed.len() as u32
                } else {
                    self.data.extend_from_slice(chunk);
                    chunk.len() as u32 | BLOCK_UNCOMPRESSED
                }
            })
            .collect()
    }

    /// A regular file of `content` in blocks, mode `mode`.
    pub(crate) fn file(&mut self, content: &[u8], mode: u16, compress: bool) -> Child {
        let start = self.data_start();
        let words = self.blocks(content, compress);
        let mut body = Vec::new();
        body.extend_from_slice(&(start as u32).to_le_bytes());
        body.extend_from_slice(&NONE32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&(content.len() as u32).to_le_bytes());
        for w in words {
            body.extend_from_slice(&w.to_le_bytes());
        }
        self.raw(2, mode, &body, 2)
    }

    /// A regular file whose tail (after its full blocks) is in a fragment of its own.
    pub(crate) fn file_with_fragment(&mut self, content: &[u8], compress: bool) -> Child {
        let full = content.len() / self.block_size as usize * self.block_size as usize;
        let start = self.data_start();
        let words = self.blocks(&content[..full], compress);
        let fragment_start = self.data_start();
        let tail = &content[full..];
        let word = if compress {
            let packed = miniz_oxide::deflate::compress_to_vec_zlib(tail, 6);
            self.data.extend_from_slice(&packed);
            packed.len() as u32
        } else {
            self.data.extend_from_slice(tail);
            tail.len() as u32 | BLOCK_UNCOMPRESSED
        };
        let index = self.fragments.len() as u32;
        self.fragments.push((fragment_start, word));
        let mut body = Vec::new();
        body.extend_from_slice(&(start as u32).to_le_bytes());
        body.extend_from_slice(&index.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&(content.len() as u32).to_le_bytes());
        for w in words {
            body.extend_from_slice(&w.to_le_bytes());
        }
        self.raw(2, 0o644, &body, 2)
    }

    /// A basic file inode with the given fields and block words, written as is.
    pub(crate) fn file_raw(
        &mut self,
        start: u32,
        fragment: u32,
        size: u32,
        words: &[u32],
    ) -> Child {
        let mut body = Vec::new();
        body.extend_from_slice(&start.to_le_bytes());
        body.extend_from_slice(&fragment.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&size.to_le_bytes());
        for w in words {
            body.extend_from_slice(&w.to_le_bytes());
        }
        self.raw(2, 0o644, &body, 2)
    }

    /// Appends raw bytes to the data area; where they start.
    pub(crate) fn raw_data(&mut self, bytes: &[u8]) -> u64 {
        let start = self.data_start();
        self.data.extend_from_slice(bytes);
        start
    }

    /// A directory listing `entries` (in the order given), mode 0755.
    pub(crate) fn dir(&mut self, entries: &[(&[u8], Child)]) -> Child {
        self.dir_sized(entries, None)
    }

    /// A directory whose stored size is `size` instead of the listing's.
    pub(crate) fn dir_sized(&mut self, entries: &[(&[u8], Child)], size: Option<u32>) -> Child {
        let logical = self.dirs.len() as u64;
        let mut listing = Vec::new();
        // One header per run of entries whose inodes start in the same block.
        let mut i = 0;
        while i < entries.len() {
            let start = entries[i].1.reference >> 16;
            let mut j = i;
            while j < entries.len() && entries[j].1.reference >> 16 == start && j - i < 256 {
                j += 1;
            }
            let base = entries[i].1.number;
            listing.extend_from_slice(&((j - i - 1) as u32).to_le_bytes());
            listing.extend_from_slice(&(start as u32).to_le_bytes());
            listing.extend_from_slice(&base.to_le_bytes());
            for (name, child) in &entries[i..j] {
                listing.extend_from_slice(&((child.reference & 0xffff) as u16).to_le_bytes());
                listing
                    .extend_from_slice(&((child.number as i64 - base as i64) as i16).to_le_bytes());
                listing.extend_from_slice(&child.kind.to_le_bytes());
                listing.extend_from_slice(&((name.len() - 1) as u16).to_le_bytes());
                listing.extend_from_slice(name);
            }
            i = j;
        }
        self.dirs.extend_from_slice(&listing);
        let block = (logical / METADATA_SIZE as u64 * METADATA_DISK) as u32;
        let offset = (logical % METADATA_SIZE as u64) as u16;
        let size = size.unwrap_or(listing.len() as u32 + 3);
        let mut body = Vec::new();
        body.extend_from_slice(&block.to_le_bytes());
        body.extend_from_slice(&2u32.to_le_bytes());
        body.extend_from_slice(&(size as u16).to_le_bytes());
        body.extend_from_slice(&offset.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        self.raw(1, 0o755, &body, 1)
    }

    /// Splits a logical table into uncompressed metadata blocks.
    fn metadata(table: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for chunk in table.chunks(METADATA_SIZE) {
            out.extend_from_slice(&(chunk.len() as u16 | 0x8000).to_le_bytes());
            out.extend_from_slice(chunk);
        }
        out
    }

    /// The image with `root` as its root directory.
    pub(crate) fn finish(self, root: Child) -> Vec<u8> {
        let mut body = self.data.clone();
        let inode_table = SUPERBLOCK_LEN as u64 + body.len() as u64;
        body.extend(Writer::metadata(&self.inodes));
        let directory_table = SUPERBLOCK_LEN as u64 + body.len() as u64;
        body.extend(Writer::metadata(&self.dirs));
        let mut fragment_table = ABSENT;
        if !self.fragments.is_empty() {
            let mut entries = Vec::new();
            for (start, word) in &self.fragments {
                entries.extend_from_slice(&start.to_le_bytes());
                entries.extend_from_slice(&word.to_le_bytes());
                entries.extend_from_slice(&0u32.to_le_bytes());
            }
            let mut pointers = Vec::new();
            for (k, chunk) in entries.chunks(METADATA_SIZE).enumerate() {
                let at = SUPERBLOCK_LEN as u64 + body.len() as u64;
                let _ = k;
                body.extend(Writer::metadata(chunk));
                pointers.extend_from_slice(&at.to_le_bytes());
            }
            fragment_table = SUPERBLOCK_LEN as u64 + body.len() as u64;
            body.extend_from_slice(&pointers);
        }
        // An id table holding uid 0, which this reader never reads.
        let id_table = SUPERBLOCK_LEN as u64 + body.len() as u64;
        body.extend_from_slice(&[0u8; 8]);
        let bytes_used = SUPERBLOCK_LEN as u64 + body.len() as u64;
        let mut sb = Vec::new();
        sb.extend_from_slice(&MAGIC.to_le_bytes());
        sb.extend_from_slice(&(self.next_number - 1).to_le_bytes());
        sb.extend_from_slice(&0u32.to_le_bytes());
        sb.extend_from_slice(&self.block_size.to_le_bytes());
        sb.extend_from_slice(&(self.fragments.len() as u32).to_le_bytes());
        sb.extend_from_slice(&self.compression.to_le_bytes());
        sb.extend_from_slice(&12u16.to_le_bytes());
        // Uncompressed inodes, fragments and ids, no extended attributes.
        sb.extend_from_slice(&(0x0001u16 | 0x0008 | 0x0200 | 0x0800).to_le_bytes());
        sb.extend_from_slice(&1u16.to_le_bytes());
        sb.extend_from_slice(&4u16.to_le_bytes());
        sb.extend_from_slice(&0u16.to_le_bytes());
        sb.extend_from_slice(&root.reference.to_le_bytes());
        sb.extend_from_slice(&bytes_used.to_le_bytes());
        sb.extend_from_slice(&id_table.to_le_bytes());
        sb.extend_from_slice(&self.xattr_table.to_le_bytes());
        sb.extend_from_slice(&inode_table.to_le_bytes());
        sb.extend_from_slice(&directory_table.to_le_bytes());
        sb.extend_from_slice(&fragment_table.to_le_bytes());
        sb.extend_from_slice(&ABSENT.to_le_bytes());
        assert_eq!(sb.len(), SUPERBLOCK_LEN);
        sb.extend(body);
        sb
    }
}

/// An image of one directory holding `entries`, written by `build`.
fn image_of(build: impl FnOnce(&mut Writer) -> Vec<(Vec<u8>, Child)>) -> Vec<u8> {
    let mut w = Writer::new();
    let entries = build(&mut w);
    let refs: Vec<(&[u8], Child)> = entries.iter().map(|(n, c)| (n.as_slice(), *c)).collect();
    let root = w.dir(&refs);
    w.finish(root)
}

fn refusal(image: &[u8]) -> String {
    refusal_with(image, &LIMITS)
}

fn refusal_with(image: &[u8], limits: &Limits) -> String {
    let opened = match Image::open(image, 0) {
        Ok(opened) => opened,
        Err(e) => return e.0,
    };
    match opened.entries(limits) {
        Err(e) => e.0,
        Ok(entries) => {
            for e in entries {
                if let Node::File(data) = &e.node
                    && let Err(err) = opened.read_file(data, &mut std::io::sink())
                {
                    return err.0;
                }
            }
            panic!("the image was accepted")
        }
    }
}

// ------------------------------------------------------------------ hand-written images

#[test]
fn hand_written_images_read_back_plain_and_compressed() {
    let content: Vec<u8> = (0..20_000u32).map(|i| (i % 253) as u8).collect();
    for compress in [false, true] {
        let image = image_of(|w| {
            let a = w.file(&content, 0o755, compress);
            let b = w.file_with_fragment(&content[..5000], compress);
            let empty = w.file(b"", 0o644, compress);
            let inner_file = w.file(b"inside", 0o644, compress);
            let inner = w.dir(&[(b"f", inner_file)]);
            vec![
                (b"a".to_vec(), a),
                (b"b".to_vec(), b),
                (b"empty".to_vec(), empty),
                (b"inner".to_vec(), inner),
            ]
        });
        let opened = Image::open(image.as_slice(), 0).unwrap();
        assert_eq!(
            sorted(read_all(&opened)),
            vec![
                ("a".to_string(), Some(content.clone())),
                ("b".to_string(), Some(content[..5000].to_vec())),
                ("empty".to_string(), Some(Vec::new())),
                ("inner".to_string(), None),
                ("inner/f".to_string(), Some(b"inside".to_vec())),
            ]
        );
    }
}

#[test]
fn many_entries_spanning_metadata_blocks_read_back() {
    let image = image_of(|w| {
        (0..600)
            .map(|i| {
                let name = format!("file-{i:04}.txt");
                (
                    name.clone().into_bytes(),
                    w.file(name.as_bytes(), 0o644, false),
                )
            })
            .collect()
    });
    let opened = Image::open(image.as_slice(), 0).unwrap();
    let all = read_all(&opened);
    assert_eq!(all.len(), 600);
    for (name, data) in all {
        assert_eq!(data.unwrap(), name.as_bytes());
    }
}

#[test]
fn hostile_names_are_refused() {
    for name in [
        b"..".to_vec(),
        b".".to_vec(),
        b"/etc/passwd".to_vec(),
        b"a/../../etc".to_vec(),
        b"nul\0byte".to_vec(),
        b"new\nline".to_vec(),
        "caf\u{e9}".as_bytes().to_vec(),
        b"back\\slash".to_vec(),
        vec![b'a'; 256],
    ] {
        let image = image_of(|w| vec![(name.clone(), w.file(b"x", 0o644, false))]);
        let why = refusal(&image);
        assert!(why.contains("holds the name"), "{name:?}: {why}");
    }
}

#[test]
fn a_name_given_twice_is_refused() {
    let image = image_of(|w| {
        let a = w.file(b"one", 0o644, false);
        let b = w.file(b"two", 0o644, false);
        vec![(b"same".to_vec(), a), (b"same".to_vec(), b)]
    });
    assert!(refusal(&image).contains("twice"));
}

#[test]
fn links_devices_fifos_and_sockets_are_refused() {
    for (kind, dirent, why) in [
        (3u16, 3u16, "symbolic link"),
        (10, 3, "symbolic link"),
        (4, 4, "device"),
        (5, 5, "device"),
        (11, 4, "device"),
        (12, 5, "device"),
        (6, 6, "FIFO"),
        (13, 6, "FIFO"),
        (7, 7, "socket"),
        (14, 7, "socket"),
        (99, 2, "unknown type"),
    ] {
        let image = image_of(|w| {
            // Enough body for any of these types: a symlink's target, a device number.
            let body = [
                1u8, 0, 0, 0, 6, 0, 0, 0, b'/', b'e', b't', b'c', b'/', b'x', 0, 0,
            ];
            vec![(b"x".to_vec(), w.raw(kind, 0o644, &body, dirent))]
        });
        let got = refusal(&image);
        assert!(got.contains(why), "type {kind}: {got}");
    }
}

#[test]
fn a_hard_link_and_a_directory_loop_are_refused() {
    let image = image_of(|w| {
        let a = w.file(b"x", 0o644, false);
        vec![(b"a".to_vec(), a), (b"b".to_vec(), a)]
    });
    assert!(refusal(&image).contains("seen before"));

    // A directory listing itself.
    let mut w = Writer::new();
    let file = w.file(b"x", 0o644, false);
    let inner = w.dir(&[(b"f", file)]);
    // The root lists `inner` twice under two names: the second is a loop back into
    // an inode already reached.
    let root = w.dir(&[(b"one", inner), (b"two", inner)]);
    let image = w.finish(root);
    assert!(refusal(&image).contains("seen before"));
}

#[test]
fn setuid_setgid_and_sticky_bits_are_refused() {
    for mode in [0o4755u16, 0o2755, 0o1755, 0o6755] {
        let image = image_of(|w| vec![(b"chrome-sandbox".to_vec(), w.file(b"x", mode, false))]);
        assert!(refusal(&image).contains("setuid"), "{mode:o}");
    }
}

#[test]
fn files_too_large_and_too_many_bytes_together_are_refused() {
    // A size beyond one file's limit, with no data behind it.
    let image = image_of(|w| vec![(b"huge".to_vec(), w.file_raw(200, NONE32, u32::MAX, &[]))]);
    assert!(refusal(&image).contains("too large"));
    let small = Limits {
        entries: 100,
        depth: 4,
        file: 100,
        total: 150,
    };
    let image = image_of(|w| vec![(b"big".to_vec(), w.file(&[1; 101], 0o644, false))]);
    assert!(refusal_with(&image, &small).contains("more than 100"));
    let image = image_of(|w| {
        let a = w.file(&[1; 80], 0o644, false);
        let b = w.file(&[2; 80], 0o644, false);
        vec![(b"a".to_vec(), a), (b"b".to_vec(), b)]
    });
    assert!(refusal_with(&image, &small).contains("more than 150 bytes"));
}

#[test]
fn too_many_entries_and_too_deep_nesting_are_refused() {
    let limits = Limits {
        entries: 3,
        depth: 2,
        file: 1 << 20,
        total: 1 << 20,
    };
    let image = image_of(|w| {
        (0..4)
            .map(|i| (format!("f{i}").into_bytes(), w.file(b"x", 0o644, false)))
            .collect()
    });
    assert!(refusal_with(&image, &limits).contains("more than 3 entries"));
    let mut w = Writer::new();
    let f = w.file(b"x", 0o644, false);
    let c = w.dir(&[(b"f", f)]);
    let b = w.dir(&[(b"c", c)]);
    let a = w.dir(&[(b"b", b)]);
    let root = w.dir(&[(b"a", a)]);
    let image = w.finish(root);
    assert!(refusal_with(&image, &limits).contains("deep"));
}

#[test]
fn other_compressors_and_extended_attributes_are_refused() {
    for (id, name) in [
        (2u16, "lzma"),
        (3, "lzo"),
        (4, "xz"),
        (5, "lz4"),
        (6, "zstd"),
        (0, "none"),
    ] {
        let mut w = Writer::new();
        w.compression = id;
        let f = w.file(b"x", 0o644, false);
        let root = w.dir(&[(b"f", f)]);
        let why = refusal(&w.finish(root));
        assert!(why.contains("only gzip"), "{name}: {why}");
    }
    let mut w = Writer::new();
    w.xattr_table = 200;
    let f = w.file(b"x", 0o644, false);
    let root = w.dir(&[(b"f", f)]);
    assert!(refusal(&w.finish(root)).contains("extended attributes"));
    // An extended file inode with an extended attribute index.
    let image = image_of(|w| {
        let mut body = Vec::new();
        body.extend_from_slice(&200u64.to_le_bytes());
        body.extend_from_slice(&0u64.to_le_bytes());
        body.extend_from_slice(&0u64.to_le_bytes());
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&NONE32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&5u32.to_le_bytes());
        vec![(b"x".to_vec(), w.raw(9, 0o644, &body, 2))]
    });
    assert!(refusal(&image).contains("extended attributes"));
    // ... or more than one link.
    let image = image_of(|w| {
        let mut body = Vec::new();
        body.extend_from_slice(&200u64.to_le_bytes());
        body.extend_from_slice(&0u64.to_le_bytes());
        body.extend_from_slice(&0u64.to_le_bytes());
        body.extend_from_slice(&2u32.to_le_bytes());
        body.extend_from_slice(&NONE32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&NONE32.to_le_bytes());
        vec![(b"x".to_vec(), w.raw(9, 0o644, &body, 2))]
    });
    assert!(refusal(&image).contains("hard links"));
}

#[test]
fn hostile_superblocks_are_refused() {
    let good = image_of(|w| vec![(b"f".to_vec(), w.file(b"x", 0o644, false))]);
    let edit = |at: usize, bytes: &[u8]| {
        let mut image = good.clone();
        image[at..at + bytes.len()].copy_from_slice(bytes);
        refusal(&image)
    };
    assert!(edit(0, b"sqsh").contains("not a squashfs"));
    assert!(edit(28, &3u16.to_le_bytes()).contains("not 4.0"));
    assert!(edit(12, &5000u32.to_le_bytes()).contains("block size"));
    assert!(edit(22, &11u16.to_le_bytes()).contains("block size"));
    assert!(edit(24, &0x1000u16.to_le_bytes()).contains("unknown flags"));
    assert!(edit(40, &(good.len() as u64 + 1).to_le_bytes()).contains("more than the file holds"));
    assert!(edit(40, &u64::MAX.to_le_bytes()).contains("more than the file holds"));
    assert!(edit(64, &10u64.to_le_bytes()).contains("out of place"));
    assert!(edit(72, &u64::MAX.to_le_bytes()).contains("out of place"));
    assert!(edit(16, &1u32.to_le_bytes()).contains("fragment table"));
    assert!(edit(32, &(1u64 << 48).to_le_bytes()).contains("out of range"));
    assert!(edit(32, &(0xffff_u64 << 16).to_le_bytes()).contains("outside its table"));
    assert!(refusal(&good[..50]).contains("before the superblock"));
    assert!(refusal(&good[..good.len() - 1]).contains("more than the file holds"));
}

#[test]
fn hostile_directory_listings_are_refused() {
    let mut w = Writer::new();
    let f = w.file(b"x", 0o644, false);
    let root = w.dir_sized(&[(b"f", f)], Some(2));
    assert!(refusal(&w.finish(root)).contains("below 3"));
    let mut w = Writer::new();
    let f = w.file(b"x", 0o644, false);
    let root = w.dir_sized(&[(b"f", f)], Some(3 + 12 + 4));
    assert!(refusal(&w.finish(root)).contains("inside an entry"));
    let mut w = Writer::new();
    let f = w.file(b"x", 0o644, false);
    let root = w.dir_sized(&[(b"f", f)], Some(3 + 5));
    assert!(refusal(&w.finish(root)).contains("inside a header"));
    let mut w = Writer::new();
    let f = w.file(b"xyz", 0o644, false);
    let root = w.dir_sized(&[(b"long-name", f)], Some(3 + 12 + 8 + 2));
    assert!(refusal(&w.finish(root)).contains("inside a name"));
    // A listing that says it is longer than its table.
    let mut w = Writer::new();
    let f = w.file(b"x", 0o644, false);
    let root = w.dir_sized(&[(b"f", f)], Some(60_000));
    let why = refusal(&w.finish(root));
    // Read on into the id table after the listing, whose bytes are no metadata block.
    assert!(why.contains("metadata block"), "{why}");
    // A directory entry that calls a file a directory.
    let image = image_of(|w| {
        let mut f = w.file(b"x", 0o644, false);
        f.kind = 1;
        vec![(b"f".to_vec(), f)]
    });
    assert!(refusal(&image).contains("disagrees"));
    // A directory entry whose inode number is not the inode's.
    let image = image_of(|w| {
        let mut f = w.file(b"x", 0o644, false);
        f.number += 7;
        vec![(b"f".to_vec(), f)]
    });
    assert!(refusal(&image).contains("disagree on its number"));
    // The root is a file.
    let mut w = Writer::new();
    let f = w.file(b"x", 0o644, false);
    assert!(refusal(&w.finish(f)).contains("root is not a directory"));
}

#[test]
fn hostile_file_data_is_refused() {
    // Data past the image's end.
    let image = image_of(|w| {
        vec![(
            b"f".to_vec(),
            w.file_raw(u32::MAX - 10, NONE32, 10, &[10 | BLOCK_UNCOMPRESSED]),
        )]
    });
    assert!(refusal(&image).contains("past"));
    // A block word claiming more than a block.
    let image = image_of(|w| {
        let at = w.raw_data(&[0; 8]) as u32;
        vec![(
            b"f".to_vec(),
            w.file_raw(at, NONE32, 8, &[5000 | BLOCK_UNCOMPRESSED]),
        )]
    });
    assert!(refusal(&image).contains("out of range"));
    // A block word with unknown high bits.
    let image = image_of(|w| {
        let at = w.raw_data(&[0; 8]) as u32;
        vec![(b"f".to_vec(), w.file_raw(at, NONE32, 8, &[8 | (1 << 30)]))]
    });
    assert!(refusal(&image).contains("out of range"));
    // A stored block shorter than the file says.
    let image = image_of(|w| {
        let at = w.raw_data(&[0; 8]) as u32;
        vec![(
            b"f".to_vec(),
            w.file_raw(at, NONE32, 9, &[8 | BLOCK_UNCOMPRESSED]),
        )]
    });
    assert!(refusal(&image).contains("not 9"));
    // A compressed block that inflates to more than the file says (a zip bomb in
    // miniature).
    let image = image_of(|w| {
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&[0u8; 4096], 9);
        let at = w.raw_data(&packed) as u32;
        vec![(
            b"f".to_vec(),
            w.file_raw(at, NONE32, 100, &[packed.len() as u32]),
        )]
    });
    assert!(refusal(&image).contains("inflate"));
    // Garbage where a compressed block should be.
    let image = image_of(|w| {
        let at = w.raw_data(&[0x55; 40]) as u32;
        vec![(b"f".to_vec(), w.file_raw(at, NONE32, 100, &[40]))]
    });
    assert!(refusal(&image).contains("inflate"));
    // A fragment that does not exist, and a fragment for a file without a tail.
    let image = image_of(|w| vec![(b"f".to_vec(), w.file_raw(200, 3, 10, &[]))]);
    assert!(refusal(&image).contains("fragment that does not exist"));
    let mut w = Writer::new();
    let real = w.file_with_fragment(b"tail", false);
    let bad = w.file_raw(200, 0, 4096, &[]);
    let root = w.dir(&[(b"real", real), (b"bad", bad)]);
    assert!(refusal(&w.finish(root)).contains("no tail"));
}

#[test]
fn a_tail_outside_its_fragment_is_refused() {
    let mut w = Writer::new();
    let real = w.file_with_fragment(b"tail", false);
    // Five bytes from the four-byte fragment.
    let bad = w.file_raw(200, 0, 5, &[]);
    let root = w.dir(&[(b"real", real), (b"bad", bad)]);
    assert!(refusal(&w.finish(root)).contains("outside its fragment"));
}

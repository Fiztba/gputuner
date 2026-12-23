//! The payload: the build the setup carries in its own image, and its
//! format, written by the pack tool and read by the setup.
//!
//! For each file: its name, its length, its SHA-256 and its bytes,
//! compressed in independent pieces of [`PIECE_SIZE`] bytes (the last one
//! shorter) by Windows' Compression API (LZMS, buffer mode), so that no
//! file is ever whole in memory. All numbers are little-endian.
//!
//! ```text
//! magic           8 bytes   "GTSETUP" and the format's version, 1
//! file count      u32
//! per file:
//!   name length   u8        then the name, ASCII
//!   length        u64       the file's length in bytes
//!   sha256        32 bytes  the file's SHA-256
//!   piece count   u32
//!   per piece:    u32 length before compression, u32 length after
//! the pieces' compressed bytes, file after file, piece after piece
//! ```
//!
//! The index comes first, so that [`Payload::parse`] can judge everything
//! but the compressed bytes themselves (names, lengths, the pieces adding
//! up to each file, the payload ending exactly after the last piece)
//! before a byte is decompressed; [`Payload::verify`] then decompresses
//! every piece and compares each file's SHA-256. The setup does both
//! before it changes anything.

use std::io::{Read, Write};

use gt_platform::{
    CLI_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, WINDOW_EXE_NAME,
    WINDOW_LIBRARY_NAMES,
};

use crate::codec::{Compress, Decompress};
use crate::sha256::{self, Sha256};

/// The first eight bytes of every payload.
pub const MAGIC: [u8; 8] = *b"GTSETUP\x01";

/// The length of a piece before compression (the last piece of a file is
/// shorter): 4 MiB.
pub const PIECE_SIZE: usize = 4 * 1024 * 1024;

/// The longest piece a payload may hold, before compression: what the
/// setup allocates at most for one piece.
pub const MAX_PIECE: usize = 8 * 1024 * 1024;

/// The longest file a payload may hold: the 256 MiB install accepts for one
/// program.
pub const MAX_FILE: u64 = 256 * 1024 * 1024;

/// The programs a build may hold: the service, the command line, the remove
/// program, the load and the overlay every build holds, and the window it may hold.
pub const PROGRAM_NAMES: [&str; 6] =
    [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, WINDOW_EXE_NAME];

/// The programs every build holds.
pub const REQUIRED_NAMES: [&str; 5] =
    [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME];

/// The name as one of the payload's names, spelt as the constant spells it,
/// when it is one (compared without regard to case, as Windows compares
/// file names). Pure.
pub fn payload_name(name: &str) -> Option<&'static str> {
    PROGRAM_NAMES
        .into_iter()
        .chain(WINDOW_LIBRARY_NAMES)
        .find(|known| known.eq_ignore_ascii_case(name))
}

/// Judges a set of names as a build: each one of the programs or the
/// window's libraries, none twice, the five required programs among them,
/// and the window's libraries either all five, with the window, or none.
/// Pure.
pub fn judge_names(names: &[&str]) -> Result<(), String> {
    let mut seen: Vec<&'static str> = Vec::new();
    for name in names {
        let Some(known) = payload_name(name) else {
            return Err(format!(
                "'{name}' is not one of the programs ({}) or the window's libraries ({}).",
                PROGRAM_NAMES.join(", "),
                WINDOW_LIBRARY_NAMES.join(", ")
            ));
        };
        if seen.contains(&known) {
            return Err(format!("{known} is there twice."));
        }
        seen.push(known);
    }
    let missing: Vec<&str> =
        REQUIRED_NAMES.into_iter().filter(|name| !seen.contains(name)).collect();
    if !missing.is_empty() {
        return Err(format!(
            "The build has no {}; every build holds {}, {}, {}, {} and {}.",
            missing.join(" and no "),
            SERVICE_EXE_NAME,
            CLI_EXE_NAME,
            REMOVE_EXE_NAME,
            LOAD_EXE_NAME,
            OVERLAY_EXE_NAME
        ));
    }
    let libraries = WINDOW_LIBRARY_NAMES.iter().filter(|name| seen.contains(name)).count();
    let window = seen.contains(&WINDOW_EXE_NAME);
    if libraries > 0 && !window {
        return Err(format!(
            "The build holds the window's libraries but not the window ({WINDOW_EXE_NAME})."
        ));
    }
    if libraries > 0 && libraries < WINDOW_LIBRARY_NAMES.len() {
        let absent: Vec<&str> =
            WINDOW_LIBRARY_NAMES.into_iter().filter(|name| !seen.contains(name)).collect();
        return Err(format!(
            "The build holds {libraries} of the window's {} libraries; {} {} missing. A window \
             comes with all of them or with none.",
            WINDOW_LIBRARY_NAMES.len(),
            absent.join(", "),
            if absent.len() == 1 { "is" } else { "are" }
        ));
    }
    Ok(())
}

/// Why a payload was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadError {
    /// The bytes are not laid out as a payload: wrong magic, an index that
    /// runs past the end, pieces that do not add up, bytes left over.
    Malformed(String),
    /// The names do not make a build ([`judge_names`]).
    Names(String),
    /// A piece did not decompress to its stated length.
    Piece {
        /// The file the piece belongs to.
        name: &'static str,
        /// The piece's place in the file, from zero.
        index: usize,
        /// What went wrong.
        reason: String,
    },
    /// A file's bytes do not have the SHA-256 the payload states.
    Hash {
        /// The file.
        name: &'static str,
    },
    /// The bytes could not be taken where they were to go (a file being
    /// written).
    Sink(String),
}

impl std::fmt::Display for PayloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(why) => write!(f, "the payload is damaged: {why}"),
            Self::Names(why) => write!(f, "the payload is not a build: {why}"),
            Self::Piece { name, index, reason } => {
                write!(f, "piece {} of {name} in the payload is damaged: {reason}", index + 1)
            }
            Self::Hash { name } => {
                write!(f, "{name} in the payload does not have the SHA-256 the payload states")
            }
            Self::Sink(why) => write!(f, "{why}"),
        }
    }
}

/// One compressed piece of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece<'a> {
    /// Its length before compression.
    pub raw_len: u32,
    /// Its compressed bytes.
    pub data: &'a [u8],
}

/// One file of the payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry<'a> {
    /// Its name, as [`payload_name`] spells it.
    pub name: &'static str,
    /// Its length in bytes.
    pub length: u64,
    /// Its SHA-256.
    pub sha256: [u8; 32],
    /// Its pieces in order.
    pub pieces: Vec<Piece<'a>>,
}

/// A payload whose layout and names have been judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payload<'a> {
    /// The files in the order they were packed.
    pub files: Vec<Entry<'a>>,
}

/// Reads numbers from the front of a byte slice.
struct Cursor<'a> {
    bytes: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize, what: &str) -> Result<&'a [u8], PayloadError> {
        if self.bytes.len() < len {
            return Err(PayloadError::Malformed(format!("it ends inside {what}")));
        }
        let (head, rest) = self.bytes.split_at(len);
        self.bytes = rest;
        Ok(head)
    }

    fn u8(&mut self, what: &str) -> Result<u8, PayloadError> {
        Ok(self.take(1, what)?[0])
    }

    fn u32(&mut self, what: &str) -> Result<u32, PayloadError> {
        let bytes = self.take(4, what)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self, what: &str) -> Result<u64, PayloadError> {
        let mut eight = [0u8; 8];
        eight.copy_from_slice(self.take(8, what)?);
        Ok(u64::from_le_bytes(eight))
    }
}

impl<'a> Payload<'a> {
    /// Judges the layout and the names of `bytes`. Decompresses nothing.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, PayloadError> {
        let malformed = |why: String| PayloadError::Malformed(why);
        let mut cursor = Cursor { bytes };
        if cursor.take(MAGIC.len(), "the magic")? != MAGIC {
            return Err(malformed("it does not start as a payload of this format".into()));
        }
        let count = cursor.u32("the file count")?;
        if count == 0 || count as usize > PROGRAM_NAMES.len() + WINDOW_LIBRARY_NAMES.len() {
            return Err(malformed(format!("it says it holds {count} files")));
        }
        // The index: names, lengths, hashes and piece lengths.
        let mut index: Vec<(String, u64, [u8; 32], Vec<(u32, u32)>)> = Vec::new();
        for _ in 0..count {
            let name_len = cursor.u8("a name's length")?;
            let raw_name = cursor.take(usize::from(name_len), "a name")?;
            let name = String::from_utf8(raw_name.to_vec())
                .map_err(|_| malformed("a name is not text".into()))?;
            let length = cursor.u64("a file's length")?;
            let mut sha256 = [0u8; 32];
            sha256.copy_from_slice(cursor.take(32, "a file's SHA-256")?);
            // Each piece's lengths are read from the payload itself, so a
            // count larger than the payload can hold ends in "it ends inside".
            let pieces = cursor.u32("a piece count")?;
            let mut lengths = Vec::new();
            for _ in 0..pieces {
                lengths.push((cursor.u32("a piece's length")?, cursor.u32("a piece's length")?));
            }
            index.push((name, length, sha256, lengths));
        }
        let names: Vec<&str> = index.iter().map(|(name, ..)| name.as_str()).collect();
        judge_names(&names).map_err(PayloadError::Names)?;
        // The pieces: they must add up to each file and fill the rest of
        // the payload exactly.
        let mut files = Vec::new();
        for (name, length, sha256, lengths) in index {
            // judge_names has accepted every name.
            let name = payload_name(&name).ok_or_else(|| malformed(format!("'{name}'")))?;
            if length == 0 || length > MAX_FILE {
                return Err(malformed(format!("{name} is said to be {length} bytes long")));
            }
            let mut total = 0u64;
            let mut pieces = Vec::new();
            for (raw_len, packed_len) in lengths {
                if raw_len == 0 || raw_len as usize > MAX_PIECE || packed_len == 0 {
                    return Err(malformed(format!(
                        "a piece of {name} is said to be {raw_len} bytes long, {packed_len} \
                         compressed"
                    )));
                }
                total += u64::from(raw_len);
                let data = cursor.take(packed_len as usize, &format!("a piece of {name}"))?;
                pieces.push(Piece { raw_len, data });
            }
            if total != length {
                return Err(malformed(format!(
                    "the pieces of {name} add up to {total} bytes, not the {length} it states"
                )));
            }
            files.push(Entry { name, length, sha256, pieces });
        }
        if !cursor.bytes.is_empty() {
            return Err(malformed(format!(
                "{} bytes follow the last piece",
                cursor.bytes.len()
            )));
        }
        Ok(Self { files })
    }

    /// The file named `name`, when the payload holds it.
    pub fn file(&self, name: &str) -> Option<&Entry<'a>> {
        self.files.iter().find(|entry| entry.name.eq_ignore_ascii_case(name))
    }

    /// Decompresses every piece of every file and compares each file's
    /// SHA-256 with the payload's value. Writes nothing.
    pub fn verify(&self, codec: &dyn Decompress) -> Result<(), PayloadError> {
        let mut buffer = Vec::new();
        for entry in &self.files {
            entry.read(codec, &mut buffer, &mut |_| Ok(()))?;
        }
        Ok(())
    }
}

impl Entry<'_> {
    /// Decompresses the file piece by piece into `buffer` (reused, at most
    /// [`MAX_PIECE`] long), hands each piece to `sink` in order, and
    /// compares the SHA-256 of all of it with the payload's value at the
    /// end. A piece that does not decompress to its stated length stops it.
    pub fn read(
        &self,
        codec: &dyn Decompress,
        buffer: &mut Vec<u8>,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<(), PayloadError> {
        let mut hash = Sha256::new();
        for (index, piece) in self.pieces.iter().enumerate() {
            let raw_len = piece.raw_len as usize;
            buffer.clear();
            buffer.resize(raw_len, 0);
            let damaged = |reason: String| PayloadError::Piece { name: self.name, index, reason };
            let written = codec.decompress(piece.data, buffer).map_err(damaged)?;
            if written != raw_len {
                return Err(damaged(format!("{written} bytes instead of {raw_len}")));
            }
            hash.update(buffer);
            sink(buffer).map_err(PayloadError::Sink)?;
        }
        if hash.finish() != self.sha256 {
            return Err(PayloadError::Hash { name: self.name });
        }
        Ok(())
    }

    /// The file's SHA-256 as 64 lowercase hexadecimal digits.
    pub fn sha256_hex(&self) -> String {
        sha256::hex(&self.sha256)
    }
}

/// One file as the pack code wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedFile {
    /// Its name.
    pub name: &'static str,
    /// Its length in bytes.
    pub length: u64,
    /// Its SHA-256 as 64 lowercase hexadecimal digits.
    pub sha256: String,
    /// Its compressed length, all pieces together.
    pub packed: u64,
}

/// Writes a payload: reads each file from its reader in pieces of
/// `piece_size` bytes, compresses each piece, and writes the index and then
/// the pieces to `out`. The names must make a build ([`judge_names`]).
/// The compressed pieces are held in memory until the index is written; the
/// developer's machine that packs has the memory. Returns what was packed
/// and the payload's length.
pub fn write_payload(
    files: &mut [(&'static str, &mut dyn Read)],
    codec: &dyn Compress,
    piece_size: usize,
    out: &mut dyn Write,
) -> Result<(Vec<PackedFile>, u64), String> {
    if piece_size == 0 || piece_size > MAX_PIECE {
        return Err(format!("a piece of {piece_size} bytes is not allowed"));
    }
    let names: Vec<&str> = files.iter().map(|(name, _)| *name).collect();
    judge_names(&names)?;
    let mut packed_files = Vec::new();
    let mut header = MAGIC.to_vec();
    header.extend_from_slice(&(files.len() as u32).to_le_bytes());
    let mut bodies: Vec<Vec<u8>> = Vec::new();
    let mut buffer = vec![0u8; piece_size];
    for (name, reader) in files.iter_mut() {
        let name = payload_name(name).ok_or_else(|| format!("'{name}' is not a payload name"))?;
        let mut hash = Sha256::new();
        let mut length = 0u64;
        let mut lengths: Vec<(u32, u32)> = Vec::new();
        loop {
            let filled = fill(&mut **reader, &mut buffer).map_err(|e| format!("{name}: {e}"))?;
            if filled == 0 {
                break;
            }
            let piece = &buffer[..filled];
            hash.update(piece);
            length += filled as u64;
            let compressed = codec.compress(piece).map_err(|e| format!("{name}: {e}"))?;
            lengths.push((filled as u32, compressed.len() as u32));
            bodies.push(compressed);
            if filled < piece_size {
                break;
            }
        }
        if length == 0 {
            return Err(format!("{name} is empty, which no program or library is"));
        }
        if length > MAX_FILE {
            return Err(format!("{name} is {length} bytes long, more than {MAX_FILE}"));
        }
        let digest = hash.finish();
        header.push(name.len() as u8);
        header.extend_from_slice(name.as_bytes());
        header.extend_from_slice(&length.to_le_bytes());
        header.extend_from_slice(&digest);
        header.extend_from_slice(&(lengths.len() as u32).to_le_bytes());
        let mut packed = 0u64;
        for (raw, compressed) in &lengths {
            header.extend_from_slice(&raw.to_le_bytes());
            header.extend_from_slice(&compressed.to_le_bytes());
            packed += u64::from(*compressed);
        }
        packed_files.push(PackedFile { name, length, sha256: sha256::hex(&digest), packed });
    }
    let mut total = header.len() as u64;
    out.write_all(&header).map_err(|e| format!("the payload could not be written: {e}"))?;
    for body in &bodies {
        out.write_all(body).map_err(|e| format!("the payload could not be written: {e}"))?;
        total += body.len() as u64;
    }
    Ok((packed_files, total))
}

/// Reads until `buffer` is full or the reader ends; returns how much was
/// read.
fn fill(reader: &mut dyn Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

//! SHA-256 through Windows' own cryptography (CNG), so that the app carries
//! no hash code of its own and needs no further dependency.
//!
//! Nothing here reads or writes anything but the bytes it is handed.
//!
//! The provider is opened for each hash and closed again. Microsoft notes
//! that opening one takes time and suggests keeping it; this app hashes a
//! firmware image when one is given and when a stored one is read, which is
//! rare enough not to hold a handle open for the life of the service.
//!
//! References (Microsoft Learn):
//! - `BCryptOpenAlgorithmProvider`: with no implementation named, the
//!   default provider of the algorithm is opened; the handle is released
//!   with `BCryptCloseAlgorithmProvider`, which takes no flags.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptopenalgorithmprovider>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptclosealgorithmprovider>
//! - CNG algorithm identifiers: `BCRYPT_SHA256_ALGORITHM` (`"SHA256"`) is
//!   the 256-bit secure hash algorithm.
//!   <https://learn.microsoft.com/en-us/windows/win32/seccng/cng-algorithm-identifiers>
//! - `BCryptCreateHash`: with no buffer for the hash object (`NULL`, size
//!   zero) the function allocates the object and `BCryptDestroyHash` frees
//!   it; no secret makes it a plain hash, not a MAC.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptcreatehash>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptdestroyhash>
//! - `BCryptHashData`: appends a buffer, which it does not change; several
//!   calls give the hash of the buffers joined together.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcrypthashdata>
//! - `BCryptFinishHash`: the output buffer must be exactly as long as the
//!   hash.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptfinishhash>
//! - Creating a hash with CNG (the order of the calls).
//!   <https://learn.microsoft.com/en-us/windows/win32/seccng/creating-a-hash-with-cng>

use windows::core::{Owned, PCWSTR};
use windows::Win32::Foundation::NTSTATUS;
use windows::Win32::Security::Cryptography::{
    BCryptCreateHash, BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider,
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS,
    BCRYPT_SHA256_ALGORITHM,
};

/// The length of a SHA-256 hash in bytes (FIPS 180: 256 bits).
pub const SHA256_BYTES: usize = 32;

/// The most that is handed to Windows in one call. The call takes the
/// length as a 32-bit number; pieces of this size always fit it.
const PIECE_BYTES: usize = 16 * 1024 * 1024;

/// Why a hash could not be computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HashError {
    /// A call into Windows' cryptography failed.
    #[error("Windows could not compute the SHA-256 hash: {call} failed with status {status:#010x}")]
    Api {
        /// Name of the failing function.
        call: &'static str,
        /// The `NTSTATUS` it returned.
        status: u32,
    },
}

/// Turns a status into a result that names the call.
fn check(call: &'static str, status: NTSTATUS) -> Result<(), HashError> {
    if status.is_ok() {
        Ok(())
    } else {
        Err(HashError::Api { call, status: status.0 as u32 })
    }
}

/// The SHA-256 hash of `data`, handed to Windows in pieces of at most
/// `piece` bytes.
fn digest(data: &[u8], piece: usize) -> Result<[u8; SHA256_BYTES], HashError> {
    let mut provider = BCRYPT_ALG_HANDLE::default();
    // SAFETY: `provider` is a local that outlives the call and receives the
    // handle; the algorithm id is a NUL-terminated constant of the bindings,
    // and a null implementation name asks for the default provider.
    let status = unsafe {
        BCryptOpenAlgorithmProvider(
            &mut provider,
            BCRYPT_SHA256_ALGORITHM,
            PCWSTR::null(),
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
    };
    check("BCryptOpenAlgorithmProvider", status)?;
    // SAFETY: the handle was just returned by a successful open, is owned by
    // nobody else, and is closed exactly once, when `provider` is dropped.
    let provider = unsafe { Owned::new(provider) };

    let mut hash = BCRYPT_HASH_HANDLE::default();
    // SAFETY: the provider handle is open for the whole call; `hash` is a
    // local that receives the new handle; no buffer is passed for the hash
    // object (Windows allocates it) and no secret.
    let status = unsafe { BCryptCreateHash(*provider, &mut hash, None, None, 0) };
    check("BCryptCreateHash", status)?;
    // SAFETY: the handle was just returned by a successful create, is owned
    // by nobody else, and is destroyed exactly once, when `hash` is dropped.
    // It is declared after `provider`, so it is dropped before the provider
    // is closed.
    let hash = unsafe { Owned::new(hash) };

    for part in data.chunks(piece.clamp(1, PIECE_BYTES)) {
        // SAFETY: the hash handle is alive; `part` is a readable slice that
        // outlives the call, which only reads it, and its length fits the
        // 32-bit count the call takes.
        let status = unsafe { BCryptHashData(*hash, part, 0) };
        check("BCryptHashData", status)?;
    }
    let mut out = [0u8; SHA256_BYTES];
    // SAFETY: the hash handle is alive; `out` is a writable local of exactly
    // the length of a SHA-256 hash, which is the length passed.
    let status = unsafe { BCryptFinishHash(*hash, &mut out, 0) };
    check("BCryptFinishHash", status)?;
    Ok(out)
}

/// `bytes` as lowercase hexadecimal text, two digits per byte.
fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}

/// The SHA-256 hash of `data` as 64 lowercase hexadecimal digits, computed
/// by Windows' own cryptography. Read-only. Fails only when Windows'
/// cryptography does; the error names the call.
pub fn sha256_hex(data: &[u8]) -> Result<String, HashError> {
    digest(data, PIECE_BYTES).map(|hash| hex(&hash))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hash of no bytes at all (FIPS 180 test vector).
    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    /// The hash of the three bytes `abc` (FIPS 180 test vector).
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    /// The hash of one million times the byte `a` (FIPS 180 test vector).
    const MILLION_A: &str = "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0";

    /// More than three mebibytes of bytes that are not all alike: the byte
    /// at place `i` is `i` modulo 251.
    fn pattern() -> Vec<u8> {
        (0..3 * 1024 * 1024 + 17).map(|i: usize| (i % 251) as u8).collect()
    }

    /// The hash of [`pattern`], worked out once with another program.
    const PATTERN: &str = "fe2aaf82bfa2ffec207a0c6fa7ce7d4af268d67e2672fdaec675f3f9b65d0854";

    #[test]
    fn the_standard_vectors_come_out_as_lowercase_hexadecimal() {
        assert_eq!(sha256_hex(b"").unwrap(), EMPTY);
        assert_eq!(sha256_hex(b"abc").unwrap(), ABC);
        let text = sha256_hex(b"abc").unwrap();
        assert_eq!(text.len(), 2 * SHA256_BYTES);
        assert!(text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{text}");
        // One byte more or less is another hash altogether.
        assert_ne!(sha256_hex(b"abcd").unwrap(), ABC);
        assert_ne!(sha256_hex(b"ab").unwrap(), ABC);
    }

    #[test]
    fn inputs_of_a_megabyte_and_more_are_hashed_whole() {
        assert_eq!(sha256_hex(&vec![b'a'; 1_000_000]).unwrap(), MILLION_A);
        let pattern = pattern();
        assert!(pattern.len() > 3 * 1024 * 1024);
        assert_eq!(sha256_hex(&pattern).unwrap(), PATTERN);
        // The last byte counts, and so does the first.
        let mut changed = pattern.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert_ne!(sha256_hex(&changed).unwrap(), PATTERN);
        changed.clone_from(&pattern);
        changed[0] ^= 0x80;
        assert_ne!(sha256_hex(&changed).unwrap(), PATTERN);
    }

    #[test]
    fn hashing_in_pieces_gives_the_hash_of_the_whole() {
        let pattern = pattern();
        // Pieces that do not divide the input, down to one byte at a time
        // for a short input; a piece size of zero is taken as one.
        for piece in [1 << 20, 65_537, 4_096] {
            assert_eq!(hex(&digest(&pattern, piece).unwrap()), PATTERN, "{piece}");
        }
        for piece in [0, 1, 2, 3, 4] {
            assert_eq!(hex(&digest(b"abc", piece).unwrap()), ABC, "{piece}");
            assert_eq!(hex(&digest(b"", piece).unwrap()), EMPTY, "{piece}");
        }
    }

    #[test]
    fn hashes_can_be_computed_on_several_threads_at_once() {
        let threads: Vec<_> = (0..8)
            .map(|_| std::thread::spawn(|| sha256_hex(&vec![b'a'; 1_000_000]).unwrap()))
            .collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap(), MILLION_A);
        }
    }

    #[test]
    fn hexadecimal_text_keeps_leading_zeros_and_is_lowercase() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
        assert_eq!(hex(&[]), "");
    }

    #[test]
    fn a_failed_call_is_named_with_its_status() {
        let failed = check("BCryptFinishHash", NTSTATUS(0xC000_000Du32 as i32)).unwrap_err();
        assert_eq!(failed, HashError::Api { call: "BCryptFinishHash", status: 0xC000_000D });
        let text = failed.to_string();
        assert_eq!(
            text,
            "Windows could not compute the SHA-256 hash: BCryptFinishHash failed with status \
             0xc000000d"
        );
        // A warning or an informational status is not a failure.
        assert!(check("BCryptHashData", NTSTATUS(0)).is_ok());
        assert!(check("BCryptHashData", NTSTATUS(0x4000_0000)).is_ok());
    }
}

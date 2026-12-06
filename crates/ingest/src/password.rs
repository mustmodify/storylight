//! A locked collection's password (#707): a salted, slow hash to check an entry against, and nothing else.
//!
//! Storylight never stores a password and has no "remember" or keychain: every unlock asks again. What is stored is
//! `pbkdf2-sha256$<iterations>$<salt, base64>$<hash, base64>`, so a later change of the cost or the function is readable from the
//! string itself. PBKDF2-HMAC-SHA256 and the 16-byte salt come from Windows' own CNG (`bcrypt.dll`, through the `windows` crate the
//! workspace already pins): no crate is added. A forgotten password cannot be recovered; the files are untouched and re-adding the
//! folder makes a fresh, unlocked collection.

/// PBKDF2 iterations for a new hash (OWASP's 2023 figure for HMAC-SHA256).
pub const ITERATIONS: u64 = 600_000;
const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;
const SCHEME: &str = "pbkdf2-sha256";

/// Hash `password` with a fresh random salt. The string to store.
pub fn hash(password: &str) -> Result<String, String> {
    hash_with(password, ITERATIONS)
}

/// [`hash`] at a chosen cost (a test uses a small one).
pub fn hash_with(password: &str, iterations: u64) -> Result<String, String> {
    let mut salt = [0u8; SALT_LEN];
    random(&mut salt)?;
    let mut out = [0u8; HASH_LEN];
    pbkdf2(password.as_bytes(), &salt, iterations, &mut out)?;
    Ok(format!("{SCHEME}${iterations}${}${}", b64_encode(&salt), b64_encode(&out)))
}

/// A fresh unguessable one-use token: 16 random bytes from the system source, as 32 hex digits. Not a password and not derived from one.
pub fn random_token() -> Result<String, String> {
    let mut b = [0u8; 16];
    random(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Does `password` match the stored string? False for a wrong password and for a string that is not one of ours.
pub fn verify(password: &str, stored: &str) -> bool {
    let mut parts = stored.split('$');
    let (Some(scheme), Some(iters), Some(salt), Some(want), None) = (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if scheme != SCHEME {
        return false;
    }
    let (Ok(iterations), Some(salt), Some(want)) = (iters.parse::<u64>(), b64_decode(salt), b64_decode(want)) else {
        return false;
    };
    if iterations == 0 || want.len() != HASH_LEN || salt.is_empty() {
        return false;
    }
    let mut got = [0u8; HASH_LEN];
    if pbkdf2(password.as_bytes(), &salt, iterations, &mut got).is_err() {
        return false;
    }
    constant_time_eq(&got, &want)
}

/// Equal contents, taking the same time whatever the first difference is.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(windows)]
fn random(buf: &mut [u8]) -> Result<(), String> {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    // SAFETY: `buf` is a live, writable slice; the system-preferred RNG needs no algorithm handle.
    let status = unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.0 < 0 {
        return Err(format!("the system random source failed (0x{:08X})", status.0 as u32));
    }
    Ok(())
}

#[cfg(windows)]
fn pbkdf2(password: &[u8], salt: &[u8], iterations: u64, out: &mut [u8]) -> Result<(), String> {
    use windows::Win32::Security::Cryptography::{
        BCryptCloseAlgorithmProvider, BCryptDeriveKeyPBKDF2, BCryptOpenAlgorithmProvider, BCRYPT_ALG_HANDLE, BCRYPT_ALG_HANDLE_HMAC_FLAG,
        BCRYPT_SHA256_ALGORITHM,
    };
    use windows::core::PCWSTR;
    let mut alg = BCRYPT_ALG_HANDLE::default();
    // SAFETY: `alg` is a live out-parameter; the algorithm name is a static NUL-terminated string; the handle is closed below.
    let opened = unsafe { BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_SHA256_ALGORITHM, PCWSTR::null(), BCRYPT_ALG_HANDLE_HMAC_FLAG) };
    if opened.0 < 0 {
        return Err(format!("the system hash provider failed to open (0x{:08X})", opened.0 as u32));
    }
    // SAFETY: the handle is the open HMAC-SHA256 provider; every slice is live and the lengths are the slices' own.
    let derived = unsafe { BCryptDeriveKeyPBKDF2(alg, Some(password), Some(salt), iterations, out, 0) };
    // SAFETY: closing the handle opened above, once.
    unsafe {
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
    }
    if derived.0 < 0 {
        return Err(format!("the system key derivation failed (0x{:08X})", derived.0 as u32));
    }
    Ok(())
}

#[cfg(not(windows))]
fn random(_buf: &mut [u8]) -> Result<(), String> {
    Err("locking a collection needs Windows".into())
}

#[cfg(not(windows))]
fn pbkdf2(_password: &[u8], _salt: &[u8], _iterations: u64, _out: &mut [u8]) -> Result<(), String> {
    Err("locking a collection needs Windows".into())
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 without padding.
fn b64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..=chunk.len() {
            out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

fn b64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in text.bytes() {
        let v = B64.iter().position(|&b| b == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_every_length() {
        for n in 0..40usize {
            let bytes: Vec<u8> = (0..n).map(|i| (i * 7 + 3) as u8).collect();
            assert_eq!(b64_decode(&b64_encode(&bytes)).unwrap(), bytes, "length {n}");
        }
        assert!(b64_decode("not base64!").is_none());
    }

    #[test]
    fn constant_time_eq_compares_contents_and_lengths() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }

    #[cfg(windows)]
    #[test]
    fn a_hash_checks_the_password_and_nothing_else() {
        let stored = hash_with("correct horse", 1_000).unwrap();
        assert!(stored.starts_with("pbkdf2-sha256$1000$"), "{stored}");
        assert!(verify("correct horse", &stored));
        assert!(!verify("correct horsf", &stored), "a wrong password fails");
        assert!(!verify("", &stored));
        assert!(!stored.contains("correct horse"), "the password is not in what is stored");
    }

    #[cfg(windows)]
    #[test]
    fn the_same_password_hashes_differently_each_time() {
        let a = hash_with("same", 1_000).unwrap();
        let b = hash_with("same", 1_000).unwrap();
        assert_ne!(a, b, "a fresh salt each time");
        assert!(verify("same", &a) && verify("same", &b));
    }

    #[cfg(windows)]
    #[test]
    fn the_known_pbkdf2_sha256_vector_comes_out() {
        // RFC 7914 section 11: PBKDF2-HMAC-SHA-256 (P="passwd", S="salt", c=1, dkLen=64) begins 55 ac 04 6e 56 e3 08 9f ...
        let mut out = [0u8; 32];
        pbkdf2(b"passwd", b"salt", 1, &mut out).unwrap();
        assert_eq!(&out[..8], &[0x55, 0xac, 0x04, 0x6e, 0x56, 0xe3, 0x08, 0x9f]);
    }

    #[test]
    fn a_string_that_is_not_ours_never_verifies() {
        for bad in ["", "plain", "pbkdf2-sha256$x$y$z", "pbkdf2-sha256$0$AAAA$AAAA", "md5$1000$AAAA$AAAA", "pbkdf2-sha256$1000$AAAA$AAAA$extra"] {
            assert!(!verify("anything", bad), "{bad:?}");
        }
    }
}

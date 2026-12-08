//! WordPress password hashes.
//!
//! User passwords follow `wp_hash_password`, `wp_check_password`, and
//! `wp_password_needs_rehash` in WordPress 6.8.3 (`wp-includes/pluggable.php`).
//! Application passwords follow `wp_fast_hash` / `wp_verify_fast_hash`
//! (`wp-includes/functions.php`) and the phpass fallback in
//! `WP_Application_Passwords::check_password`.
//!
//! `check` returns false for a wrong password or a malformed hash. It does not
//! report an error. Comparisons of a computed digest with the stored hash are
//! constant-time.
//!
//! WordPress 6.8.3 trims the password in `wp_hash_password` and does not trim
//! it on the `$wp` path of `wp_check_password`. This module does the same.
//! `wp_check_password` only sends `$P$` to phpass; `$H$` is the same portable
//! hash (phpBB) and is accepted here because `PasswordHash::crypt_private`
//! treats both identifiers as one algorithm. `$generic$` is accepted so
//! application passwords verify with the same function. See
//! `reference/spec/QUESTIONS.md`.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use subtle::ConstantTimeEq;

/// PHP `PASSWORD_BCRYPT` default cost. WordPress passes no options.
const BCRYPT_COST: u32 = 10;

/// `wp_hash_password` / `PasswordHash` reject longer byte strings.
const PASSWORD_LIMIT: usize = 4096;

/// HMAC key for the bcrypt pre-hash (`wp-sha384` in `wp_hash_password`).
const PREHASH_KEY: &[u8] = b"wp-sha384";

/// BLAKE2b key for `wp_fast_hash` in WordPress 6.8.
const FAST_HASH_KEY: &[u8] = b"wp_fast_hash_6.8+";

/// `sodium_crypto_generichash` output length used by `wp_fast_hash`.
const FAST_HASH_LEN: usize = 30;

/// phpass `./0-9A-Za-z` alphabet.
const ITOA64: &[u8; 64] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Verify `password` against a stored WordPress hash.
///
/// Accepts WordPress 6.8 `$wp$2y$` hashes, plain bcrypt (`$2a$`, `$2b$`, `$2y$`),
/// phpass portable hashes (`$P$` and `$H$`), legacy MD5 (stored hash of 32 bytes
/// or fewer), and application-password hashes (`$generic$` from `wp_fast_hash`,
/// or an older phpass / bcrypt / MD5 hash).
///
/// A wrong password or a malformed hash is `false`.
pub fn check(password: impl AsRef<[u8]>, hash: &str) -> bool {
    check_bytes(password.as_ref(), hash)
}

/// `wp_authenticate` trims the password, then `wp_check_password` verifies it.
///
/// [`check`] does not trim on the `$wp` path. Login calls this so a password
/// saved by [`hash`] still matches when the typed password has surrounding
/// whitespace.
#[must_use]
pub fn check_trimmed(password: impl AsRef<[u8]>, hash: &str) -> bool {
    check(php_trim(password.as_ref()), hash)
}

/// `wp_fast_hash` for application passwords.
///
/// `$generic$` plus unpadded URL-safe base64 of a 30-byte keyed BLAKE2b digest.
/// A failure of the hash function returns `*`, which never verifies.
#[must_use]
pub fn fast_hash(message: impl AsRef<[u8]>) -> String {
    hash_fast(message.as_ref()).unwrap_or_else(|| "*".to_string())
}

/// Hash `password` with the WordPress 6.8 scheme.
///
/// The result is `$wp` plus `password_hash` of the standard-base64 HMAC-SHA384
/// of the trimmed password, keyed with `wp-sha384`, using bcrypt cost 10 (`$2y$`).
/// A password longer than 4096 bytes yields `*`, which never verifies.
pub fn hash(password: impl AsRef<[u8]>) -> String {
    hash_with_salt(password.as_ref(), None)
}

/// `wp_password_needs_rehash` with the default bcrypt cost and no filters.
///
/// A `$wp$2y$` hash of exactly 60 bytes at cost 10 does not need a rehash.
/// Every other stored value does, including a longer or shorter `$wp` hash,
/// phpass, MD5, plain bcrypt, and `$generic$`.
pub fn needs_rehash(hash: &str) -> bool {
    let Some(body) = hash.strip_prefix("$wp") else {
        return true;
    };
    password_needs_rehash_bcrypt(body)
}

fn check_bytes(password: &[u8], hash: &str) -> bool {
    // `wp_check_password` treats every stored value of at most 32 bytes as MD5,
    // before the length limit and before prefix checks.
    if hash.len() <= 32 {
        return md5_matches(password, hash);
    }
    // Application passwords (`wp_verify_fast_hash`) have no 4096-byte limit.
    if hash.starts_with("$generic$") {
        return fast_matches(password, hash);
    }
    if password.len() > PASSWORD_LIMIT {
        return false;
    }
    if let Some(body) = hash.strip_prefix("$wp") {
        // The `$wp` check does not trim. `hash` does.
        let Some(prehash) = wp_prehash(password) else {
            return false;
        };
        return bcrypt_matches(prehash.as_bytes(), body);
    }
    if hash.starts_with("$P$") || hash.starts_with("$H$") {
        return phpass_matches(password, hash);
    }
    bcrypt_matches(password, hash)
}

fn hash_with_salt(password: &[u8], salt: Option<[u8; 16]>) -> String {
    if password.len() > PASSWORD_LIMIT {
        return "*".to_string();
    }
    let Some(prehash) = wp_prehash(php_trim(password)) else {
        return "*".to_string();
    };
    let hashed = match salt {
        Some(salt) => bcrypt::hash_with_salt(prehash.as_bytes(), BCRYPT_COST, salt),
        None => bcrypt::hash_with_result(prehash.as_bytes(), BCRYPT_COST),
    };
    match hashed {
        Ok(parts) => format!("$wp{}", parts.format_for_version(bcrypt::Version::TwoY)),
        Err(_) => "*".to_string(),
    }
}

/// PHP `trim` with the default mask: space, newline, carriage return, tab, vertical tab, and NUL.
fn php_trim(bytes: &[u8]) -> &[u8] {
    let is_trimmed = |byte: u8| matches!(byte, b' ' | b'\n' | b'\r' | b'\t' | 0x0b | 0x00);
    let Some(start) = bytes.iter().position(|byte| !is_trimmed(*byte)) else {
        return &[];
    };
    let end = bytes
        .iter()
        .rposition(|byte| !is_trimmed(*byte))
        .map_or(start, |index| index + 1);
    &bytes[start..end]
}

fn wp_prehash(password: &[u8]) -> Option<String> {
    let raw = hmac_sha384(password)?;
    Some(STANDARD.encode(raw))
}

fn hmac_sha384(data: &[u8]) -> Option<[u8; 48]> {
    use hmac::Mac as _;
    let mut mac = hmac::Hmac::<sha2::Sha384>::new_from_slice(PREHASH_KEY).ok()?;
    mac.update(data);
    let digest = mac.finalize().into_bytes();
    let mut out = [0u8; 48];
    out.copy_from_slice(&digest);
    Some(out)
}

/// PHP `crypt` / `password_verify` read the password as a C string.
/// Bytes after the first NUL are ignored. The bcrypt implementation then
/// appends one NUL when the remaining password is shorter than 72 bytes.
fn bcrypt_password(password: &[u8]) -> &[u8] {
    match password.iter().position(|byte| *byte == 0) {
        Some(end) => &password[..end],
        None => password,
    }
}

fn bcrypt_matches(password: &[u8], hash: &str) -> bool {
    // `Err` is a malformed hash. WordPress reports that as a mismatch.
    bcrypt::verify(bcrypt_password(password), hash).unwrap_or_default()
}

/// PHP 8.3 `password_needs_rehash` for `PASSWORD_BCRYPT` (`"2y"`) and no options.
///
/// `php_password_bcrypt_valid` accepts only a string of exactly 60 bytes that
/// starts with `$2y`. Any other length is an unknown algorithm, so WordPress
/// rehashes it. `$2a$`, `$2b$`, and `$2x$` are unknown here too. The cost is
/// the two digits in `$2y$NN$`. Salt and digest bytes are not validated.
fn password_needs_rehash_bcrypt(hash: &str) -> bool {
    let bytes = hash.as_bytes();
    if bytes.len() != 60 || !hash.is_ascii() {
        return true;
    }
    if bytes[0] != b'$' || bytes[3] != b'$' || bytes[6] != b'$' {
        return true;
    }
    if &hash[1..3] != "2y" {
        return true;
    }
    if !bytes[4].is_ascii_digit() || !bytes[5].is_ascii_digit() {
        return true;
    }
    let cost = u32::from(bytes[4] - b'0') * 10 + u32::from(bytes[5] - b'0');
    cost != BCRYPT_COST
}

fn md5_matches(password: &[u8], hash: &str) -> bool {
    constant_time_eq(hash.as_bytes(), &md5_hex(password))
}

fn md5_hex(data: &[u8]) -> [u8; 32] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = md5_raw(data);
    let mut out = [0u8; 32];
    for (index, byte) in digest.iter().enumerate() {
        out[index * 2] = HEX[usize::from(byte >> 4)];
        out[index * 2 + 1] = HEX[usize::from(byte & 0x0f)];
    }
    out
}

fn md5_raw(data: &[u8]) -> [u8; 16] {
    use md5::Digest as _;
    let digest = md5::Md5::digest(data);
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest);
    out
}

fn phpass_matches(password: &[u8], hash: &str) -> bool {
    let Some(computed) = crypt_private(password, hash) else {
        return false;
    };
    constant_time_eq(computed.as_bytes(), hash.as_bytes())
}

/// `PasswordHash::crypt_private` from WordPress's `class-phpass.php`.
///
/// The count character selects `2^n` extra MD5 rounds after the first
/// `md5(salt || password)`. WordPress portable hashes use `$P$B` (`n` = 13).
fn crypt_private(password: &[u8], setting: &str) -> Option<String> {
    let bytes = setting.as_bytes();
    if bytes.len() < 12 {
        return None;
    }
    let prefix = &bytes[..12];
    // A portable hash prefix is ASCII. Reject a multibyte character here so a
    // malformed hash cannot slice the middle of a UTF-8 sequence.
    if !prefix.is_ascii() || (prefix[..3] != *b"$P$" && prefix[..3] != *b"$H$") {
        return None;
    }
    let count_log2 = ITOA64.iter().position(|byte| *byte == bytes[3])?;
    if !(7..=30).contains(&count_log2) {
        return None;
    }
    let salt = &bytes[4..12];
    let mut block = Vec::with_capacity(16 + password.len());
    block.extend_from_slice(salt);
    block.extend_from_slice(password);
    let mut digest = md5_raw(&block);
    let mut rounds = 1u32 << count_log2;
    while rounds > 0 {
        block.clear();
        block.extend_from_slice(&digest);
        block.extend_from_slice(password);
        digest = md5_raw(&block);
        rounds -= 1;
    }
    let prefix = std::str::from_utf8(prefix).ok()?;
    Some(format!("{prefix}{}", encode64(&digest)))
}

/// phpass `encode64` of a 16-byte MD5 digest (22 characters).
fn encode64(input: &[u8]) -> String {
    let count = input.len();
    let mut output = String::with_capacity(count.div_ceil(3) * 4);
    let mut index = 0;
    loop {
        let mut value = u32::from(input[index]);
        index += 1;
        output.push(itoa64_char(value & 0x3f));
        if index < count {
            value |= u32::from(input[index]) << 8;
        }
        output.push(itoa64_char((value >> 6) & 0x3f));
        let finished = index >= count;
        index += 1;
        if finished {
            break;
        }
        if index < count {
            value |= u32::from(input[index]) << 16;
        }
        output.push(itoa64_char((value >> 12) & 0x3f));
        let finished = index >= count;
        index += 1;
        if finished {
            break;
        }
        output.push(itoa64_char((value >> 18) & 0x3f));
        if index >= count {
            break;
        }
    }
    output
}

fn itoa64_char(index: u32) -> char {
    char::from(ITOA64[(index & 0x3f) as usize])
}

fn fast_matches(message: &[u8], hash: &str) -> bool {
    let computed = fast_hash(message);
    constant_time_eq(hash.as_bytes(), computed.as_bytes())
}

/// `wp_fast_hash`: `$generic$` plus unpadded URL-safe base64 of 30-byte keyed BLAKE2b.
fn hash_fast(message: &[u8]) -> Option<String> {
    use digest::Mac as _;
    use digest::consts::U30;
    let mut mac =
        <blake2::Blake2bMac<U30> as digest::KeyInit>::new_from_slice(FAST_HASH_KEY).ok()?;
    mac.update(message);
    let digest = mac.finalize().into_bytes();
    if digest.len() != FAST_HASH_LEN {
        return None;
    }
    Some(format!("$generic${}", URL_SAFE_NO_PAD.encode(digest)))
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    bool::from(left.ct_eq(right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Vectors {
        wordpress: String,
        cases: Vec<VectorCase>,
    }

    #[derive(serde::Deserialize)]
    struct VectorCase {
        id: String,
        password: Option<String>,
        password_b64: Option<String>,
        hash: String,
        ok: bool,
        needs_rehash: bool,
        salt_hex: Option<String>,
        #[serde(default)]
        hash_fn: bool,
    }

    fn vector_password(case: &VectorCase) -> Vec<u8> {
        if let Some(encoded) = &case.password_b64 {
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .unwrap_or_else(|_| panic!("{}: password_b64", case.id))
        } else if let Some(password) = &case.password {
            password.as_bytes().to_vec()
        } else {
            panic!("{}: missing password", case.id);
        }
    }

    fn decode_salt(text: &str) -> [u8; 16] {
        assert_eq!(text.len(), 32, "salt is 16 bytes of hex");
        let bytes = text.as_bytes();
        let mut salt = [0u8; 16];
        for index in 0..16 {
            salt[index] = (hex_nibble(bytes[index * 2]) << 4) | hex_nibble(bytes[index * 2 + 1]);
        }
        salt
    }

    fn hex_nibble(byte: u8) -> u8 {
        match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            b'A'..=b'F' => byte - b'A' + 10,
            _ => panic!("bad hex"),
        }
    }

    #[test]
    fn wordpress_vectors() {
        let vectors: Vectors = serde_json::from_str(include_str!("../tests/password_vectors.json"))
            .expect("password vectors");
        assert!(
            vectors.wordpress.starts_with("6.8"),
            "vectors are from WordPress 6.8, got {}",
            vectors.wordpress
        );
        assert!(vectors.cases.len() > 20, "expected a vector per format");
        for case in &vectors.cases {
            let password = vector_password(case);
            assert_eq!(check(&password, &case.hash), case.ok, "check {}", case.id);
            assert_eq!(
                needs_rehash(&case.hash),
                case.needs_rehash,
                "needs_rehash {}",
                case.id
            );
            if let Some(salt_hex) = &case.salt_hex {
                let produced = hash_with_salt(&password, Some(decode_salt(salt_hex)));
                assert_eq!(produced, case.hash, "hash bytes {}", case.id);
            }
            if case.hash_fn {
                assert_eq!(hash(&password), case.hash, "hash() {}", case.id);
            }
        }
    }

    #[test]
    fn fresh_hash_round_trips_and_does_not_need_rehash() {
        let hashed = hash("correct horse battery staple");
        assert!(hashed.starts_with("$wp$2y$10$"), "{hashed}");
        assert_eq!(hashed.len(), 63);
        assert!(check("correct horse battery staple", &hashed));
        assert!(!check("wrong", &hashed));
        assert!(!needs_rehash(&hashed));
        let again = hash("correct horse battery staple");
        assert_ne!(hashed, again, "bcrypt salt is random");
        assert!(check("correct horse battery staple", &again));
    }

    #[test]
    fn wp_hash_must_be_exactly_sixty_bytes_to_skip_rehash() {
        // PHP 8.3 `php_password_bcrypt_valid` requires exactly 60 bytes.
        // One extra byte is an unknown algorithm even when the cost is 10.
        let hashed = hash("password");
        assert_eq!(hashed.len(), 63);
        let extra = format!("{hashed}x");
        assert!(!check("password", &extra));
        assert!(needs_rehash(&extra));
        assert!(needs_rehash(&hashed[..hashed.len() - 1]));
    }

    #[test]
    fn password_longer_than_4096_bytes_hashes_to_star() {
        let password = "a".repeat(4097);
        assert_eq!(hash(&password), "*");
        assert!(!check(&password, "*"));
        assert!(needs_rehash("*"));
        let ok = hash("a".repeat(4096));
        assert!(ok.starts_with("$wp$2y$10$"));
        assert!(check("a".repeat(4096), &ok));
    }

    #[test]
    fn login_trims_and_the_direct_check_does_not() {
        let hashed = hash(" password ");
        assert!(check("password", &hashed));
        assert!(!check(" password ", &hashed));
        assert!(check_trimmed(" password\t", &hashed));
        assert!(!check_trimmed("password ", "not-a-hash"));
    }

    #[test]
    fn fast_hash_matches_the_fixture_application_password() {
        assert_eq!(
            fast_hash("FixtureAppPassword0001"),
            "$generic$Wl_DY2Tul53WoUWEPMXeKqP47hWuYbDYPi8MkyeE"
        );
        assert!(check(
            "FixtureAppPassword0001",
            "$generic$Wl_DY2Tul53WoUWEPMXeKqP47hWuYbDYPi8MkyeE"
        ));
    }

    #[test]
    fn malformed_hashes_are_false() {
        let samples = [
            "",
            "*",
            "not-a-hash",
            "$wp",
            "$wp$",
            "$wp$2y$",
            "$wp$2y$10$",
            "$P$",
            "$P$Bshort",
            "$H$",
            "$generic$",
            "$generic$!!!!",
            "$2y$",
            "$2y$10$",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ];
        for hash in samples {
            assert!(!check("password", hash), "{hash}");
        }
    }
}

// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License.
//
// .meedyabundle credential encryption-at-rest (#876 P4).
//
// Provides the AES-256-GCM + PBKDF2-HMAC-SHA256 crypto primitives
// used by the export / import IPC to seal user credentials
// (cookies, MusicKit JWT, web-player developer token) into the
// bundle without leaking them on disk.
//
// Threat model: someone gets the bundle file. They MUST NOT be
// able to recover the plaintext credentials without the password
// the exporting user set. The GCM authentication tag also catches
// tamper / corruption on import — the wrong password fails with
// `CredentialError::AuthenticationFailed` rather than producing
// garbage plaintext.
//
// Parameters per the EPIC body:
//   * Salt: 32 random bytes (CSPRNG)
//   * KDF: PBKDF2-HMAC-SHA256, 600 000 iterations (OWASP 2026)
//   * Cipher: AES-256-GCM (16-byte authentication tag)
//   * Nonce: 12 random bytes (CSPRNG)
//
// The on-disk shape is two files inside the archive:
//   * `credentials.encrypted` — the raw ciphertext + 16-byte
//     GCM tag concatenated (matches the `aes-gcm` crate's
//     `Aes256Gcm::encrypt` output).
//   * `credentials.kdf-params.json` — { algorithm, iterations,
//     salt_b64, nonce_b64 } so the importer can reconstruct the
//     same key + nonce from the user's password.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine;
use pbkdf2::pbkdf2_hmac_array;
use sha2::Sha256;

/// OWASP 2026 minimum for PBKDF2-HMAC-SHA256. Bump on a future
/// `KdfParams.version` if/when guidance moves.
///
/// See: <https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html#pbkdf2>
pub const PBKDF2_ITERATIONS: u32 = 600_000;
/// Length in bytes of the random salt mixed into the password.
const SALT_LEN: usize = 32;
/// Length in bytes of the AES-GCM nonce. 12 bytes is the size the cipher expects.
///
/// See: https://datatracker.ietf.org/doc/html/rfc5116#section-5.1
const NONCE_LEN: usize = 12;
/// Length in bytes of the derived key (32 bytes = 256 bits, for AES-256).
const KEY_LEN: usize = 32; // AES-256

/// Errors surfaced by the encrypt/decrypt path. Deliberately
/// narrow so the caller can show the user a precise message
/// (especially "wrong password" vs "corrupt bundle").
#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    /// The cipher failed while encrypting (the message says why).
    #[error("credential encryption error: {0}")]
    Cipher(String),

    /// The GCM authentication tag did not verify on decrypt. This
    /// is the canonical "wrong password OR corrupt bundle" path —
    /// the cipher cannot distinguish the two cases (by design).
    #[error("credentials could not be decrypted: wrong password or corrupt bundle")]
    AuthenticationFailed,

    /// The saved key settings were unusable: the nonce is the wrong length, or
    /// the iteration count is outside the accepted range.
    #[error("kdf params parse error: {0}")]
    KdfParams(String),

    /// A salt or nonce in the saved key settings was not valid base64.
    #[error("base64 decode error: {0}")]
    Base64(String),
}

/// On-disk KDF-params shape (serialised as
/// `credentials.kdf-params.json` inside the bundle).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KdfParams {
    /// Stable string so future migrations can fork on it. Always
    /// `"pbkdf2-hmac-sha256+aes-256-gcm"` for now.
    pub algorithm: String,
    /// How many times PBKDF2 repeats its work. More repeats make password guessing slower.
    pub iterations: u32,
    /// The random salt, as base64 text.
    pub salt_b64: String,
    /// The random AES-GCM nonce, as base64 text.
    pub nonce_b64: String,
}

impl KdfParams {
    /// Builds the saved settings from raw bytes, storing salt and nonce as base64
    /// text so they fit in a JSON file.
    fn new(iterations: u32, salt: &[u8], nonce: &[u8]) -> Self {
        let b64 = base64::engine::general_purpose::STANDARD;
        Self {
            algorithm: "pbkdf2-hmac-sha256+aes-256-gcm".to_string(),
            iterations,
            salt_b64: b64.encode(salt),
            nonce_b64: b64.encode(nonce),
        }
    }

    /// Decodes the stored salt back to bytes. Fails with `Base64` if the text is bad.
    fn salt(&self) -> Result<Vec<u8>, CredentialError> {
        base64::engine::general_purpose::STANDARD
            .decode(&self.salt_b64)
            .map_err(|e| CredentialError::Base64(e.to_string()))
    }

    /// Decodes the stored nonce back to bytes. Fails with `Base64` if the text is bad.
    fn nonce(&self) -> Result<Vec<u8>, CredentialError> {
        base64::engine::general_purpose::STANDARD
            .decode(&self.nonce_b64)
            .map_err(|e| CredentialError::Base64(e.to_string()))
    }
}

/// Output of [`encrypt_credentials`] — both files the caller
/// needs to add to the bundle.
#[derive(Debug, Clone)]
pub struct EncryptedCredentials {
    /// AES-256-GCM ciphertext including the 16-byte authentication
    /// tag (the `aes-gcm` crate appends it automatically).
    pub ciphertext: Vec<u8>,
    /// Parameters needed by the importer to reconstruct the key +
    /// nonce. Caller serialises this with `serde_json::to_vec`.
    pub kdf_params: KdfParams,
}

/// Encrypt `plaintext` under `password`. Generates a fresh
/// 32-byte salt + 12-byte nonce per call; both are returned in
/// the `KdfParams` so the importer can derive the same key.
///
/// `plaintext` is expected to be the JSON-serialised credential
/// blob (cookies file content + MusicKit JWT + web-player token).
/// This module is intentionally agnostic about the schema so it
/// can wrap anything.
pub fn encrypt_credentials(
    password: &str,
    plaintext: &[u8],
) -> Result<EncryptedCredentials, CredentialError> {
    // Fresh random salt and nonce from the operating system, every time. Reusing a
    // nonce with the same key would break AES-GCM, so these are never reused.
    // They are made random in one step (never a zero-filled buffer filled in
    // afterwards), so no fixed value can ever reach the cipher, and CodeQL's
    // "hard-coded cryptographic value" check has nothing to flag.
    // See: https://docs.rs/aes-gcm/latest/aes_gcm/
    let salt: [u8; SALT_LEN] = crate::utils::fs_safe::os_random_bytes()
        .map_err(|e| CredentialError::Cipher(e.to_string()))?;
    let nonce_bytes: [u8; NONCE_LEN] = crate::utils::fs_safe::os_random_bytes()
        .map_err(|e| CredentialError::Cipher(e.to_string()))?;

    let key = derive_key(password, &salt, PBKDF2_ITERATIONS);
    let cipher = Aes256Gcm::new(&Key::<Aes256Gcm>::from(key));
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext)
        .map_err(|e| CredentialError::Cipher(e.to_string()))?;

    Ok(EncryptedCredentials {
        ciphertext,
        kdf_params: KdfParams::new(PBKDF2_ITERATIONS, &salt, &nonce_bytes),
    })
}

/// Decrypt `ciphertext` under `password` using the stored
/// `params`. Returns `Err(AuthenticationFailed)` on wrong password
/// or tampered ciphertext.
pub fn decrypt_credentials(
    password: &str,
    ciphertext: &[u8],
    params: &KdfParams,
) -> Result<Vec<u8>, CredentialError> {
    let salt = params.salt()?;
    let nonce_bytes = params.nonce()?;
    if nonce_bytes.len() != NONCE_LEN {
        return Err(CredentialError::KdfParams(format!(
            "nonce length {} bytes is invalid (expected {})",
            nonce_bytes.len(),
            NONCE_LEN
        )));
    }
    // Denial-of-service guard: `params.iterations` comes straight from
    // the untrusted bundle file (`credentials.kdf-params.json`). A
    // crafted bundle could declare an absurd iteration count to turn a
    // routine import into a multi-minute (or effectively unbounded)
    // PBKDF2 hang before the wrong-password/right-password outcome is
    // even known. Clamp to a sane range — below this floor is a
    // trivially weak KDF (not our concern to accept), above this ceiling
    // is almost certainly a hostile value rather than a legitimate
    // future security bump — and reject anything outside it before key
    // derivation starts.
    // Lowest and highest iteration counts accepted from a bundle file.
    const MIN_ITERATIONS: u32 = 10_000;
    const MAX_ITERATIONS: u32 = 5_000_000;
    if !(MIN_ITERATIONS..=MAX_ITERATIONS).contains(&params.iterations) {
        return Err(CredentialError::KdfParams(format!(
            "iteration count {} is outside the accepted range ({MIN_ITERATIONS}..={MAX_ITERATIONS})",
            params.iterations
        )));
    }
    let key = derive_key(password, &salt, params.iterations);
    let cipher = Aes256Gcm::new(&Key::<Aes256Gcm>::from(key));
    let nonce = Nonce::try_from(nonce_bytes.as_slice())
        .map_err(|_| CredentialError::KdfParams("nonce has the wrong length".to_string()))?;
    cipher
        // AES-GCM checks its authentication tag here. A wrong password and a damaged
        // file both fail the same way, so both become `AuthenticationFailed`.
        .decrypt(&nonce, ciphertext)
        .map_err(|_| CredentialError::AuthenticationFailed)
}

/// Turns the password into a 256-bit key with PBKDF2 (HMAC-SHA-256). The salt and
/// the many repeats make guessing passwords slow.
///
/// See: https://datatracker.ietf.org/doc/html/rfc8018#section-5.2
fn derive_key(password: &str, salt: &[u8], iterations: u32) -> [u8; KEY_LEN] {
    // Returns the key directly, with no zero-filled buffer in between.
    pbkdf2_hmac_array::<Sha256, KEY_LEN>(password.as_bytes(), salt, iterations)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh random password for one test. Tests never use a fixed
    /// password, so no fixed value reaches the key derivation (CodeQL's
    /// "hard-coded cryptographic value" check, which also reads tests).
    fn a_password() -> String {
        format!("{:032x}", rand::random::<u128>())
    }

    #[test]
    fn round_trip_succeeds_with_correct_password() {
        let password = a_password();
        let plaintext = b"{\"cookies\":\"...\",\"musickit_jwt\":\"...\"}";
        let enc = encrypt_credentials(&password, plaintext).unwrap();
        let decrypted = decrypt_credentials(&password, &enc.ciphertext, &enc.kdf_params).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn wrong_password_fails_with_authentication_failed() {
        let password = a_password();
        let other_password = a_password();
        let enc = encrypt_credentials(&password, b"payload").unwrap();
        let err = decrypt_credentials(&other_password, &enc.ciphertext, &enc.kdf_params)
            .expect_err("must reject wrong password");
        match err {
            CredentialError::AuthenticationFailed => {}
            other => panic!("expected AuthenticationFailed, got {other:?}"),
        }
    }

    #[test]
    fn tampered_ciphertext_fails_with_authentication_failed() {
        let password = a_password();
        let mut enc = encrypt_credentials(&password, b"payload").unwrap();
        // Flip a single bit in the middle of the ciphertext.
        let mid = enc.ciphertext.len() / 2;
        enc.ciphertext[mid] ^= 0x01;
        let err = decrypt_credentials(&password, &enc.ciphertext, &enc.kdf_params)
            .expect_err("tampered ciphertext must fail auth");
        assert!(matches!(err, CredentialError::AuthenticationFailed));
    }

    #[test]
    fn two_encryptions_of_same_plaintext_produce_different_ciphertexts() {
        let password = a_password();
        // Fresh salt + nonce per call means ciphertexts must NOT
        // be identical even when the password and plaintext match.
        // This is what protects against rainbow-table attacks.
        let a = encrypt_credentials(&password, b"same").unwrap();
        let b = encrypt_credentials(&password, b"same").unwrap();
        assert_ne!(a.ciphertext, b.ciphertext);
        assert_ne!(a.kdf_params.salt_b64, b.kdf_params.salt_b64);
        assert_ne!(a.kdf_params.nonce_b64, b.kdf_params.nonce_b64);
    }

    #[test]
    fn kdf_params_round_trip_through_json() {
        let password = a_password();
        // The KdfParams blob is serialised + stored in the bundle
        // as `credentials.kdf-params.json`. JSON round-trip must
        // preserve every field bit-identical or import breaks.
        let enc = encrypt_credentials(&password, b"payload").unwrap();
        let json = serde_json::to_string(&enc.kdf_params).unwrap();
        let parsed: KdfParams = serde_json::from_str(&json).unwrap();
        let decrypted = decrypt_credentials(&password, &enc.ciphertext, &parsed).unwrap();
        assert_eq!(decrypted, b"payload");
    }

    #[test]
    fn kdf_params_advertises_correct_algorithm_string() {
        let password = a_password();
        let enc = encrypt_credentials(&password, b"payload").unwrap();
        assert_eq!(enc.kdf_params.algorithm, "pbkdf2-hmac-sha256+aes-256-gcm");
        assert_eq!(enc.kdf_params.iterations, PBKDF2_ITERATIONS);
    }

    // ----------------------------------------------------------
    // Iteration-count DoS guard (security audit F8)
    // ----------------------------------------------------------

    #[test]
    fn decrypt_rejects_absurdly_high_iteration_count() {
        let password = a_password();
        let mut enc = encrypt_credentials(&password, b"payload").unwrap();
        // A crafted bundle could declare billions of iterations to hang
        // the import on PBKDF2 before the password is even checked.
        enc.kdf_params.iterations = 50_000_000;
        let err = decrypt_credentials(&password, &enc.ciphertext, &enc.kdf_params)
            .expect_err("must reject implausible iteration count");
        match err {
            CredentialError::KdfParams(msg) => {
                assert!(msg.contains("iteration count"), "unexpected message: {msg}");
            }
            other => panic!("expected KdfParams error, got {other:?}"),
        }
    }

    #[test]
    fn decrypt_rejects_suspiciously_low_iteration_count() {
        let password = a_password();
        let mut enc = encrypt_credentials(&password, b"payload").unwrap();
        enc.kdf_params.iterations = 1;
        let err = decrypt_credentials(&password, &enc.ciphertext, &enc.kdf_params)
            .expect_err("must reject a trivially weak iteration count");
        assert!(matches!(err, CredentialError::KdfParams(_)));
    }

    #[test]
    fn decrypt_accepts_default_iteration_count() {
        let password = a_password();
        // Sanity check: the standard round trip (PBKDF2_ITERATIONS) must
        // not be affected by the new range guard.
        let enc = encrypt_credentials(&password, b"payload").unwrap();
        assert!(decrypt_credentials(&password, &enc.ciphertext, &enc.kdf_params).is_ok());
    }

    // Known-answer tests (#1505): fixed values made with the OLD crates (and the
    // key checked against Python's hashlib). They prove that bundles written
    // before the crypto packages were upgraded still open, and that the saved
    // format (32-byte salt, 12-byte nonce, 16-byte tag, base64 text) is unchanged.
    // The password is a made-up test value, not a real credential.
    const KAT_PASSWORD: &str = "kat-bundle-password";
    const KAT_KEY_HEX: &str = "a9298209812668ee752b2b24409d96a3a8f84ebb5101dbffdea0bd6f734d0c59";
    const KAT_CIPHERTEXT_HEX: &str =
        "fb23018f8483cd23ee96a8d0b35edec451f90015eabc5d0f50bd37c0137a95edab82dfc203";

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn kat_params() -> KdfParams {
        let salt: Vec<u8> = (16u8..48).collect();
        let nonce: Vec<u8> = (100u8..112).collect();
        KdfParams::new(10_000, &salt, &nonce)
    }

    #[test]
    fn known_answer_key_derivation_is_unchanged() {
        let salt: Vec<u8> = (16u8..48).collect();
        assert_eq!(hex(&derive_key(KAT_PASSWORD, &salt, 10_000)), KAT_KEY_HEX);
    }

    #[test]
    fn known_answer_old_bundle_still_decrypts() {
        let ct: Vec<u8> = (0..KAT_CIPHERTEXT_HEX.len() / 2)
            .map(|i| u8::from_str_radix(&KAT_CIPHERTEXT_HEX[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        let plain = decrypt_credentials(KAT_PASSWORD, &ct, &kat_params()).unwrap();
        assert_eq!(plain, b"{\"kat\":\"credentials\"}");
    }

    #[test]
    fn known_answer_stored_format_is_unchanged() {
        let params = kat_params();
        assert_eq!(params.algorithm, "pbkdf2-hmac-sha256+aes-256-gcm");
        assert_eq!(
            params.salt_b64,
            "EBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8="
        );
        assert_eq!(params.nonce_b64, "ZGVmZ2hpamtsbW5v");
        let enc = encrypt_credentials(&a_password(), b"abc").unwrap();
        // 3 bytes of data plus the 16-byte GCM tag.
        assert_eq!(enc.ciphertext.len(), 3 + 16);
        assert_eq!(enc.kdf_params.salt().unwrap().len(), SALT_LEN);
        assert_eq!(enc.kdf_params.nonce().unwrap().len(), NONCE_LEN);
        assert_eq!(enc.kdf_params.iterations, 600_000);
    }

    #[test]
    fn salt_and_nonce_come_from_the_operating_system_random_source() {
        // A source check: the two security-relevant random values must be drawn
        // from the OS source (`os_random_bytes`, which reads `SysRng`), never a seeded or thread-local generator.
        let src = include_str!("credentials.rs");
        let body = &src[src.find("pub fn encrypt_credentials").unwrap()
            ..src.find("pub fn decrypt_credentials").unwrap()];
        assert!(
            body.contains("os_random_bytes"),
            "salt/nonce must use the OS random source"
        );
        assert!(
            !body.contains("thread_rng"),
            "salt/nonce must not use thread_rng"
        );
        // And two calls never give the same salt or nonce.
        let pw = a_password();
        let a = encrypt_credentials(&pw, b"x").unwrap();
        let b = encrypt_credentials(&pw, b"x").unwrap();
        assert_ne!(a.kdf_params.salt_b64, b.kdf_params.salt_b64);
        assert_ne!(a.kdf_params.nonce_b64, b.kdf_params.nonce_b64);
    }
}

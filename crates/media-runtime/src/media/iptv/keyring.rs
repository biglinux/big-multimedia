//! Secret Service boundary using the system libsecret `secret-tool` utility.
//!
//! All functions block and belong in a worker. The helper receives secrets only
//! on stdin, never argv/attributes. It may prompt to unlock the default collection.
//! A missing helper, locked service, declined prompt, timeout or missing referenced
//! item is an error; no case authorizes writing plaintext instead.
use std::io;
use std::time::Duration;

use big_os_kit::subprocess::BigSubprocessSpec;

/// Limit below secret-tool's 8192-byte stdin buffer.
const MAX_SECRET_BYTES: usize = 7900;
/// Where passwords are kept; the tests keep them in memory.
pub trait Vault {
    /// Store one immutable item under a fresh [`big_os_kit::random::random_hex_id`].
    ///
    /// # Errors
    ///
    /// The keyring refuses or cannot be reached.
    fn store(&self, id: &str, value: &[u8]) -> io::Result<()>;
    /// Retrieve exactly the referenced item. Absence is not a plaintext fallback.
    ///
    /// # Errors
    ///
    /// The item is absent, or the keyring refuses or cannot be reached.
    fn lookup(&self, id: &str) -> io::Result<Vec<u8>>;
    /// Remove only the referenced item, no other of this program.
    ///
    /// # Errors
    ///
    /// The keyring refuses or cannot be reached.
    fn clear(&self, id: &str) -> io::Result<()>;
}
/// The system's Secret Service, through `secret-tool`.
pub struct SecretService;

/// The `scope` attribute of the IPTV providers' items.
const SCOPE: &str = "iptv";
/// The label the keyring shows for them.
const LABEL: &str = "Big Multimedia IPTV provider";

/// Whether `id` is one [`big_os_kit::random::random_hex_id`] made.
fn is_item_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
/// Whether `secret-tool` takes `value` whole and gives the same text back.
fn is_storable(value: &[u8]) -> bool {
    !value.is_empty()
        && value.len() <= MAX_SECRET_BYTES
        && std::str::from_utf8(value).is_ok()
        && !value.contains(&0)
}
/// How long one operation may take: the keyring may ask for its password first.
const PROMPT_TIMEOUT: Duration = Duration::from_mins(2);

/// Run `secret-tool` on the item `id`, with `input` on its stdin.
fn run(verb: &str, id: &str, input: Option<&[u8]>) -> io::Result<Vec<u8>> {
    if !is_item_id(id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid owned secret reference",
        ));
    }
    if input.is_some_and(|value| !is_storable(value)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "credential payload exceeds Secret Service limits",
        ));
    }
    let mut arguments = vec![verb.to_owned()];
    if verb == "store" {
        arguments.extend([format!("--label={LABEL}"), "--collection=default".into()]);
    }
    arguments.extend([
        "application".into(),
        "big-multimedia".into(),
        "scope".into(),
        SCOPE.into(),
        "item".into(),
        id.into(),
    ]);
    let builder = BigSubprocessSpec::builder()
        .program("secret-tool")
        .args(arguments)
        .timeout(PROMPT_TIMEOUT);
    let result = if let Some(value) = input {
        builder.stdin(value.to_vec()).build().run()
    } else {
        builder.build().run()
    };
    // Never expose stdout/stderr or the formatted subprocess
    // error: provider diagnostics are not guaranteed to redact secrets.
    let result = result.map_err(|_| {
        io::Error::other("Secret Service operation unavailable, cancelled or not confirmed")
    })?;
    if !result.status.success() {
        return Err(io::Error::other(
            "Secret Service item unavailable; unlock the keyring and retry",
        ));
    }
    if result.stdout.len() > MAX_SECRET_BYTES {
        return Err(io::Error::other("Secret Service response is too large"));
    }
    Ok(result.stdout)
}

impl Vault for SecretService {
    fn store(&self, id: &str, value: &[u8]) -> io::Result<()> {
        run("store", id, Some(value)).map(|_| ())
    }
    fn lookup(&self, id: &str) -> io::Result<Vec<u8>> {
        run("lookup", id, None)
    }
    fn clear(&self, id: &str) -> io::Result<()> {
        run("clear", id, None).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_ids_are_refused() {
        let id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        assert!(is_item_id(id));
        assert!(!is_item_id(&id[1..]));
        assert!(!is_item_id(&id.replace('a', "g")));
    }

    #[test]
    fn oversized_or_binary_secrets_are_refused() {
        assert!(is_storable(&[b'a'; MAX_SECRET_BYTES]));
        assert!(!is_storable(&[b'a'; MAX_SECRET_BYTES + 1]));
        for value in [&b""[..], b"a\0b", b"\xff"] {
            assert!(!is_storable(value), "{value:?}");
        }
    }

    /// `secret-tool` reaches whatever Secret Service the session bus offers:
    /// run it only on a private bus with a throwaway keyring (docs/testing.md).
    #[test]
    #[ignore = "needs a private D-Bus session with a throwaway Secret Service"]
    fn secret_service_round_trip() {
        assert_eq!(
            std::env::var("BIG_MEDIA_TEST_KEYRING_ISOLATED").as_deref(),
            Ok("1"),
            "refusing to touch a keyring not made for this test"
        );
        let id = big_os_kit::random::random_hex_id().unwrap();
        let secret = "https://h/get.php?username=ana&password=s3cret";
        SecretService.store(&id, secret.as_bytes()).unwrap();
        assert_eq!(SecretService.lookup(&id).unwrap(), secret.as_bytes());
        SecretService.clear(&id).unwrap();
        assert!(SecretService.lookup(&id).is_err());
    }
}

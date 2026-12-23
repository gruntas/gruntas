//! The add link's fragment (the onboarding-link spec, D7, D21): what the new
//! machine (B) prints and opens, `https://gruntas.com/add#<route>-<code>-<key>`.
//!
//! - `<route>` names B's keyless pairing request at the registry: 13
//!   symbols of base32, 65 random bits, which B draws itself. The registry
//!   sees it (the page fetches the request by it), never the rest.
//! - `<code>` is B's pairing code ([`PairingCode`]), the SPAKE2 password the
//!   machine that adds B runs the pairing with. Lowercase here.
//! - `<key>` is [`key_hash`] of B's device and signing keys: 16 symbols,
//!   80 bits. The `AddMachine` act covers it, and the adding machine aborts
//!   unless the keys B's pairing MAC covers hash to it.
//!
//! A fragment never reaches a server, so the code and the key hash travel
//! only from B's screen to the person's browser. All three parts use
//! lowercase symbols with no `-`, so the dash only ever separates them.
//!
//! The vectors every implementation reads alike are
//! `tests/fixtures/add_link_wire.json`, with the registry's wire shapes for
//! the request, its claim, B's mailbox and the browser's restore blob.

use crate::e2e::{self, DevicePublic, SigningPublic};
use crate::pairing::{ALPHABET as CODE_ALPHABET, CODE_LEN, PairingCode};
use zeroize::Zeroizing;

/// Crockford's base32, lowercase: no `i l o u`.
pub const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
/// 13 symbols: 65 bits, at least the spec's 64.
pub const ROUTE_LEN: usize = 13;
/// 16 symbols: the first 80 bits of the key's labelled hash.
pub const KEY_HASH_LEN: usize = 16;
/// The one link anyone is shown (D8): a bare redirect to the key origin's
/// `/add`, carrying the fragment, which no server sees.
pub const LINK_BASE: &str = "https://gruntas.com/add";
/// The label [`key_hash`] hashes B's keys under.
pub const LABEL_ADD_LINK_KEY_V1: &[u8] = b"gruntas/add-link-key/v1";

fn in_alphabet(s: &str, len: usize, alphabet: &[u8]) -> bool {
    s.len() == len && s.bytes().all(|b| alphabet.contains(&b))
}

/// A keyless pairing request's route: what the page fetches it by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route(String);

impl Route {
    /// A new route from the platform's random source: each symbol one
    /// random byte's low five bits, so every symbol is equally likely.
    pub fn generate() -> Route {
        let bytes: [u8; ROUTE_LEN] = e2e::random();
        Route(
            bytes
                .iter()
                .map(|b| ALPHABET[usize::from(b & 31)] as char)
                .collect(),
        )
    }

    /// Exactly 13 symbols of [`ALPHABET`], lowercase; anything else is refused.
    pub fn parse(s: &str) -> Option<Route> {
        in_alphabet(s, ROUTE_LEN, ALPHABET).then(|| Route(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// B's keys, hashed short enough for a link and long enough that nobody
/// makes other keys to match (80 bits).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyHash(String);

impl KeyHash {
    /// Exactly 16 symbols of [`ALPHABET`], lowercase.
    pub fn parse(s: &str) -> Option<KeyHash> {
        in_alphabet(s, KEY_HASH_LEN, ALPHABET).then(|| KeyHash(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for KeyHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The hash of a device's keys, as the link and the `AddMachine` act carry
/// it: SHA-256 under [`LABEL_ADD_LINK_KEY_V1`] over the device key and the
/// signing key, 32 bytes each; its first 10 bytes in [`ALPHABET`], five
/// bits a symbol, most significant first.
pub fn key_hash(device: &DevicePublic, signing: &SigningPublic) -> KeyHash {
    let mut keys = [0u8; 64];
    keys[..32].copy_from_slice(&device.0);
    keys[32..].copy_from_slice(&signing.0);
    let h = e2e::labelled_hash(LABEL_ADD_LINK_KEY_V1, &keys);
    let bits = h[..10]
        .iter()
        .fold(0u128, |acc, b| acc << 8 | u128::from(*b));
    KeyHash(
        (0..KEY_HASH_LEN)
            .rev()
            .map(|i| ALPHABET[((bits >> (5 * i)) & 31) as usize] as char)
            .collect(),
    )
}

/// A link's fragment, read. Holds the code, so it is neither `Clone` nor
/// shown by `Debug`.
pub struct Fragment {
    pub route: Route,
    pub code: PairingCode,
    pub key_hash: KeyHash,
}

impl Fragment {
    /// `<route>-<code>-<key>`, with or without the leading `#`. Each part is
    /// held to its exact length and lowercase alphabet: a fragment is
    /// machine-made, so anything else is not one of B's.
    pub fn parse(s: &str) -> Option<Fragment> {
        let s = s.strip_prefix('#').unwrap_or(s);
        let mut parts = s.split('-');
        let (route, code, key) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let lower: Vec<u8> = CODE_ALPHABET.iter().map(u8::to_ascii_lowercase).collect();
        if !in_alphabet(code, CODE_LEN, &lower) {
            return None;
        }
        Some(Fragment {
            route: Route::parse(route)?,
            code: PairingCode::parse(code)?,
            key_hash: KeyHash::parse(key)?,
        })
    }
}

impl std::fmt::Debug for Fragment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Fragment {{ route: {}, code: …, key_hash: {} }}",
            self.route, self.key_hash
        )
    }
}

/// The fragment B prints, without the `#`. Wiped when dropped: it holds
/// the code.
pub fn fragment(route: &Route, code: &PairingCode, key_hash: &KeyHash) -> Zeroizing<String> {
    let mut s = Zeroizing::new(String::with_capacity(
        ROUTE_LEN + CODE_LEN + KEY_HASH_LEN + 2,
    ));
    s.push_str(route.as_str());
    s.push('-');
    s.extend(
        code.as_bytes()
            .iter()
            .map(|b| b.to_ascii_lowercase() as char),
    );
    s.push('-');
    s.push_str(key_hash.as_str());
    s
}

/// The whole link: [`LINK_BASE`], `#`, the fragment.
pub fn link(route: &Route, code: &PairingCode, key_hash: &KeyHash) -> Zeroizing<String> {
    let fragment = fragment(route, code, key_hash);
    let mut s = Zeroizing::new(String::with_capacity(LINK_BASE.len() + 1 + fragment.len()));
    s.push_str(LINK_BASE);
    s.push('#');
    s.push_str(&fragment);
    s
}

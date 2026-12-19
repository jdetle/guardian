//! A small ULID type: 26 Crockford base32 chars that sort by time.
//! We don't pull in a ulid crate. We just check the format when parsing, so
//! every signal_id is well-formed.

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Crockford base32 alphabet (uppercase only, valid chars).
const CROCKFORD: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const ULID_LEN: usize = 26;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ulid(String);

#[derive(Debug, Error)]
pub enum UlidError {
    #[error("ULID must be exactly 26 characters, got {0}")]
    BadLength(usize),
    #[error("ULID contains invalid character '{0}' at position {1}")]
    InvalidChar(char, usize),
    #[error("ULID is larger than 128 bits (first character must be 0-7)")]
    Overflow,
}

impl Ulid {
    pub fn new(s: impl Into<String>) -> Result<Self, UlidError> {
        let s = s.into().to_ascii_uppercase();
        if s.len() != ULID_LEN {
            return Err(UlidError::BadLength(s.len()));
        }
        // Check bytes, not chars: `ch as u8` used to turn `Ł` (U+0141) into
        // `A`, so non-ASCII strings slipped through.
        for (i, &b) in s.as_bytes().iter().enumerate() {
            if !CROCKFORD.contains(&b) {
                let ch = s[i..].chars().next().unwrap_or('?');
                return Err(UlidError::InvalidChar(ch, i));
            }
        }
        // 26 base32 chars hold 130 bits; a ULID is 128, so the first char
        // can only be 0-7.
        if s.as_bytes()[0] > b'7' {
            return Err(UlidError::Overflow);
        }
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Make a new ULID from the current time plus random bits.
    ///
    /// The randomness doesn't need to be cryptographic, but ids must be unique
    /// within a process. `signal_id` is the Postgres dedup key, so two equal
    /// ids in the same millisecond means one envelope is silently dropped.
    /// To avoid that, a process-wide counter is mixed into the seed, so each
    /// call gets a different random stream even when a loop makes several ids
    /// in the same millisecond.
    ///
    /// (An older seed used only the stack address and the millisecond. In a
    /// tight loop both stay the same, so the ids matched. The sentinel's
    /// uptime batch lost 3 of its 4 checks per run because of this.)
    pub fn generate() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        static SEQUENCE: AtomicU64 = AtomicU64::new(0);

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let ts_ms = now.as_millis() as u64;

        // 10 chars of timestamp (48 bits), 16 chars of randomness (80 bits)
        let mut bytes = [0u8; 16];
        // Timestamp: top 48 bits
        bytes[0] = ((ts_ms >> 40) & 0xFF) as u8;
        bytes[1] = ((ts_ms >> 32) & 0xFF) as u8;
        bytes[2] = ((ts_ms >> 24) & 0xFF) as u8;
        bytes[3] = ((ts_ms >> 16) & 0xFF) as u8;
        bytes[4] = ((ts_ms >> 8) & 0xFF) as u8;
        bytes[5] = (ts_ms & 0xFF) as u8;
        // Random part: the other 10 bytes, from a simple generator. Its seed
        // is unique per call (the counter) and differs between processes
        // (sub-ms nanos plus the randomized stack address).
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let seed = ts_ms
            ^ (now.subsec_nanos() as u64) << 16
            ^ sequence.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ &bytes as *const _ as u64;
        let mut lcg = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        for b in &mut bytes[6..] {
            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            *b = (lcg >> 33) as u8;
        }

        Self::from_bytes(bytes)
    }

    /// Encode a stable 128-bit identifier using the same wire alphabet.
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        // Encode as Crockford base32 (128 bits → 26 chars, using 130 bits → pad first 2 bits to 0)
        let mut chars = [b'0'; ULID_LEN];
        // Pack 128 bits into 130 bits (pad with leading zeros to align to 5-bit groups)
        // Done one bit at a time because it's simple and easy to check.
        let mut bit_buf = [0u8; 130];
        for (byte_idx, &byte) in bytes.iter().enumerate() {
            for bit in 0..8 {
                bit_buf[2 + byte_idx * 8 + (7 - bit)] = (byte >> bit) & 1;
            }
        }
        for (i, chunk) in bit_buf.chunks(5).enumerate() {
            let idx = chunk.iter().fold(0u8, |acc, &b| (acc << 1) | b);
            chars[i] = CROCKFORD[idx as usize];
        }

        Self(String::from_utf8(chars.to_vec()).unwrap())
    }
}

impl fmt::Display for Ulid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for Ulid {
    type Err = UlidError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl Serialize for Ulid {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Ulid {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::new(s).map_err(de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_ascii_lookalikes_are_rejected() {
        // 24 ASCII chars + `Ł` is 26 bytes but only 25 chars.
        let sneaky = format!("{}Ł", "0".repeat(24));
        assert_eq!(sneaky.len(), 26);
        assert!(Ulid::new(sneaky).is_err());
        assert!(Ulid::new(format!("{}é", "0".repeat(24))).is_err());
    }

    #[test]
    fn values_above_128_bits_are_rejected() {
        assert!(Ulid::new("7ZZZZZZZZZZZZZZZZZZZZZZZZZ").is_ok());
        assert!(matches!(
            Ulid::new("8ZZZZZZZZZZZZZZZZZZZZZZZZZ"),
            Err(UlidError::Overflow)
        ));
    }

    #[test]
    fn valid_ulid_parses() {
        let s = "01HWZXBSC00000000000000000";
        assert!(Ulid::new(s).is_ok());
    }

    #[test]
    fn same_millisecond_burst_is_collision_free() {
        // signal_id is the Postgres dedup key, so two equal ids in the same
        // millisecond silently drop an envelope (the sentinel's uptime batch
        // lost 3 of 4 rows per run to this). Make far more ids than any real
        // batch, from one place, and check they're all different.
        let mut seen = std::collections::HashSet::new();
        for _ in 0..10_000 {
            let id = Ulid::generate();
            assert!(
                seen.insert(id.as_str().to_string()),
                "duplicate ULID minted: {id}"
            );
        }
    }

    #[test]
    fn too_short_fails() {
        assert!(matches!(Ulid::new("SHORT"), Err(UlidError::BadLength(_))));
    }

    #[test]
    fn invalid_char_fails() {
        let s = "01HWZXBSC0000000000000000!";
        assert!(matches!(Ulid::new(s), Err(UlidError::InvalidChar(_, _))));
    }

    #[test]
    fn generated_ulid_is_valid() {
        let u = Ulid::generate();
        assert_eq!(u.as_str().len(), 26);
        assert!(Ulid::new(u.as_str()).is_ok());
    }

    #[test]
    fn roundtrip_json() {
        let u = Ulid::generate();
        let json = serde_json::to_string(&u).unwrap();
        let u2: Ulid = serde_json::from_str(&json).unwrap();
        assert_eq!(u, u2);
    }
}

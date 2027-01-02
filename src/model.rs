use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
#[cfg(feature = "gateway")]
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

pub const MIB: u64 = 1024 * 1024;
pub const NEVER: i64 = 9_999_999_999;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Html,
    Mp4,
}

#[derive(Default, Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "mcp", derive(schemars::JsonSchema))]
pub enum Visibility {
    #[default]
    Private,
    Public,
}

#[derive(Default, Clone, Copy, Serialize, Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "mcp", derive(schemars::JsonSchema))]
pub enum Retention {
    #[default]
    Archive,
    Delete,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub kind: Kind,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub visibility: Visibility,
    pub expires_at: Option<DateTime<Utc>>,
    pub on_expire: Option<Retention>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub kind: Kind,
    pub size: u64,
    pub sha256: String,
    pub visibility: Visibility,
    pub owner: String,
}

#[derive(Serialize, Deserialize)]
pub struct Ticket {
    pub id: String,
    pub upload_url: String,
    pub headers: HashMap<String, String>,
}

pub fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[cfg(feature = "gateway")]
pub fn random_hex() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

fn lower_hex(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
}

// The deadline sorts live keys by due date. It is part of the exact object
// key, so changing a deadline or action in a URL cannot extend a link.
pub fn valid_id(id: &str) -> bool {
    let s = id.as_bytes();
    s.len() == 43
        && s[..10].iter().all(u8::is_ascii_digit)
        && matches!(s[10], b'a' | b'd')
        && lower_hex(&s[11..])
}

pub fn expired(id: &str, now: i64) -> bool {
    !valid_id(id) || id[..10].parse::<i64>().unwrap_or(0) <= now
}

#[cfg(feature = "gateway")]
impl Request {
    pub fn prepare(self, owner: String, now: i64) -> Result<(String, Manifest)> {
        ensure!(
            self.expires_at.is_some() || self.on_expire.is_none(),
            "missing expiry"
        );
        let deadline = match self.expires_at {
            Some(t) => {
                ensure!(
                    t.timestamp_subsec_nanos() == 0 && t.timestamp() > now && t.timestamp() < NEVER,
                    "invalid expiry"
                );
                t.timestamp()
            }
            None => NEVER,
        };
        let action = match self.on_expire.unwrap_or_default() {
            Retention::Archive => 'a',
            Retention::Delete => 'd',
        };
        let manifest = Manifest {
            kind: self.kind,
            size: self.size,
            sha256: self.sha256,
            visibility: self.visibility,
            owner,
        };
        manifest.validate(self.size)?;
        Ok((format!("{deadline:010}{action}{}", random_hex()), manifest))
    }
}

impl Manifest {
    pub fn validate(&self, actual: u64) -> Result<()> {
        let limit = match self.kind {
            Kind::Html => MIB / 2,
            Kind::Mp4 => 100 * MIB,
        };
        ensure!(
            actual == self.size && (1..=limit).contains(&actual),
            "invalid size"
        );
        ensure!(
            self.sha256.len() == 64 && lower_hex(self.sha256.as_bytes()),
            "invalid checksum"
        );
        Ok(())
    }

    pub fn check_content(&self, bytes: &[u8]) -> bool {
        match self.kind {
            Kind::Html => {
                std::str::from_utf8(bytes).is_ok_and(|s| !s.trim().is_empty() && !s.contains('\0'))
            }
            Kind::Mp4 => {
                // Check the ISO BMFF file-type box, not the caller's extension.
                // Decoding and codec support are left to the browser.
                if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
                    return false;
                }
                let len = u32::from_be_bytes(bytes[0..4].try_into().unwrap()) as usize;
                (16..=bytes.len()).contains(&len)
                    && len.is_multiple_of(4)
                    && bytes[8..len]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .enumerate()
                        .any(|(i, b)| {
                            i != 1 && matches!(b, b"isom" | b"iso2" | b"mp41" | b"mp42" | b"avc1")
                        })
            }
        }
    }
}

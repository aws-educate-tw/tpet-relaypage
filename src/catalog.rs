//! Server-side state for managed links. A viewer ID conveys no authority to edit it.
use crate::model::{Manifest, NEVER, Retention, valid_id};
use anyhow::{Result, ensure};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub fn managed_id(id: &str) -> bool {
    id.strip_prefix("9999999999m").is_some_and(|s| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

pub fn viewer_id(id: &str) -> bool {
    valid_id(id) || managed_id(id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Active,
    Revoked,
    Retiring,
    Retired,
}

/// Private provenance, never part of the public S3 upload or viewer response.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub issuer: String,
    pub client_id: String,
    pub agent: String,
    pub workspace: String,
    pub user: String,
    pub channel: String,
    pub thread: String,
    pub message: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Change {
    pub actor: String,
    pub at: i64,
    pub status: Status,
    pub expires_at: Option<i64>,
    pub on_expire: Retention,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub owner: String,
    pub source: Source,
    pub title: String,
    pub manifest: Manifest,
    pub created: i64,
    pub revision: u64,
    pub status: Status,
    pub expires_at: Option<i64>,
    pub on_expire: Retention,
    pub changes: Vec<Change>,
    /// Durable receipt before deleting a live object. A retry need not read a missing key.
    #[serde(default)]
    pub archive_copied: bool,
    pub retired_at: Option<i64>,
}

impl Record {
    pub fn visible(&self, now: i64) -> bool {
        self.status == Status::Active && self.expires_at.is_none_or(|t| t > now)
    }

    pub fn due(&self) -> Option<i64> {
        match self.status {
            Status::Pending => Some(self.created + 900),
            Status::Active => self.expires_at,
            Status::Revoked | Status::Retiring => Some(0),
            Status::Retired => None,
        }
    }

    pub fn ttl(&self) -> Option<i64> {
        self.retired_at.map(|t| t + 180 * 86400)
    }

    pub fn authorize(&self, actor: &str, admin: bool) -> Result<()> {
        ensure!(admin || self.owner == actor, "not available");
        Ok(())
    }

    fn record(&mut self, actor: &str, now: i64) {
        self.revision += 1;
        self.changes.push(Change {
            actor: actor.to_owned(),
            at: now,
            status: self.status,
            expires_at: self.expires_at,
            on_expire: self.on_expire,
        });
    }

    pub fn activate(&mut self, actor: &str, now: i64) -> Result<()> {
        self.authorize(actor, false)?;
        ensure!(
            self.status == Status::Pending
                && now < self.created + 900
                && self.expires_at.is_none_or(|t| t > now),
            "publication closed"
        );
        self.status = Status::Active;
        self.record(actor, now);
        Ok(())
    }

    pub fn change(
        &mut self,
        actor: &str,
        admin: bool,
        revision: u64,
        now: i64,
        change: Edit,
    ) -> Result<()> {
        self.authorize(actor, admin)?;
        ensure!(self.visible(now) && self.revision == revision, "stale link");
        match change {
            Edit::Revoke => {
                self.status = Status::Revoked;
                self.on_expire = Retention::Delete;
            }
            Edit::Deadline(deadline, action) => {
                ensure!(
                    deadline.is_none_or(|t| t > now && t < NEVER),
                    "invalid deadline"
                );
                // Bound item growth, always reserving space for emergency revocation.
                ensure!(self.changes.len() < 128, "edit limit");
                self.expires_at = deadline;
                self.on_expire = action;
            }
        }
        self.record(actor, now);
        Ok(())
    }

    /// Persist the claim conditionally before removing any bytes. A failed
    /// retirement stays due and cannot be undone by an old writer.
    pub fn claim(&mut self, now: i64) -> Result<()> {
        ensure!(self.due().is_some_and(|t| t <= now), "not due");
        if self.status == Status::Pending {
            self.on_expire = Retention::Delete;
        }
        self.status = Status::Retiring;
        self.revision += 1;
        Ok(())
    }

    pub fn finish(&mut self, now: i64) -> Result<()> {
        ensure!(self.status == Status::Retiring, "not claimed");
        self.status = Status::Retired;
        self.revision += 1;
        self.retired_at = Some(now);
        Ok(())
    }
}

pub enum Edit {
    Revoke,
    Deadline(Option<i64>, Retention),
}

pub struct Page {
    pub items: Vec<Record>,
    pub cursor: Option<String>,
}

#[async_trait]
pub trait Catalog: Send + Sync {
    async fn get(&self, id: &str) -> Result<Option<Record>>;
    /// Create revision 1 or replace only its exact predecessor.
    async fn save(&self, row: &Record) -> Result<()>;
    async fn list(&self, owner: Option<&str>, cursor: Option<&str>) -> Result<Page>;
    async fn due(&self, now: i64) -> Result<Vec<Record>>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, Visibility, expired};

    fn pending() -> Record {
        Record {
            id: format!("9999999999m{}", "a".repeat(32)),
            owner: "author".into(),
            source: Source {
                issuer: "issuer".into(),
                client_id: "client".into(),
                agent: "bot".into(),
                workspace: "team".into(),
                user: "user".into(),
                channel: "room".into(),
                thread: "1".into(),
                message: "2".into(),
            },
            title: "Demo".into(),
            manifest: Manifest {
                kind: Kind::Html,
                size: 1,
                sha256: "a".repeat(64),
                visibility: Visibility::Private,
                owner: "opaque".into(),
            },
            created: 10,
            revision: 1,
            status: Status::Pending,
            expires_at: Some(50),
            on_expire: Retention::Archive,
            changes: vec![],
            archive_copied: false,
            retired_at: None,
        }
    }

    #[test]
    fn old_readers_reject_managed_ids() {
        let id = pending().id;
        assert!(viewer_id(&id) && !valid_id(&id) && expired(&id, 1));
        assert!(!viewer_id(&id.replace('m', "x")));
        assert!(!managed_id(&id.replace('a', "A")));
        assert!(!managed_id(&id[1..]));
        assert!(!managed_id("短"));
        assert!(viewer_id(&id.replace('m', "a")));
    }

    #[test]
    fn edits_are_authorized_versioned_and_do_not_change_the_url() {
        let mut r = pending();
        let id = r.id.clone();
        assert!(!r.visible(10));
        assert!(r.activate("other", 11).is_err());
        r.activate("author", 11).unwrap();
        assert!(r.change("other", false, 2, 12, Edit::Revoke).is_err());
        assert!(r.change("author", false, 1, 12, Edit::Revoke).is_err());
        for deadline in [Some(60), None, Some(30)] {
            r.change(
                "author",
                false,
                r.revision,
                12,
                Edit::Deadline(deadline, Retention::Archive),
            )
            .unwrap();
            assert_eq!(r.due(), deadline);
            assert_eq!(r.id, id);
        }
        assert!(r.visible(29) && !r.visible(30));
        r.change("moderator", true, r.revision, 29, Edit::Revoke)
            .unwrap();
        assert!(!r.visible(29));
        assert_eq!(r.changes.last().unwrap().actor, "moderator");
        assert_eq!(r.owner, "author");
    }

    #[test]
    fn expiry_is_final_and_retirement_is_retryable() {
        let mut r = pending();
        r.activate("author", 11).unwrap();
        assert!(r.finish(12).is_err());
        assert!(r.claim(49).is_err());
        for time in [50, 51] {
            assert!(
                r.change(
                    "author",
                    true,
                    r.revision,
                    time,
                    Edit::Deadline(None, Retention::Archive)
                )
                .is_err()
            );
            r.claim(time).unwrap();
            assert_eq!(r.ttl(), None);
            assert!(!r.visible(time));
        }
        r.finish(52).unwrap();
        assert_eq!(r.ttl(), Some(52 + 180 * 86400));
        assert_eq!(r.due(), None);
        assert!(r.claim(53).is_err());
        let mut abandoned = pending();
        assert!(abandoned.activate("author", 910).is_err());
        abandoned.claim(910).unwrap();
        assert!(matches!(abandoned.on_expire, Retention::Delete));
    }
}

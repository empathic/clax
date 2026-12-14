//! The catalog of packs ClaxBot sells (migration 77, spec
//! 2026-10-21-claxbot-design, slice 13): an admin's draft list of packs,
//! and the versions published from it. `pack_catalogs` holds one row per
//! version, draft or published; at most one draft exists at a time. Its
//! packs are rows of `catalog_packs`. A published version, and its packs,
//! are never changed or removed; editing always goes through the open
//! draft, and publishing turns it into a published version in place.
//!
//! `[bot.payments] packs` is what ClaxBot sells until the first publish,
//! and again once a discard leaves no catalog published
//! ([`clax_http::bot::sellable_packs`]).

use super::Store;
use super::roles::set_by;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::config::MAX_PACKS;
use clax_core::{CoreError, Result};
use rusqlite::{OptionalExtension, Row, Transaction, params};

/// One pack of a catalog version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogPack {
    pub id: String,
    pub credits_milli: i64,
    pub amount_minor: i64,
    pub currency: String,
    pub label: String,
    pub enabled: bool,
}

/// A catalog version: the open draft, or a published snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    pub version: i64,
    pub published: bool,
    pub created_by: String,
    pub created_at: String,
    pub published_by: Option<String>,
    pub published_at: Option<String>,
    pub note: String,
    pub packs: Vec<CatalogPack>,
}

/// One published version, without its packs, for [`Store::catalog_history`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogMeta {
    pub version: i64,
    pub published_by: String,
    pub published_at: String,
    pub note: String,
}

/// Why publishing a draft needs `confirm_large` ([`Store::publish`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LargeChangeReason {
    /// The pack's price per credit moved by more than half.
    PriceMoved,
    /// The pack is gone from the draft, and an order for it is still open.
    RemovedWithOpenOrders,
}

impl LargeChangeReason {
    pub fn as_str(self) -> &'static str {
        match self {
            LargeChangeReason::PriceMoved => "price_moved",
            LargeChangeReason::RemovedWithOpenOrders => "removed_with_open_orders",
        }
    }
}

/// One pack a draft's publish would change enough to need `confirm_large`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LargeChange {
    pub pack_id: String,
    pub reason: LargeChangeReason,
}

/// [`Store::publish`]'s result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishOutcome {
    /// The draft is now this published version.
    Published(Catalog),
    /// Not published: `confirm_large` was not sent, and these packs moved
    /// enough that it should be.
    NeedsConfirm(Vec<LargeChange>),
}

impl Store {
    /// The current published catalog, newest version, or `None` before the
    /// first publish.
    ///
    /// # Errors
    /// The store's.
    pub fn published_catalog(&self) -> Result<Option<Catalog>> {
        self.with_read(|c| {
            let Some(meta) = c
                .prepare_cached(
                    "SELECT version, state, created_by, created_at, published_by, published_at, note
                     FROM pack_catalogs WHERE state = 'published'
                     ORDER BY version DESC LIMIT 1",
                )?
                .query_row([], catalog_meta_of)
                .optional()?
            else {
                return Ok(None);
            };
            let packs = packs_of(c, meta.0)?;
            Ok(Some(catalog_of(meta, packs)))
        })
    }

    /// The open draft, or `None` when nothing is being edited.
    ///
    /// # Errors
    /// The store's.
    pub fn draft(&self) -> Result<Option<Catalog>> {
        self.with_read(|c| {
            let Some(meta) = c
                .prepare_cached(
                    "SELECT version, state, created_by, created_at, published_by, published_at, note
                     FROM pack_catalogs WHERE state = 'draft'",
                )?
                .query_row([], catalog_meta_of)
                .optional()?
            else {
                return Ok(None);
            };
            let packs = packs_of(c, meta.0)?;
            Ok(Some(catalog_of(meta, packs)))
        })
    }

    /// Published versions, newest first, who published them and when.
    ///
    /// # Errors
    /// The store's.
    pub fn catalog_history(&self, limit: usize) -> Result<Vec<CatalogMeta>> {
        self.with_read(|c| {
            Ok(c.prepare_cached(
                "SELECT version, published_by, published_at, note FROM pack_catalogs
                 WHERE state = 'published' ORDER BY version DESC LIMIT ?1",
            )?
            .query_map(params![limit_of(limit)], |r| {
                Ok(CatalogMeta {
                    version: r.get(0)?,
                    published_by: r.get(1)?,
                    published_at: r.get(2)?,
                    note: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Replaces the open draft's packs with `packs`, in their order,
    /// creating the draft if none is open. Records `admin.packs_draft`.
    ///
    /// # Errors
    /// `too_many_packs` for more than [`MAX_PACKS`]; `invalid_pack` for a
    /// non-positive `credits_milli` or `amount_minor`, an empty `id` or
    /// `label`; `unknown_currency` for a `currency` not three lowercase
    /// letters; `duplicate_pack_id` for two packs sharing an `id`;
    /// `below_floor` for a pack priced under `floor_minor_per_credit`
    /// (`[bot.payments] min_minor_per_credit`; 0: no floor); the store's.
    pub fn save_draft(
        &self,
        ctx: &AuditCtx,
        packs: &[CatalogPack],
        note: &str,
        floor_minor_per_credit: u64,
    ) -> Result<Catalog> {
        validate_packs(packs, floor_minor_per_credit)?;
        self.with_tx(|tx| {
            let now = self.now();
            let by = set_by(ctx);
            let version: i64 = match tx
                .prepare_cached("SELECT version FROM pack_catalogs WHERE state = 'draft'")?
                .query_row([], |r| r.get(0))
                .optional()?
            {
                Some(v) => {
                    tx.execute("DELETE FROM catalog_packs WHERE version = ?1", params![v])?;
                    v
                }
                None => {
                    let next: i64 = tx
                        .prepare_cached("SELECT COALESCE(MAX(version), 0) + 1 FROM pack_catalogs")?
                        .query_row([], |r| r.get(0))?;
                    tx.execute(
                        "INSERT INTO pack_catalogs (version, state, created_by, created_at, note)
                         VALUES (?1, 'draft', ?2, ?3, '')",
                        params![next, by, now],
                    )?;
                    next
                }
            };
            if !note.is_empty() {
                tx.execute(
                    "UPDATE pack_catalogs SET note = ?2 WHERE version = ?1",
                    params![version, note],
                )?;
            }
            insert_packs(tx, version, packs)?;
            let rec = AuditRecord::new(AuditKind::AdminPacksDraft, now.clone())
                .with("version", version)
                .with("packs", packs.len() as i64);
            self.record_audit(tx, ctx, rec)?;
            load_catalog(tx, version)
        })
    }

    /// Discards the open draft, if there is one. Idempotent: no draft is
    /// not an error. Records `admin.packs_discard` only when a draft was
    /// discarded.
    ///
    /// # Errors
    /// The store's.
    pub fn discard_draft(&self, ctx: &AuditCtx) -> Result<()> {
        self.with_tx(|tx| {
            let had: Option<i64> = tx
                .prepare_cached("SELECT version FROM pack_catalogs WHERE state = 'draft'")?
                .query_row([], |r| r.get(0))
                .optional()?;
            let Some(version) = had else {
                return Ok(());
            };
            tx.execute(
                "DELETE FROM catalog_packs WHERE version = ?1",
                params![version],
            )?;
            tx.execute(
                "DELETE FROM pack_catalogs WHERE version = ?1",
                params![version],
            )?;
            let rec =
                AuditRecord::new(AuditKind::AdminPacksDiscard, self.now()).with("version", version);
            self.record_audit(tx, ctx, rec)?;
            Ok(())
        })
    }

    /// Publishes draft `version`: moving what `[bot.payments]` sells to its
    /// packs. Refused unless `version` is the open draft. When publishing
    /// would move a pack's price per credit by more than half, or drop a
    /// pack an open order still names by its terms, answers
    /// [`PublishOutcome::NeedsConfirm`] and changes nothing unless
    /// `confirm_large` is set. Records `admin.packs_publish` when it
    /// publishes.
    ///
    /// # Errors
    /// `not_current_draft` for no open draft, or one at another version;
    /// the store's.
    pub fn publish(
        &self,
        ctx: &AuditCtx,
        version: i64,
        confirm_large: bool,
    ) -> Result<PublishOutcome> {
        self.with_tx(|tx| {
            let draft = load_catalog(tx, version).map_err(|e| match e {
                CoreError::NotFound => not_current_draft(),
                other => other,
            })?;
            if draft.published {
                return Err(not_current_draft());
            }
            let published = current_published(tx)?;
            let changes = large_changes(tx, published.as_ref(), &draft.packs)?;
            if !changes.is_empty() && !confirm_large {
                return Ok(PublishOutcome::NeedsConfirm(changes));
            }
            let now = self.now();
            let by = set_by(ctx);
            tx.execute(
                "UPDATE pack_catalogs SET state = 'published', published_by = ?2,
                 published_at = ?3 WHERE version = ?1 AND state = 'draft'",
                params![version, by, now],
            )?;
            let rec = AuditRecord::new(AuditKind::AdminPacksPublish, now.clone())
                .with("version", version)
                .with("confirmed_large", confirm_large && !changes.is_empty());
            self.record_audit(tx, ctx, rec)?;
            Ok(PublishOutcome::Published(load_catalog(tx, version)?))
        })
    }
}

fn not_current_draft() -> CoreError {
    CoreError::invalid(
        "not_current_draft",
        "this is not the open draft; read it again and retry",
    )
}

fn validate_packs(packs: &[CatalogPack], floor_minor_per_credit: u64) -> Result<()> {
    if packs.len() > MAX_PACKS {
        return Err(CoreError::invalid(
            "too_many_packs",
            format!(
                "a catalog lists at most {MAX_PACKS} packs, not {}",
                packs.len()
            ),
        ));
    }
    for (i, pack) in packs.iter().enumerate() {
        if pack.id.is_empty() || pack.label.trim().is_empty() {
            return Err(CoreError::invalid(
                "invalid_pack",
                format!("pack {i}: id and label must not be empty"),
            ));
        }
        if pack.credits_milli <= 0 || pack.amount_minor <= 0 {
            return Err(CoreError::invalid(
                "invalid_pack",
                format!("pack '{}': credits and amount must be above 0", pack.id),
            ));
        }
        if pack.currency.len() != 3 || !pack.currency.bytes().all(|b| b.is_ascii_lowercase()) {
            return Err(CoreError::invalid(
                "unknown_currency",
                format!(
                    "pack '{}': currency must be three lowercase letters, not \"{}\"",
                    pack.id, pack.currency
                ),
            ));
        }
        if packs[..i].iter().any(|p| p.id == pack.id) {
            return Err(CoreError::invalid(
                "duplicate_pack_id",
                format!("pack '{}': another pack already uses this id", pack.id),
            ));
        }
        if floor_minor_per_credit > 0 {
            let scaled_price = i128::from(pack.amount_minor) * 1000;
            let scaled_floor = i128::from(floor_minor_per_credit) * i128::from(pack.credits_milli);
            if scaled_price < scaled_floor {
                return Err(CoreError::invalid(
                    "below_floor",
                    format!(
                        "pack '{}': priced under the floor of {floor_minor_per_credit} per credit",
                        pack.id
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Whether `new_amount`/`new_credits`'s price per credit differs from
/// `old_amount`/`old_credits`'s by more than half, by cross-multiplying
/// instead of dividing.
fn price_moved(old_amount: i64, old_credits: i64, new_amount: i64, new_credits: i64) -> bool {
    let diff = i128::from(new_amount) * i128::from(old_credits)
        - i128::from(old_amount) * i128::from(new_credits);
    2 * diff.abs() > i128::from(old_amount) * i128::from(new_credits)
}

fn large_changes(
    tx: &Transaction<'_>,
    published: Option<&Catalog>,
    draft_packs: &[CatalogPack],
) -> Result<Vec<LargeChange>> {
    let Some(published) = published else {
        return Ok(Vec::new());
    };
    let mut changes = Vec::new();
    for old in &published.packs {
        match draft_packs.iter().find(|p| p.id == old.id) {
            Some(new) => {
                if price_moved(
                    old.amount_minor,
                    old.credits_milli,
                    new.amount_minor,
                    new.credits_milli,
                ) {
                    changes.push(LargeChange {
                        pack_id: old.id.clone(),
                        reason: LargeChangeReason::PriceMoved,
                    });
                }
            }
            None if open_order_like(tx, old)? => {
                changes.push(LargeChange {
                    pack_id: old.id.clone(),
                    reason: LargeChangeReason::RemovedWithOpenOrders,
                });
            }
            None => {}
        }
    }
    Ok(changes)
}

/// Whether an order of `pack`'s terms is still `new` or `open`. Orders name
/// no pack, so a dropped pack's open orders are found by the terms it froze
/// into them.
fn open_order_like(tx: &Transaction<'_>, pack: &CatalogPack) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "SELECT 1 FROM credit_orders WHERE state IN ('new', 'open')
             AND credits_milli = ?1 AND amount_minor = ?2 AND currency = ?3 LIMIT 1",
        )?
        .query_row(
            params![pack.credits_milli, pack.amount_minor, pack.currency],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn current_published(tx: &Transaction<'_>) -> Result<Option<Catalog>> {
    let Some(meta) = tx
        .prepare_cached(
            "SELECT version, state, created_by, created_at, published_by, published_at, note
             FROM pack_catalogs WHERE state = 'published' ORDER BY version DESC LIMIT 1",
        )?
        .query_row([], catalog_meta_of)
        .optional()?
    else {
        return Ok(None);
    };
    let packs = packs_of(tx, meta.0)?;
    Ok(Some(catalog_of(meta, packs)))
}

fn insert_packs(tx: &Transaction<'_>, version: i64, packs: &[CatalogPack]) -> Result<()> {
    for (i, pack) in packs.iter().enumerate() {
        tx.execute(
            "INSERT INTO catalog_packs
             (version, pack_id, position, credits_milli, amount_minor, currency, label, enabled)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                version,
                pack.id,
                i as i64,
                pack.credits_milli,
                pack.amount_minor,
                pack.currency,
                pack.label,
                pack.enabled
            ],
        )?;
    }
    Ok(())
}

fn load_catalog(tx: &Transaction<'_>, version: i64) -> Result<Catalog> {
    let meta = tx
        .prepare_cached(
            "SELECT version, state, created_by, created_at, published_by, published_at, note
             FROM pack_catalogs WHERE version = ?1",
        )?
        .query_row(params![version], catalog_meta_of)
        .optional()?
        .ok_or(CoreError::NotFound)?;
    let packs = packs_of(tx, version)?;
    Ok(catalog_of(meta, packs))
}

type CatalogMetaRow = (
    i64,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
);

fn catalog_meta_of(r: &Row<'_>) -> rusqlite::Result<CatalogMetaRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
    ))
}

fn catalog_of(meta: CatalogMetaRow, packs: Vec<CatalogPack>) -> Catalog {
    let (version, state, created_by, created_at, published_by, published_at, note) = meta;
    Catalog {
        version,
        published: state == "published",
        created_by,
        created_at,
        published_by,
        published_at,
        note,
        packs,
    }
}

fn packs_of(c: &rusqlite::Connection, version: i64) -> Result<Vec<CatalogPack>> {
    Ok(c.prepare_cached(
        "SELECT pack_id, credits_milli, amount_minor, currency, label, enabled
         FROM catalog_packs WHERE version = ?1 ORDER BY position",
    )?
    .query_map(params![version], |r| {
        Ok(CatalogPack {
            id: r.get(0)?,
            credits_milli: r.get(1)?,
            amount_minor: r.get(2)?,
            currency: r.get(3)?,
            label: r.get(4)?,
            enabled: r.get(5)?,
        })
    })?
    .collect::<rusqlite::Result<_>>()?)
}

/// `limit` as SQLite's `LIMIT` takes it.
fn limit_of(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::orders::NewOrder;
    use crate::roles::tests::person;
    use crate::test_util::{DAEMON, store};

    fn pack(id: &str, credits_milli: i64, amount_minor: i64) -> CatalogPack {
        CatalogPack {
            id: id.into(),
            credits_milli,
            amount_minor,
            currency: "usd".into(),
            label: format!("{id} pack"),
            enabled: true,
        }
    }

    #[test]
    fn a_draft_becomes_the_published_catalog_once_only() {
        let (_d, st) = store();
        assert_eq!(st.published_catalog().unwrap(), None);
        let d = st
            .save_draft(DAEMON, &[pack("a", 1_000, 100)], "", 0)
            .unwrap();
        assert_eq!(st.published_catalog().unwrap(), None);
        let out = st.publish(DAEMON, d.version, false).unwrap();
        let PublishOutcome::Published(cat) = out else {
            panic!("no large change on a first publish");
        };
        assert_eq!(cat.packs.len(), 1);
        assert_eq!(st.draft().unwrap(), None);
        assert_eq!(
            st.published_catalog().unwrap().unwrap().version,
            cat.version
        );
        assert_eq!(st.catalog_history(10).unwrap().len(), 1);
    }

    #[test]
    fn save_draft_refuses_bad_packs() {
        let (_d, st) = store();
        assert!(matches!(
            st.save_draft(DAEMON, &[pack("a", 0, 100)], "", 0),
            Err(CoreError::Invalid {
                code: "invalid_pack",
                ..
            })
        ));
        assert!(matches!(
            st.save_draft(
                DAEMON,
                &[pack("a", 1_000, 100), pack("a", 2_000, 200)],
                "",
                0
            ),
            Err(CoreError::Invalid {
                code: "duplicate_pack_id",
                ..
            })
        ));
        assert!(matches!(
            st.save_draft(DAEMON, &[pack("a", 1_000, 1)], "", 500),
            Err(CoreError::Invalid {
                code: "below_floor",
                ..
            })
        ));
    }

    #[test]
    fn publishing_someone_elses_version_is_refused() {
        let (_d, st) = store();
        st.save_draft(DAEMON, &[pack("a", 1_000, 100)], "", 0)
            .unwrap();
        assert!(matches!(
            st.publish(DAEMON, 999, false),
            Err(CoreError::Invalid {
                code: "not_current_draft",
                ..
            })
        ));
    }

    #[test]
    fn a_price_move_past_half_needs_confirm_large() {
        let (_d, st) = store();
        let d1 = st
            .save_draft(DAEMON, &[pack("a", 1_000, 100)], "", 0)
            .unwrap();
        st.publish(DAEMON, d1.version, false).unwrap();
        let d2 = st
            .save_draft(DAEMON, &[pack("a", 1_000, 151)], "", 0)
            .unwrap();
        let out = st.publish(DAEMON, d2.version, false).unwrap();
        assert!(matches!(out, PublishOutcome::NeedsConfirm(_)));
        assert_eq!(st.published_catalog().unwrap().unwrap().version, d1.version);
        let out = st.publish(DAEMON, d2.version, true).unwrap();
        assert!(matches!(out, PublishOutcome::Published(_)));
        assert_eq!(st.published_catalog().unwrap().unwrap().version, d2.version);
    }

    #[test]
    fn removing_a_pack_with_an_open_order_needs_confirm_large() {
        let (_d, st) = store();
        let sam = person(&st, "Sam", 1);
        let d1 = st
            .save_draft(DAEMON, &[pack("a", 1_000, 100)], "", 0)
            .unwrap();
        st.publish(DAEMON, d1.version, false).unwrap();
        st.order_for(NewOrder {
            person: &sam,
            provider: "stripe",
            credits_milli: 1_000,
            amount_minor: 100,
            currency: "usd",
            label: "a pack",
        })
        .unwrap();
        let d2 = st
            .save_draft(DAEMON, &[pack("b", 2_000, 150)], "", 0)
            .unwrap();
        let out = st.publish(DAEMON, d2.version, false).unwrap();
        let PublishOutcome::NeedsConfirm(changes) = out else {
            panic!("an open order on a dropped pack needs confirm_large");
        };
        assert_eq!(changes[0].pack_id, "a");
        assert_eq!(changes[0].reason, LargeChangeReason::RemovedWithOpenOrders);
    }

    #[test]
    fn discard_draft_is_idempotent() {
        let (_d, st) = store();
        st.discard_draft(DAEMON).unwrap();
        st.save_draft(DAEMON, &[pack("a", 1_000, 100)], "", 0)
            .unwrap();
        st.discard_draft(DAEMON).unwrap();
        assert_eq!(st.draft().unwrap(), None);
        st.discard_draft(DAEMON).unwrap();
    }
}

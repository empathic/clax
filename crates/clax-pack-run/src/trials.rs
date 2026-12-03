//! Where an eval's trials keep their scratch stores (the Pack API
//! reference, 7.7): [`TrialStores`], which each host implements where it
//! keeps databases, and [`FileTrialStores`], a directory of files, the
//! native daemon's.
//!
//! A trial's store is named by its eval's ID and its ordinal from 1. The
//! eval's start makes and seeds each ([`TrialStores::make`]); the trial's
//! library calls and its judge open it ([`TrialStores::open`]), which never
//! makes one; the eval's stores go together once every trial is judged,
//! or once no kept eval names them ([`TrialStores::remove`],
//! [`TrialStores::evals`]).

use crate::docs::ScratchDocs;
use clax_core::{CoreError, Result};
use std::path::PathBuf;
use std::sync::Arc;

/// What a trial's store is seeded from: its case's fixture, by collection,
/// then document ID.
pub type Seed = clax_pack::Store;

/// Where a host keeps the scratch stores of evals' trials. An eval's ID is
/// a ULID (`clax_core::ids::is_ulid`): anything else names no eval, so it
/// has no store, `make` refuses it, and `remove` removes nothing.
pub trait TrialStores: Send + Sync {
    /// Makes trial `n`'s store of eval `eval`, seeded from `seed` (each
    /// document at version 1), when there is none; one that was written
    /// since it was made is left as it is ([`ScratchDocs::seed_once`]).
    ///
    /// # Errors
    /// The store could not be made or seeded.
    fn make(&self, eval: &str, n: u32, seed: &Seed) -> Result<()>;

    /// Trial `n`'s store of eval `eval`, as [`TrialStores::make`] made it:
    /// `NotFound` when there is none, and none is made. Two opens of one
    /// trial's store while both live reach the same documents.
    ///
    /// # Errors
    /// `NotFound`; the store's.
    fn open(&self, eval: &str, n: u32) -> Result<Arc<ScratchDocs>>;

    /// Removes every store of eval `eval` and frees what they held; an
    /// eval with none is no error.
    ///
    /// # Errors
    /// The host's: what stays is removed by a later call.
    fn remove(&self, eval: &str) -> Result<()>;

    /// The IDs of the evals that have a store.
    ///
    /// # Errors
    /// The host's.
    fn evals(&self) -> Result<Vec<String>>;
}

/// [`TrialStores`] as files: `<dir>/<eval ID>/<n>.sqlite`, each a store of
/// its own in WAL mode, so every open is a connection of its own.
#[derive(Clone, Debug)]
pub struct FileTrialStores {
    dir: PathBuf,
}

impl FileTrialStores {
    /// The stores under `dir`.
    #[must_use]
    pub fn new(dir: PathBuf) -> FileTrialStores {
        FileTrialStores { dir }
    }

    /// The stores of the home `home`: under `<home>/evals`.
    #[must_use]
    pub fn of_home(home: &clax_core::Home) -> FileTrialStores {
        FileTrialStores::new(home.root().join("evals"))
    }

    /// The file of trial `n`'s store of eval `eval`. The path is joined
    /// as given: the trait's methods first refuse an ID that is not a
    /// ULID.
    #[must_use]
    pub fn path(&self, eval: &str, n: u32) -> PathBuf {
        self.dir.join(eval).join(format!("{n}.sqlite"))
    }

    /// The directory of eval `eval`'s stores, when `eval` is an eval's ID:
    /// a ULID, so one path segment of letters and digits.
    fn eval_dir(&self, eval: &str) -> Option<PathBuf> {
        clax_core::ids::is_ulid(eval).then(|| self.dir.join(eval))
    }
}

impl TrialStores for FileTrialStores {
    fn make(&self, eval: &str, n: u32, seed: &Seed) -> Result<()> {
        if self.eval_dir(eval).is_none() {
            return Err(CoreError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{eval:?} is not an eval's ID"),
            )));
        }
        ScratchDocs::at(&self.path(eval, n), seed).map(drop)
    }

    fn open(&self, eval: &str, n: u32) -> Result<Arc<ScratchDocs>> {
        self.eval_dir(eval).ok_or(CoreError::NotFound)?;
        ScratchDocs::existing(&self.path(eval, n)).map(Arc::new)
    }

    fn remove(&self, eval: &str) -> Result<()> {
        let Some(dir) = self.eval_dir(eval) else {
            return Ok(());
        };
        match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(CoreError::Io(e)),
            _ => Ok(()),
        }
    }

    fn evals(&self) -> Result<Vec<String>> {
        match std::fs::read_dir(&self.dir) {
            Ok(entries) => Ok(entries
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|name| clax_core::ids::is_ulid(name))
                .collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(CoreError::Io(e)),
        }
    }
}

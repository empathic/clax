//! `FileTrialStores` names a store's directory only by an eval's ID, and
//! nothing else reaches the file system.

use crate::{FileTrialStores, Seed, TrialStores};
use clax_core::CoreError;

/// A directory of its own under the test's temporary directory.
fn fresh_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("{name}-{}", clax_core::ids::new_ulid()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn an_id_that_is_not_an_eval_s_reaches_no_file() {
    let home = fresh_dir("trials");
    let beside = home.join("beside");
    std::fs::write(&beside, b"kept").unwrap();
    let stores = FileTrialStores::new(home.join("evals"));
    let eval = clax_core::ids::new_ulid();
    stores.make(&eval, 1, &Seed::new()).unwrap();

    for bad in ["", ".", "..", "../beside", "a/b", "a\\b"] {
        assert!(
            stores.make(bad, 1, &Seed::new()).is_err(),
            "made a store for {bad:?}"
        );
        assert!(
            matches!(stores.open(bad, 1), Err(CoreError::NotFound)),
            "opened a store for {bad:?}"
        );
        stores.remove(bad).unwrap();
    }
    assert!(beside.exists(), "a file beside the stores was removed");
    assert!(
        stores.open(&eval, 1).is_ok(),
        "a real eval's store was removed"
    );
    assert_eq!(stores.evals().unwrap(), vec![eval.clone()]);

    stores.remove(&eval).unwrap();
    assert!(matches!(stores.open(&eval, 1), Err(CoreError::NotFound)));
    std::fs::remove_dir_all(&home).unwrap();
}

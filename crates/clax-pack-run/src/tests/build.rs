//! The build key, and the digests that pin [`LIBRARY_RUNTIME`].

use crate::{LIBRARY_RUNTIME, build_key};

/// What a library observes, pinned: the sandbox's prelude, the
/// declaration of a library's `clax`, settlement, the library host, the
/// scratch documents, a call and its dependencies' calls. A change to any
/// changes what a pack's cases may observe, so it fails here until
/// [`LIBRARY_RUNTIME`] is raised and these digests are pinned again.
#[test]
fn the_prelude_and_the_library_declaration_pin_the_library_runtime() {
    let digest = |text: &str| clax_core::audit::sha256_hex(text.as_bytes());
    assert_eq!(
        (
            LIBRARY_RUNTIME,
            digest(clax_bot_sandbox::PRELUDE).as_str(),
            digest(include_str!("../library.d.ts")).as_str(),
            digest(include_str!("../settle.rs")).as_str(),
            digest(include_str!("../host.rs")).as_str(),
            digest(include_str!("../docs.rs")).as_str(),
            digest(include_str!("../deps.rs")).as_str(),
            digest(include_str!("../call.rs")).as_str(),
        ),
        (
            5,
            "8b656009ed6fe513e609a12005abae0351ef4ed819b7ee85c3f1fc7cafa65486",
            "b86d95870c85322ff4da1c4ceaae99185a17c0cff4adbd9168f4dac52ac0b470",
            "51bd61fe2772decef4280d208dde59f56bae2ed265b4469bb42e451e46e692c0",
            "a4b290ee7886239d024b827144512121b06e98467c0e948104f4c6fc5e49dc18",
            "244bdc6eeadf7251a79ccf6bef1c00bb477cca4a1cc2b57404d2896bcf2238c0",
            "21745996808ee605b4e0a919e15826e342128645e5bca001d40c1fcaa2345cb9",
            "4b66472643e4b7dde345ce7dfb9223420a278593360113f2033e09d78c5ebff1",
        ),
        "what a library observes changed: raise LIBRARY_RUNTIME (crates/clax-pack-run/src/build.rs) and pin the new digests"
    );
}

#[test]
fn a_build_key_names_the_version_the_library_runtime_and_the_engine() {
    assert_eq!(
        build_key("quickjs"),
        format!("{}+lib.5+quickjs", env!("CARGO_PKG_VERSION"))
    );
    assert_ne!(build_key("quickjs"), build_key("worker"));
}

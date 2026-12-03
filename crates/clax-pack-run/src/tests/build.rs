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
            "66263c87881a90557693bc226af754cb543b7d3a8dac49bb2748f5aa253e92d9",
            "b10099a2f81585fb3aedc659cb594e2fabfa0ca34ec23e48a5b3e4835c6df054",
            "9cdd49a3cd485446f2895d9f7bb22e022cf98a0118a26a15b0d236bed0222b0e",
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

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
            "b4b86eddc4b11fb058887cede89d59a57699ed7023479b85505ffc26f8af2efc",
            "264899dcd02fa62015d15de86b482a1ec6672d475b0f63ae4e123f65419edf23",
            "2cf15e8cf946aa045e44fa3dac3b36d85628391afc299be4bf08c4fde5f3e375",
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

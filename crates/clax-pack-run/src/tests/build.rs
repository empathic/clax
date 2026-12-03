//! The build key, and the digests that pin [`LIBRARY_RUNTIME`].

use crate::{LIBRARY_RUNTIME, build_key};

/// What a library observes, pinned: the library service's JavaScript, the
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
            digest(clax_bot_sandbox::SERVICE).as_str(),
            digest(include_str!("../library.d.ts")).as_str(),
            digest(include_str!("../settle.rs")).as_str(),
            digest(include_str!("../host.rs")).as_str(),
            digest(include_str!("../docs.rs")).as_str(),
            digest(include_str!("../deps.rs")).as_str(),
            digest(include_str!("../call.rs")).as_str(),
        ),
        (
            7,
            "4eff3b6ae3eb0db19c405b29b8143803cccdff118cad96b9173190333e87438c",
            "b86d95870c85322ff4da1c4ceaae99185a17c0cff4adbd9168f4dac52ac0b470",
            "66263c87881a90557693bc226af754cb543b7d3a8dac49bb2748f5aa253e92d9",
            "ab6df88f09a69744218afb4318ee122e22f8c4e868de46e0cf5deb746467e2cb",
            "b4b86eddc4b11fb058887cede89d59a57699ed7023479b85505ffc26f8af2efc",
            "b2fb11733a448d56b27450e2a138696cf2fa30987462efffafba81abb118aa07",
            "8acde00570f55926a3f1629811bd13ea9ff020133ac96a45aab2fb4a63247b82",
        ),
        "what a library observes changed: raise LIBRARY_RUNTIME (crates/clax-pack-run/src/build.rs) and pin the new digests"
    );
}

#[test]
fn a_build_key_names_the_version_the_library_runtime_and_the_engine() {
    assert_eq!(
        build_key("quickjs"),
        format!("{}+lib.7+quickjs", env!("CARGO_PKG_VERSION"))
    );
    assert_ne!(build_key("quickjs"), build_key("worker"));
}

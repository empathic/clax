# changeling's complexity and risk tool, built by nix from the pinned
# changeling commit (ci/changeling/pin.json): the engine's own
# `changeling complexity` example (crates/engine/examples/changeling.rs),
# with changeling's toolchain (its rust-toolchain.toml) and its Cargo.lock.
# Nothing is reimplemented here; scripts/changeling-check.sh only reads its
# JSON.
#
#   nix-build ci/changeling --arg src ./changeling-src
#
# `src` is the checkout of the pinned commit; the job checks the commit
# before it builds. The hashes below pin what nix fetches: nixpkgs,
# rust-overlay and the one git dependency in changeling's Cargo.lock.
{ src }:
let
  pin = builtins.fromJSON (builtins.readFile ./pin.json);
  rust-overlay = import (builtins.fetchTarball {
    url = "https://github.com/oxalica/rust-overlay/archive/${pin.rustOverlay.rev}.tar.gz";
    sha256 = pin.rustOverlay.sha256;
  });
  pkgs = import (builtins.fetchTarball {
    url = "https://github.com/NixOS/nixpkgs/archive/${pin.nixpkgs.rev}.tar.gz";
    sha256 = pin.nixpkgs.sha256;
  }) { overlays = [ rust-overlay ]; };
  toolchain = pkgs.rust-bin.fromRustupToolchainFile "${src}/rust-toolchain.toml";
  rustPlatform = pkgs.makeRustPlatform {
    cargo = toolchain;
    rustc = toolchain;
  };
in
rustPlatform.buildRustPackage {
  pname = "changeling-complexity";
  version = builtins.substring 0 12 pin.commit;
  inherit src;
  cargoLock = {
    lockFile = "${src}/Cargo.lock";
    outputHashes = pin.cargoOutputHashes;
  };
  # The example alone, with the engine's default (review) features: the
  # tight figure needs tree-sitter.
  cargoBuildFlags = [ "-p" "changelist-engine" "--example" "changeling" ];
  # changeling's own CI runs its tests; this builds what it already passed.
  doCheck = false;
  # The grammars' C sources.
  nativeBuildInputs = [ pkgs.stdenv.cc ];
  # cargoInstallHook installs binaries, not examples.
  postInstall = ''
    install -Dm755 "$(find target -path '*/release/examples/changeling' -type f | head -n1)" \
      "$out/bin/changeling"
  '';
  meta.mainProgram = "changeling";
}

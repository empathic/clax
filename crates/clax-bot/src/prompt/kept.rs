//! What a run started on a long-lived state is sent (`crate::kept`):
//! the system prompt it would have without the state, byte for byte, and
//! the piece that declares the script's global `kept` and its rules after
//! it. A run without a state is sent exactly what it was before.

use super::*;
use crate::golden::golden;

fn clax(web: &str) -> Binding {
    let stored = crate::joins::clax_binding("A1", web);
    Binding {
        surface: CLAX_SURFACE.into(),
        hash: None,
        scope: stored.scope().clone(),
        operations: stored.operations().unwrap().to_vec(),
        limits: crate::surface::SurfaceLimits::default(),
    }
}

fn kept() -> Binding {
    let stored = clax_store::bot_runs::StoredBinding::kept("A1", "triage");
    Binding {
        surface: crate::kept::KEPT_SURFACE.into(),
        hash: None,
        scope: stored.scope().clone(),
        operations: stored.operations().unwrap().to_vec(),
        limits: crate::surface::SurfaceLimits::default(),
    }
}

fn run_of(kind: &str, bindings: Vec<Binding>) -> RunInfo {
    RunInfo {
        id: "R1".into(),
        person: "person".into(),
        model: "model".into(),
        kind: kind.into(),
        request: json!({"thread_ids": ["T1"]}),
        bindings,
    }
}

const SHAPES: [(&str, WebShape); 4] = [
    (
        "",
        WebShape {
            search: false,
            fetch: false,
        },
    ),
    (
        "search",
        WebShape {
            search: true,
            fetch: false,
        },
    ),
    (
        "fetch",
        WebShape {
            search: false,
            fetch: true,
        },
    ),
    ("search,fetch", WebShape::BOTH),
];

/// A run of each of Clax's kinds on each web shape: without a state its
/// system prompt is `system_prompt`'s (which the goldens
/// `prompt.system.*.golden` pin) and its pieces have no `kept`; with one,
/// the same text, then the piece, which is the one piece more.
#[test]
fn a_run_on_a_state_reads_its_prompt_and_then_the_kept_piece() {
    let clax_def = crate::api::definition();
    for (request, kind) in [
        (RequestKind::Thread, "clax.thread"),
        (RequestKind::Brief, "clax.brief"),
    ] {
        for (web, shape) in SHAPES {
            let plain = run_of(kind, vec![clax(web)]);
            let binding = clax(web);
            let bound = [(&binding, clax_def)];
            let without = system_of(&plain, clax_def, &bound, None).unwrap();
            assert_eq!(without, system_prompt(request, shape), "{kind} {web}");
            let pieces = system_pieces_of(&plain, clax_def, &bound, None).unwrap();
            assert!(pieces.iter().all(|p| p.name != crate::kept::PROMPT_PIECE));

            // The registry gives no definition of `kept` to the prompt.
            let on = run_of(kind, vec![clax(web), kept()]);
            let with = system_of(&on, clax_def, &bound, None).unwrap();
            assert_eq!(
                with,
                format!("{}\n\n{}", without.trim_end(), crate::kept::prompt()),
                "{kind} {web}"
            );
            let on_pieces = system_pieces_of(&on, clax_def, &bound, None).unwrap();
            assert_eq!(on_pieces.len(), pieces.len() + 1);
            assert_eq!(on_pieces[..pieces.len()], pieces[..]);
            assert_eq!(on_pieces.last().unwrap().name, crate::kept::PROMPT_PIECE);
        }
    }
    let on = run_of("clax.thread", vec![clax(""), kept()]);
    let binding = clax("");
    golden(
        "the system prompt of a thread run on a long-lived state",
        "src/prompt.system.thread.kept.golden",
        &system_of(&on, clax_def, &[(&binding, clax_def)], None).unwrap(),
    );
}

/// The piece's bounds are the store's own constants.
#[test]
fn the_kept_piece_names_the_stores_bounds() {
    let text = crate::kept::prompt();
    assert!(!text.contains("{part_bytes}") && !text.contains("{max_parts}"));
    assert!(text.contains(&format!(
        "at most {} bytes",
        clax_store::app_data::kept::MAX_KEPT_PART_BYTES
    )));
    assert!(text.contains(&format!("at most {} parts", clax_store::docs::MAX_BATCH)));
}

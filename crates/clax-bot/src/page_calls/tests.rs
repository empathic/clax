use super::*;

#[test]
fn a_call_with_no_page_is_unavailable_unless_it_waits() {
    let read = no_page("board.selection", false, 1_000, Some(30_000), Millis(2_000));
    let e = read.result().clone().unwrap_err();
    assert_eq!((e.code.as_str(), e.retryable), (CODE_UNAVAILABLE, true));
    assert!(!read.is_waiting());
    // One that waits waits from the step's start for its limit, whatever
    // attempt of the step asks.
    let held = no_page("board.ask", true, 1_000, Some(30_000), Millis(2_000));
    assert!(held.is_waiting());
    assert_eq!(
        held.deadline(),
        Some(crate::broker::stored::at(Millis(31_000)))
    );
    let again = no_page("board.ask", true, 1_000, Some(30_000), Millis(20_000));
    assert_eq!(again.deadline(), held.deadline());
    // Past it, with still no page, it is unavailable: nothing happened.
    let late = no_page("board.ask", true, 1_000, Some(30_000), Millis(31_000));
    assert!(!late.is_waiting());
    assert_eq!(late.result().clone().unwrap_err().code, CODE_UNAVAILABLE);
    // With no limit it waits with no deadline.
    let open = no_page("board.ask", true, 1_000, None, Millis(2_000));
    assert!(open.is_waiting());
    assert_eq!(open.deadline(), None);
}

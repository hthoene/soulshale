//! Links and transfers across runners on purpose escape without losing or duplicating
//! anything ([`soulshale_test::lane_transfers`]).

use soulshale_test::lane_transfers::{CASES, check};

#[test]
fn every_link_and_transfer_across_runners_escapes() {
    let mut failures = Vec::new();
    for case in &CASES {
        match check(case) {
            Ok(line) => println!("{line}"),
            Err(e) => failures.push(e),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

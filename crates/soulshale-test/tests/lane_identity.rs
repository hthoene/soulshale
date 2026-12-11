//! Differential check of the entity lanes: lane rounds on 2, 4 and 8 threads, with and
//! without shaken runners, end in the serial walk's world
//! ([`soulshale_test::lane_identity`]).

use soulshale_test::lane_identity::{Run, check};

#[test]
fn lanes_equal_the_serial_walk() {
    let runs = [
        Run {
            helpers: 1,
            shake: false,
        },
        Run {
            helpers: 3,
            shake: false,
        },
        Run {
            helpers: 7,
            shake: false,
        },
        Run {
            helpers: 3,
            shake: true,
        },
    ];
    let summary = check(&runs, 200).unwrap_or_else(|e| panic!("{e}"));
    println!("{summary}");
}

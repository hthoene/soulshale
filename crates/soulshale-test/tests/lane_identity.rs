//! Differential check of the entity lanes: lane rounds on 2, 4 and 8 threads, with and
//! without shaken runners, end in the serial walk's world
//! ([`soulshale_test::lane_identity`]).

use soulshale_test::lane_identity::{Run, check, check_players};

const RUNS: [Run; 4] = [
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

#[test]
fn lanes_equal_the_serial_walk() {
    let summary = check(&RUNS, 200).unwrap_or_else(|e| panic!("{e}"));
    println!("{summary}");
}

#[test]
fn lanes_with_players_equal_the_serial_walk() {
    let summary = check_players(&RUNS, 200).unwrap_or_else(|e| panic!("{e}"));
    println!("{summary}");
}

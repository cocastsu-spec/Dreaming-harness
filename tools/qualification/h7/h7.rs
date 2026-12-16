//! Local qualification reference. This command does not grade real artifacts.
//! The fixtures are public and must not be used as held-out cases.
#![forbid(unsafe_code)]
use h7qual::{bugfix, changes, contracts, oracle, selection, spec};

use std::{env, process::ExitCode};

const LANES: [(&str, fn() -> bool); 6] = [
    ("spec", spec::smoke),
    ("bugfix", bugfix::smoke),
    ("changes", changes::smoke),
    ("selection", selection::smoke),
    ("contracts", contracts::smoke),
    ("oracle", oracle::smoke),
];

fn main() -> ExitCode {
    match env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [arg] if arg == "--list" => {
            for (name, _) in LANES {
                println!("{name}");
            }
            ExitCode::SUCCESS
        }
        [arg] if arg == "--fixture" => {
            println!("scope=PUBLIC_SYNTHETIC_FIXTURE runtime=NOT_RUN release=NOT_RUN");
            let mut good = true;
            for (name, exercise) in LANES {
                let ok = exercise();
                good &= ok;
                let result = if ok { "CONTROLS_MATCH" } else { "CONTROL_MISMATCH" };
                println!("{name}: {result}");
            }
            if good { ExitCode::SUCCESS } else { ExitCode::FAILURE }
        }
        _ => {
            eprintln!("usage: h7 --list | --fixture");
            ExitCode::from(2)
        }
    }
}

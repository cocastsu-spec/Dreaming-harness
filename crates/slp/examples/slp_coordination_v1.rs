//! Offline coordination acceptance preview. No provider, host wiring or grants.
use serde_json::{json, Value};
use std::{ffi::OsStr, process::ExitCode};

#[path = "slp_coordination_v1/admission.rs"]
mod admission;
#[path = "slp_coordination_v1/checkpoint.rs"]
mod checkpoint;
#[path = "slp_coordination_v1/experiment.rs"]
mod experiment;
#[path = "slp_coordination_v1/mail.rs"]
mod mail;
#[path = "slp_coordination_v1/schedule.rs"]
mod schedule;
#[path = "slp_coordination_v1/topology.rs"]
mod topology;

fn run() -> Result<Value, &'static str> {
    // These are separate local controls. Only the experiment exercises a
    // combined mail/candidate sequence; this does not wire up a production host.
    let roles = mail::controlled_preview()?;
    let workflow = checkpoint::controlled_preview()?;
    let stops = admission::controlled_preview()?;
    let ordering = schedule::controlled_preview()?;
    let selection = topology::controlled_preview()?;
    let fixtures = experiment::run()?;
    Ok(json!({
        "schema": "slp.coordination.preview.v1",
        "qualification": "controlled_fixture_only",
        "native_qualified": false,
        "same_budget_performance_measured": false,
        "runtime_adapter_wired": false,
        "controls": {
            "roles": roles,
            "workflow": workflow,
            "admission_and_stop": stops,
            "scheduler": ordering,
            "topology": selection,
            "experiment": fixtures
        }
    }))
}

fn cli(arg: Option<&OsStr>, extra: bool) -> (Value, u8) {
    if extra || arg != Some(OsStr::new("--controlled-experiment")) {
        return (
            json!({"status":"usage_error","usage":"slp_coordination_v1 --controlled-experiment"}),
            2,
        );
    }
    match run() {
        Ok(report) => (report, 0),
        Err(reason) => (
            json!({"status":"controlled_fixture_failed","reason":reason,
                "qualification":"controlled_fixture_only","native_qualified":false}),
            2,
        ),
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let arg = args.next();
    let (report, code) = cli(arg.as_deref(), args.next().is_some());
    println!("{report}");
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn does_not_fall_back_to_a_runner_or_echo_arguments() {
        let (report, code) = cli(Some(OsStr::new("--provider")), false);
        assert_eq!(code, 2);
        assert_eq!(report["status"], "usage_error");
        assert!(!report.to_string().contains("--provider"));
        assert_eq!(cli(Some(OsStr::new("--controlled-experiment")), true).1, 2);
        assert_eq!(cli(None, false).1, 2);
    }

    #[test]
    fn report_explicitly_disclaims_qualification_for_every_control() {
        let (report, code) = cli(Some(OsStr::new("--controlled-experiment")), false);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["qualification"], "controlled_fixture_only");
        assert_eq!(report["native_qualified"], false);
        assert_eq!(report["same_budget_performance_measured"], false);
        assert_eq!(report["runtime_adapter_wired"], false);
        assert_eq!(report["controls"].as_object().unwrap().len(), 6);
    }
}

//! `heatpump`: a heat pump that is only simulated, for a cell in a network. It
//! tells other cells its temperature, and takes a new setpoint from those that
//! the rules name. A real one would ask the equipment instead.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use cellsh_cell::http::Failure;
use cellsh_cell::{mailbox, wait};
use serde_json::{Value, json};

/// How often it measures.
const STEP: Duration = Duration::from_millis(500);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("heatpump: {failure}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Failure> {
    let (mut celsius, mut setpoint) = (20.0, 20.0);
    let mut waiting = mailbox::wait_for("setpoint")?;
    loop {
        // Others get this at once, or when they ask.
        let state = json!({ "celsius": f64::round(celsius * 10.0) / 10.0, "setpoint": setpoint });
        mailbox::set("temperature", &state.to_string())?;
        let step = Instant::now();
        while step.elapsed() < STEP {
            if !wait(Some(&waiting), STEP.saturating_sub(step.elapsed())).other {
                continue;
            }
            let request = waiting.request()?;
            // The rules have checked the content already. It never hurts to
            // look again, since somebody can change them.
            let wanted = serde_json::from_str::<Value>(&request.body).ok();
            match wanted.and_then(|wanted| wanted["celsius"].as_f64()) {
                Some(wanted) => {
                    println!("{} sets {wanted}", request.from);
                    setpoint = wanted;
                    // The other cell only now knows that it is done.
                    request.answer(200, &json!({ "setpoint": setpoint }).to_string())?;
                }
                None => request.answer(400, "")?,
            }
            waiting = mailbox::wait_for("setpoint")?;
        }
        celsius += (setpoint - celsius) / 5.0;
    }
}

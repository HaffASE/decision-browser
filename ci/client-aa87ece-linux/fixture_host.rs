use decision_browser_rust_cdp::matrix_fixtures;
use serde_json::{Value, json};
use std::error::Error;
use std::io::{self, BufRead, Write};

const SCENARIOS: [&str; 7] = [
    "hotel",
    "autocomplete",
    "calendar",
    "consent",
    "delayed_menu",
    "below_fold",
    "article",
];

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn emit(output: &mut impl Write, value: &Value) -> Result<()> {
    serde_json::to_writer(&mut *output, value)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [name] = args.as_slice() else {
        return Err("provide one original JS fixture name".into());
    };
    if !SCENARIOS.contains(&name.as_str()) {
        return Err("fixture is outside the original JS set".into());
    }

    let fixture = matrix_fixtures::start_product(name)?;
    let mut output = io::stdout().lock();
    emit(
        &mut output,
        &json!({
            "case": name,
            "fixture_variant": fixture.variant(),
            "request": {
                "goal": &fixture.goal,
                "start_url": &fixture.url,
                "values": &fixture.values,
                "checks": &fixture.checks,
                "mode": "isolated",
                "limits": {
                    "max_steps": fixture.max_steps,
                    "max_provider_calls": fixture.max_calls,
                    "max_seconds": fixture.timeout_seconds,
                    "max_input_bytes": fixture.max_input_bytes,
                },
                "privacy": { "send_images": false },
                "visual": false,
            }
        }),
    )?;

    for line in io::stdin().lock().lines() {
        match line?.as_str() {
            "oracle" => emit(&mut output, &fixture.oracle()?)?,
            "close" => {
                drop(fixture);
                return emit(&mut output, &json!({ "closed": true }));
            }
            _ => return Err("expected oracle or close".into()),
        }
    }
    Ok(())
}

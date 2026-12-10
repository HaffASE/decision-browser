#[allow(dead_code)]
#[path = "../frozen/src/matrix_fixtures.rs"]
mod matrix_fixtures;

use serde_json::json;
use std::{error::Error, fs, io::Write, path::PathBuf, thread, time::Duration};

fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let output = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("expected output directory")?,
    );
    let name = std::env::args()
        .nth(2)
        .ok_or("expected original fixture name")?;
    if !matches!(
        name.as_str(),
        "calendar" | "hotel" | "autocomplete" | "consent" | "delayed_menu" | "below_fold" | "article"
    ) {
        return Err("fixture outside the owned qualification".into());
    }
    let fixture = matrix_fixtures::start(&name)?;
    let checks = fixture
        .checks
        .as_array()
        .ok_or("checks missing")?
        .iter()
        .map(|check| {
            let kind = match check["type"].as_str().unwrap() {
                "text_equals" => "text",
                "value_equals" => "value",
                "url_equals" => "route",
                _ => unreachable!(),
            };
            let mut product = json!({"kind": kind, "expected": check["value"]});
            if kind != "route" {
                product["target"] = check["target"].clone();
            }
            product
        })
        .collect::<Vec<_>>();
    let request = json!({"goal":fixture.goal,"start_url":fixture.url,"mode":"isolated","values":fixture.values,
        "checks":checks,"privacy":{},"limits":{"max_steps":fixture.max_steps,"max_provider_calls":fixture.max_calls,
        "max_seconds":fixture.timeout_seconds,"max_input_bytes":fixture.max_input_bytes}});
    fs::write(
        output.join("request.json"),
        serde_json::to_vec_pretty(&request)?,
    )?;
    println!("{}", json!({"url": fixture.url}));
    std::io::stdout().flush()?;
    while !output.join("stop-fixture").exists() {
        let temporary = output.join("oracle.pending.json");
        fs::write(&temporary, serde_json::to_vec_pretty(&fixture.oracle()?)?)?;
        fs::rename(temporary, output.join("oracle.json"))?;
        thread::sleep(Duration::from_millis(100));
    }
    fs::write(
        output.join("oracle.json"),
        serde_json::to_vec_pretty(&fixture.oracle()?)?,
    )?;
    Ok(())
}

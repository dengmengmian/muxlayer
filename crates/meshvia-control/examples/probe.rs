//! Diagnostics: probe the native host over the local typed control channel.
//! Usage: cargo run -p meshvia-control --example probe

use meshvia_control::{Command, ControlClient, ResponseBody};
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let client = match ControlClient::new() {
        Ok(client) => client,
        Err(error) => {
            eprintln!("{}", error);
            return ExitCode::FAILURE;
        }
    };
    match client.request(Command::Probe).await {
        Ok(ResponseBody::Probe { probe }) => match serde_json::to_string_pretty(&probe) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("serialize failed: {error}");
                ExitCode::FAILURE
            }
        },
        Ok(other) => {
            eprintln!("unexpected response: {other:?}");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!(
                "{}",
                serde_json::to_string_pretty(&error).unwrap_or_default()
            );
            ExitCode::FAILURE
        }
    }
}

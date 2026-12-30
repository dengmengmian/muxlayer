#![cfg(feature = "desktop")]
//! Qualification driver for the real Host Integration on an isolated HOME.
//! Ignored by default; invoked only by the R0.1 acceptance harness with
//! explicit isolated home/data/serve paths. It calls the exact product
//! functions the Desktop one-click flow calls.
use std::path::PathBuf;

use agentgate_lib::host_integration;

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var(name).unwrap_or_else(|_| panic!("missing {name}")))
}

fn host_id() -> String {
    std::env::var("R01_HOST").unwrap_or_else(|_| "codeleveler".into())
}

#[test]
#[ignore]
fn r01_host_setup_driver() {
    let home = env_path("R01_HOME");
    let data = env_path("R01_DATA");
    let serve = env_path("R01_SERVE");
    let repair = std::env::var("R01_REPAIR").ok().as_deref() == Some("1");
    let outcome = rt()
        .block_on(host_integration::setup_host(
            &home,
            &data,
            &serve,
            &host_id(),
            repair,
        ))
        .unwrap();
    println!("R01_RESULT:{}", serde_json::to_string(&outcome).unwrap());
}

#[test]
#[ignore]
fn r01_host_verify_driver() {
    let home = env_path("R01_HOME");
    let data = env_path("R01_DATA");
    let serve = env_path("R01_SERVE");
    let outcome = rt()
        .block_on(host_integration::verify_host(
            &home,
            &data,
            &serve,
            &host_id(),
        ))
        .unwrap();
    println!("R01_RESULT:{}", serde_json::to_string(&outcome).unwrap());
}

#[test]
#[ignore]
fn r01_host_remove_driver() {
    let home = env_path("R01_HOME");
    let data = env_path("R01_DATA");
    let serve = env_path("R01_SERVE");
    let force = std::env::var("R01_FORCE").ok().as_deref() == Some("1");
    let outcome = rt()
        .block_on(host_integration::remove_host(
            &home,
            &data,
            &serve,
            &host_id(),
            force,
        ))
        .unwrap();
    println!("R01_RESULT:{}", serde_json::to_string(&outcome).unwrap());
}

#[test]
#[ignore]
fn r01_host_status_driver() {
    let home = env_path("R01_HOME");
    let data = env_path("R01_DATA");
    let serve = env_path("R01_SERVE");
    let statuses = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(host_integration::host_statuses(&home, &data, &serve));
    println!("R01_RESULT:{}", serde_json::to_string(&statuses).unwrap());
}

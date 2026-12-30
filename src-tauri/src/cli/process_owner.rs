//! Internal process-owner supervisor entry point (macOS).
//!
//! Production adapters spawn the current executable with `--agentgate-process-owner`;
//! integration tests point `AGENTGATE_PROCESS_OWNER_BIN` at this small helper binary
//! because the Rust test harness cannot dispatch process-owner arguments itself.
fn main() {
    agentgate_lib::agent_gateway::dispatch_process_owner();
    eprintln!("agentgate-process-owner: missing --agentgate-process-owner arguments");
    std::process::exit(2);
}

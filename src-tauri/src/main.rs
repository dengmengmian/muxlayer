// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Detached system-proxy watchdog mode: restores the proxy snapshot after
    // the GUI process exits abnormally (SIGKILL/crash). Never starts Tauri.
    if muxlayer_network::service::run_proxy_watchdog_if_requested() {
        return;
    }
    agentgate_lib::agent_gateway::dispatch_process_owner();
    agentgate_lib::run()
}

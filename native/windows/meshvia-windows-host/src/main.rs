#[cfg(windows)]
fn main() {
    if let Err(error) = meshvia_windows_host::service::run_service() {
        eprintln!("MeshVia VPN host service failed: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This binary is the MeshVia Windows VPN service and only runs on Windows.");
    std::process::exit(2);
}

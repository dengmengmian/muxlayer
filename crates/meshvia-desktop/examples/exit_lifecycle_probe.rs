//! Native acceptance driver: typed stdio commands into the real DesktopService.
//! Uses a separate file identity/config and the explicitly started test Helper.
//! It is not a product RPC endpoint and never listens on a network socket.
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;

use meshvia_connect::identity::DeviceId;
use meshvia_desktop::DesktopService;
use meshvia_types::{MeshError, NetworkId};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IsolationMarker {
    version: u32,
    isolated_test: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Snapshot,
    Configure {
        url: String,
        public: String,
        name: String,
    },
    CreateNetwork {
        name: String,
    },
    Invite {
        network: NetworkId,
    },
    Join {
        invite: String,
    },
    JoinStatus {
        network: NetworkId,
        pending_id: String,
    },
    Pending {
        network: NetworkId,
    },
    Approve {
        network: NetworkId,
        pending_id: String,
    },
    Members {
        network: NetworkId,
    },
    Connect {
        network: NetworkId,
        peer: DeviceId,
    },
    Provider {
        network: NetworkId,
        enabled: bool,
    },
    Enable {
        network: NetworkId,
    },
    Stop {
        network: NetworkId,
    },
    ExitView {
        network: NetworkId,
    },
    Shutdown,
}

fn value<T: Serialize>(result: Result<T, MeshError>) -> Value {
    match result {
        Ok(data) => json!({"ok": true, "value": data}),
        Err(error) => json!({"ok": false, "error": error}),
    }
}

async fn dispatch(service: &DesktopService, command: Command) -> Value {
    match command {
        Command::Snapshot => json!({"ok": true, "value": {
            "desktop": service.snapshot().await,
            "exit": service.exit_session_view().await,
        }}),
        Command::Configure { url, public, name } => {
            if let Err(error) = service.set_device_name(name).await {
                return value::<()>(Err(error));
            }
            value(service.set_controller(url, public).await)
        }
        Command::CreateNetwork { name } => value(service.create_network(name).await),
        Command::Invite { network } => value(service.create_invite(network).await),
        Command::Join { invite } => value(service.request_join(invite).await),
        Command::JoinStatus {
            network,
            pending_id,
        } => value(service.join_status(network, pending_id).await),
        Command::Pending { network } => value(service.pending_joins(network).await),
        Command::Approve {
            network,
            pending_id,
        } => value(service.approve_join(network, pending_id).await),
        Command::Members { network } => value(service.members_view(network).await),
        Command::Connect { network, peer } => value(service.connect(network, peer).await),
        Command::Provider { network, enabled } => {
            value(service.exit_provider_set(network, enabled).await)
        }
        Command::Enable { network } => value(service.exit_session_enable(network, None).await),
        Command::Stop { network } => value(service.exit_session_stop(network).await),
        Command::ExitView { network } => value(service.exit_node_view(network).await),
        Command::Shutdown => value(service.disconnect().await),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Never let an accidental invocation take ownership of the installed
    // Helper, the GUI's identity, its network membership or its exit journal.
    if !matches!(
        std::env::var("MESHVIA_UTUN_SOCKET").as_deref(),
        Ok("/var/run/meshvia/p1c-isolated.sock" | "/var/run/meshvia/p1d-20261210.sock")
    ) {
        return Err("MESHVIA_UTUN_SOCKET must select the isolated test Helper".into());
    }
    let directory = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("state directory required")?,
    );
    if !directory.is_absolute() {
        return Err("test state directory must be absolute".into());
    }
    let marker = directory.join(".meshvia-exit-test.json");
    if std::fs::metadata(&marker)?.len() > 256 {
        return Err("isolation marker exceeds 256 bytes".into());
    }
    let marker: IsolationMarker = serde_json::from_slice(&std::fs::read(marker)?)?;
    if marker.version != 1 || !marker.isolated_test {
        return Err("state directory is not marked for isolated acceptance".into());
    }
    let service = DesktopService::open_with_options(directory, true).await?;
    println!("{}", json!({"ready": true}));
    std::io::stdout().flush()?;
    let input = std::io::stdin();
    let mut reader = input.lock();
    loop {
        let mut line = String::new();
        let bytes = reader.by_ref().take(65_537).read_line(&mut line)?;
        if bytes == 0 {
            break;
        }
        if bytes > 65_536 {
            return Err("test command exceeds 64 KiB".into());
        }
        let request: Request = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(error) => {
                println!("{}", json!({"ok": false, "error": error.to_string()}));
                std::io::stdout().flush()?;
                continue;
            }
        };
        let shutdown = matches!(request.command, Command::Shutdown);
        let result = dispatch(&service, request.command).await;
        println!("{}", json!({"id": request.id, "result": result}));
        std::io::stdout().flush()?;
        if shutdown {
            break;
        }
    }
    Ok(())
}

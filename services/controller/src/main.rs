use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let mut listen = "127.0.0.1:9531".to_owned();
    let mut state = "p1-controller-state.json".to_owned();
    let mut key = "p1-controller.key".to_owned();
    let mut relay_endpoint = String::new();
    let mut relay_wss_url = String::new();
    let mut relay_admin = String::new();
    let mut lease_ttl_ms = meshvia_connect::control::AUTHORIZATION_LEASE_MS;
    let mut event_wait_ms = meshvia_connect::control::EVENT_LONG_POLL_MS;
    let mut relay_ticket_ttl_ms = meshvia_connect::control::RELAY_TICKET_TTL_MS;
    let mut exit_grant_ttl_ms = meshvia_gateway::exit_control::DEFAULT_EXIT_GRANT_TTL_MS;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--listen" => listen = arguments.next().expect("--listen requires a value"),
            "--state" => state = arguments.next().expect("--state requires a value"),
            "--key" => key = arguments.next().expect("--key requires a value"),
            "--relay" => relay_endpoint = arguments.next().expect("--relay requires a value"),
            "--relay-wss-url" => {
                relay_wss_url = arguments.next().expect("--relay-wss-url requires a value")
            }
            "--relay-admin" => {
                relay_admin = arguments.next().expect("--relay-admin requires a value")
            }
            "--lease-ttl" => {
                let seconds: u64 = arguments
                    .next()
                    .expect("--lease-ttl requires seconds")
                    .parse()
                    .expect("--lease-ttl must be seconds");
                lease_ttl_ms = seconds * 1000;
            }
            "--event-wait-ms" => {
                event_wait_ms = arguments
                    .next()
                    .expect("--event-wait-ms requires milliseconds")
                    .parse()
                    .expect("--event-wait-ms must be milliseconds");
            }
            "--relay-ticket-ttl" => {
                relay_ticket_ttl_ms = arguments
                    .next()
                    .expect("--relay-ticket-ttl requires seconds")
                    .parse::<u64>()
                    .expect("--relay-ticket-ttl must be seconds")
                    * 1000;
            }
            "--exit-grant-ttl" => {
                exit_grant_ttl_ms = arguments
                    .next()
                    .expect("--exit-grant-ttl requires seconds")
                    .parse::<u64>()
                    .expect("--exit-grant-ttl must be seconds")
                    * 1000;
            }
            other => {
                eprintln!("unknown argument {other:?}");
                std::process::exit(2);
            }
        }
    }
    let controller = match meshvia_controller::Controller::open(
        PathBuf::from(&state),
        PathBuf::from(&key),
        relay_endpoint,
    ) {
        Ok(controller) => controller,
        Err(error) => {
            eprintln!(
                "controller failed: {}",
                serde_json::to_string(&error).unwrap_or_else(|_| error.to_string())
            );
            std::process::exit(1);
        }
    };
    controller.set_lease_ttl_ms(lease_ttl_ms);
    controller.set_event_wait_ms(event_wait_ms);
    controller.set_relay_ticket_ttl_ms(relay_ticket_ttl_ms);
    controller.set_exit_grant_ttl_ms(exit_grant_ttl_ms);
    controller.set_relay_wss_url(Some(relay_wss_url));
    if !relay_admin.is_empty() {
        controller.set_relay_admin(relay_admin);
    }
    meshvia_controller::print_controller_public(&controller);
    println!("listen={listen}");
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("binding {listen} failed: {error}");
            std::process::exit(1);
        }
    };
    println!("controller_ready=true");
    if let Err(error) = axum::serve(listener, meshvia_controller::router(controller)).await {
        eprintln!("controller server failed: {error}");
        std::process::exit(1);
    }
}

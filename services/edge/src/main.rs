//! Local health-only HTTP skeleton. Not a production control plane.
use axum::routing::get;

const SERVICE_NAME: &str = "edge";
const SERVICE_VERSION: &str = env!("CARGO_PKG_VERSION");
const PROTOCOL_DOMAIN: &str = "PUBLISH/1";

#[tokio::main]
async fn main() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:9533")
        .await
        .expect("unable to bind edge dev health endpoint");
    let app = axum::Router::new().route(
        "/healthz",
        get(|| async {
            axum::Json(serde_json::json!({
                "service": SERVICE_NAME,
                "service_version": SERVICE_VERSION,
                "protocol_domain": PROTOCOL_DOMAIN,
                "status": "bootstrap-only"
            }))
        }),
    );
    axum::serve(listener, app)
        .await
        .expect("edge health server failed");
}

use std::net::SocketAddr;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let addr: SocketAddr = std::env::var("WP_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()
        .expect("WP_LISTEN must be host:port");
    let state = wp_server::state_from_env().await?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "wp-server listening");
    axum::serve(listener, wp_server::app(state)).await?;
    Ok(())
}

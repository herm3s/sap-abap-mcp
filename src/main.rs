use clap::Parser;
use sap_abap_mcp::config::{Cli, ConnectionType, SapConfig};
use sap_abap_mcp::mcp;
use sap_abap_mcp::transport::http::HttpTransport;
use sap_abap_mcp::transport::rfc::RfcTransport;
use sap_abap_mcp::transport::AdtTransport;
use std::process::ExitCode;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    if let Err(err) = run().await {
        tracing::error!(error = %err, "sap-abap-mcp failed");
        eprintln!("Error: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

async fn run() -> sap_abap_mcp::error::Result<()> {
    let cli = Cli::parse();
    let config = SapConfig::from_cli(&cli)?;

    let transport: Arc<dyn AdtTransport> = match config.connection_type {
        ConnectionType::Http => Arc::new(HttpTransport::new(&config)?),
        ConnectionType::Rfc => Arc::new(RfcTransport::new(&config)?),
    };

    tracing::info!(
        connection = ?config.connection_type,
        readonly = config.readonly,
        user = %config.username,
        "Starting sap-abap-mcp stdio server"
    );

    let serve_fut = mcp::serve_stdio(Arc::clone(&transport), Arc::new(config));

    let res = tokio::select! {
        r = serve_fut => r,
        sig = tokio::signal::ctrl_c() => {
            if let Err(e) = sig {
                tracing::warn!(error = %e, "Failed listening for Ctrl+C");
            } else {
                tracing::info!("Received Ctrl+C; shutting down");
            }
            Ok(())
        }
    };

    transport.close().await;
    res
}

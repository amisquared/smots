mod config;
mod index;
mod los;
mod metadata;
mod server;
mod sidecar;
mod zip;

use std::sync::{Arc, RwLock};
use std::time::Duration;

use server::AppState;

const RESCAN_INTERVAL: Duration = Duration::from_secs(60);

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = config::Config::from_file("config.toml")?;

    let index = index::scan(&cfg.builds_dir, &cfg);
    let state = AppState {
        index: Arc::new(RwLock::new(index)),
        builds_dir: cfg.builds_dir.clone(),
    };

    spawn_rescan(state.clone(), cfg.clone());

    let app = server::router(state);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", cfg.port)).await?;
    println!("listening on http://{}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}

fn spawn_rescan(state: AppState, cfg: config::Config) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(RESCAN_INTERVAL);
        ticker.tick().await; // consume the immediate first tick
        loop {
            ticker.tick().await;
            let cfg = cfg.clone();
            let result =
                tokio::task::spawn_blocking(move || index::scan(&cfg.builds_dir, &cfg)).await;
            match result {
                Ok(new_index) => {
                    if let Ok(mut guard) = state.index.write() {
                        *guard = new_index;
                    }
                }
                Err(err) => eprintln!("rescan failed: {err}"),
            }
        }
    });
}

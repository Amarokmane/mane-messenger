//! Точка входа сервера Messenger.

mod audit;
mod auth;
mod backgrounds;
mod chat;
mod config;
mod db;
mod error;
mod events;
mod files;
mod gifs;
mod http;
mod invites;
mod links;
mod metrics;
mod privacy;
mod push;
mod ratelimit;
mod stickers;
mod users;
mod ws;

#[cfg(test)]
mod tests;

use std::{error::Error, net::SocketAddr};

use tracing_subscriber::EnvFilter;

use crate::config::{Config, LogFormat};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.first().map(String::as_str) == Some("vapid") {
        if args.len() > 1 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "usage: mm-server vapid",
            )
            .into());
        }
        let (public, private) = push::generate_vapid();
        println!("MM_VAPID_PUBLIC_KEY={public}");
        println!("MM_VAPID_PRIVATE_KEY={private}");
        println!("MM_VAPID_SUBJECT=mailto:you@example.com");
        return Ok(());
    }

    if args.first().map(String::as_str) == Some("reset-password") {
        let email = args.get(1).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "usage: mm-server reset-password <email>",
            )
        })?;
        if args.len() > 2 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "usage: mm-server reset-password <email>",
            )
            .into());
        }

        let path = config::db_path_from_env();
        let pool = db::init(&path).await?;
        let token = auth::cli_reset_password(&pool, email).await?;
        println!("{token}");
        pool.close().await;
        return Ok(());
    }

    if !args.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "usage: mm-server [vapid | reset-password <email>]",
        )
        .into());
    }

    let config = Config::from_env();
    init_tracing(&config);

    tracing::info!(
        db = %config.db_path.display(),
        bind = %config.bind,
        public_url = %config.public_url,
        registration = %config.registration,
        cookie_secure = config.cookie_secure,
        trust_proxy = config.trust_proxy,
        invite_set = !config.invite.is_empty(),
        signup_code_set = config.signup_code.is_some(),
        push_enabled = config.vapid_public_key.is_some() && config.vapid_private_key.is_some(),
        "starting mm-server"
    );

    let pool = db::init(&config.db_path).await?;
    let storage = files::Storage::from_db_path(&config.db_path);
    let bind = config.bind;
    let app = http::router(pool.clone(), config).await?;
    files::spawn_cleanup(pool.clone(), storage);

    let listener = tokio::net::TcpListener::bind(bind).await?;
    tracing::info!(address = %listener.local_addr()?, "listening");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;

    pool.close().await;
    tracing::info!("stopped");
    Ok(())
}

fn init_tracing(config: &Config) {
    let filter = EnvFilter::try_new(&config.log).unwrap_or_else(|err| {
        panic!("invalid MM_LOG filter {:?}: {err}", config.log);
    });

    match config.log_format {
        LogFormat::Pretty => tracing_subscriber::fmt().with_env_filter(filter).init(),
        LogFormat::Json => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .json()
            .init(),
    }
}

async fn shutdown_signal() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        tracing::error!(error = %err, "failed to listen for Ctrl+C");
        return;
    }
    tracing::info!("shutdown signal received");
}

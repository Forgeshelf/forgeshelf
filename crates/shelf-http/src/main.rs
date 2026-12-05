//! `forgeshelf` binary: starts the HTTP server.

use actix_web::middleware::{Logger, from_fn};
use actix_web::{App, HttpServer, web};
use shelf_http::config::{Config, IN_MEMORY_DATABASE_URL};
use shelf_http::{build_cors, configure, request_id};

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    env_logger::init_from_env(env_logger::Env::new().default_filter_or("info"));

    let config = Config::from_env().unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(1);
    });
    if config.dev_mode {
        log::warn!("FORGESHELF_DEV_MODE is on: CORS accepts any origin");
    }
    if config.database_url == IN_MEMORY_DATABASE_URL {
        log::warn!("using an in-memory database, wiped on every restart");
    }

    let db = shelf_persistence::connect(&config.database_url)
        .await
        .map_err(|e| std::io::Error::other(format!("database connection failed: {e}")))?;
    shelf_persistence::run_migrations(&db)
        .await
        .map_err(|e| std::io::Error::other(format!("migrations failed: {e}")))?;
    log::info!("database ready, migrations applied");
    let db = web::Data::new(db);
    log::info!(
        "Forgeshelf {} listening on {}",
        env!("CARGO_PKG_VERSION"),
        config.bind_addr
    );

    let bind_addr = config.bind_addr.clone();
    HttpServer::new(move || {
        App::new()
            .wrap(build_cors(&config))
            .wrap(from_fn(request_id::assign))
            .wrap(Logger::new("%r %s %Dms %{x-request-id}o"))
            .app_data(db.clone())
            .configure(configure)
    })
    .bind(&bind_addr)?
    .run()
    .await
}

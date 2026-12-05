//! `forgeshelf` binary: starts the HTTP server.

use actix_web::middleware::{Logger, from_fn};
use actix_web::{App, HttpServer};
use shelf_http::config::Config;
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
            .configure(configure)
    })
    .bind(&bind_addr)?
    .run()
    .await
}

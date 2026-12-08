mod analysis_files;
mod auth;
mod composio;
mod db;
mod discovery_cache;
mod error;
mod icypeas;
mod meter;
mod mission_reports;
mod model;
mod odoo;
mod platform;
mod portraits;
mod price_watch;
mod provider;
mod reconcile;
mod review_requests;
mod run;
mod schedules;
mod work;
mod workspace_setup;

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderValue, header},
    routing::{get, post},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{
    collections::HashMap,
    env, fs,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, Semaphore};
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
};

#[derive(Clone)]
struct App {
    pool: PgPool,
    config: Arc<provider::Config>,
    price_watch: Arc<price_watch::Watch>,
    catalog_cache: Arc<composio::PageCache>,
    discovery_cache: Arc<discovery_cache::DiscoveryCache>,
    origin: String,
    encryption_key: [u8; 32],
    event_key: [u8; 32],
    http: reqwest::Client,
    dummy_hash: String,
    run_slots: Arc<Semaphore>,
    source_slots: Arc<Semaphore>,
    login_slots: Arc<Semaphore>,
    login_attempts: Arc<Mutex<HashMap<String, (Instant, u8)>>>,
}

#[derive(Deserialize)]
struct Local {
    encryption_key: String,
    event_key: String,
}

fn read_file<T: DeserializeOwned>(name: &str) -> anyhow::Result<T> {
    let bytes = fs::read(name)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::symlink_metadata(name)?.permissions().mode() & 0o077 != 0 {
            anyhow::bail!("A private alpha file has group or other permissions.");
        }
    }
    Ok(serde_json::from_slice(&bytes)?)
}
fn variable(name: &str) -> anyhow::Result<String> {
    Ok(env::var(name)?)
}

async fn readiness(State(app): State<App>) -> error::Result<Json<Value>> {
    sqlx::query("SELECT version FROM workspaces LIMIT 1")
        .execute(&app.pool)
        .await?;
    Ok(Json(
        json!({"ready":true,"database":"alpha-postgresql","managedMode":app.config.managed_mode,
            "managedLiveReady": app.config.managed_mode == "live" && !app.price_watch.blocked() && app.config.managed_ready(chrono::Utc::now()),
            "managedPriceMonitor":app.config.managed_tariff.as_ref().map(|_| app.price_watch.status())}),
    ))
}

#[tokio::main]
async fn main() {
    if let Err(error) = start().await {
        // Startup paths and driver details can contain local configuration.
        let category = if error.is::<sqlx::Error>() {
            "database"
        } else {
            "configuration or listener"
        };
        eprintln!(
            "Sydekyks alpha startup stopped. Check the dedicated {category} and private settings."
        );
        std::process::exit(1);
    }
}

fn public_origin(value: &str) -> anyhow::Result<String> {
    let url = reqwest::Url::parse(value)?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        anyhow::bail!("Expected a public HTTPS origin.");
    }
    Ok(url.origin().ascii_serialization())
}

async fn start() -> anyhow::Result<()> {
    let public = env::var("SYDEKYKS_PUBLIC_ORIGIN")
        .ok()
        .map(|value| public_origin(&value))
        .transpose()?;
    let hosted = public.is_some();
    let config_file = variable("ALPHA_CONFIG_FILE")?;
    let mut config: provider::Config = read_file(&config_file)?;
    if let Some(file) = &config.managed_tariff_file {
        let path = std::path::Path::new(&config_file).with_file_name(file);
        config.managed_tariff = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<meter::Tariff>(&bytes).ok())
            .filter(|r| r.valid(&config.deepseek_model));
    }
    let local: Local = read_file(&variable("ALPHA_LOCAL_FILE")?)?;
    if !matches!(config.managed_mode.as_str(), "test" | "live")
        || config.openai_model.len() > 120
        || config.deepseek_model.len() > 120
    {
        anyhow::bail!("Invalid alpha provider configuration.");
    }
    if hosted
        && (config.managed_mode != "live"
            || config.allow_test_byok
            || env::var_os("ALPHA_ACCOUNTS_FILE").is_some())
    {
        anyhow::bail!("Hosted installations require live providers and manual provisioning.");
    }
    let pool = PgPoolOptions::new()
        .max_connections(16)
        .acquire_timeout(Duration::from_secs(6))
        .connect(&variable("ALPHA_DATABASE_URL")?)
        .await?;
    sqlx::migrate!().run(&pool).await?;
    platform::initialize(&pool).await?;
    if !hosted {
        db::seed(&pool, read_file(&variable("ALPHA_ACCOUNTS_FILE")?)?).await?;
    }
    let mut args = env::args().skip(1);
    if let Some(action) = args.next() {
        let path = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("Private request required."))?;
        let result = match action.as_str() {
            "provision" => db::provision(&pool, read_file(&path)?).await,
            "create-workspace" => workspace_setup::create(&pool, read_file(&path)?).await,
            "fund" => db::fund(&pool, read_file(&path)?).await,
            "reconcile" => reconcile::apply(&pool, read_file(&path)?).await,
            _ => anyhow::bail!("Unknown alpha command."),
        };
        if let Err(error) = result {
            eprintln!("{}", error.1);
            anyhow::bail!("Manual alpha operation rejected.");
        }
        println!("Manual alpha operation saved.");
        return Ok(());
    }
    let port = variable("ALPHA_PORT")?.parse::<u16>()?;
    let watch_model = if config.managed_tariff.is_some() && config.managed_mode == "live" {
        &config.deepseek_model
    } else {
        ""
    };
    let price_watch = Arc::new(price_watch::Watch::load(&pool, watch_model).await?);
    let app = App {
        price_watch,
        catalog_cache: Default::default(),
        discovery_cache: Default::default(),
        pool,
        config: Arc::new(config),
        origin: public.unwrap_or_else(|| format!("http://127.0.0.1:{port}")),
        encryption_key: hex::decode(local.encryption_key)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("Invalid private key length."))?,
        event_key: hex::decode(local.event_key)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("Invalid private key length."))?,
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        dummy_hash: auth::hash("unused timing dummy")
            .map_err(|_| anyhow::anyhow!("Unable to initialize password verification."))?,
        run_slots: Arc::new(Semaphore::new(8)),
        source_slots: Arc::new(Semaphore::new(4)),
        login_slots: Arc::new(Semaphore::new(4)),
        login_attempts: Arc::new(Mutex::new(HashMap::new())),
    };
    run::recover(&app, chrono::Utc::now() - chrono::Duration::minutes(2))
        .await
        .map_err(|_| anyhow::anyhow!("Unable to recover unsettled runs."))?;
    if app.config.managed_mode == "live" && app.config.managed_tariff.is_some() {
        tokio::spawn(price_watch::monitor(app.clone()));
    }
    if app.config.managed_mode == "live"
        && app.config.managed_tariff_file.is_some()
        && app.config.managed_tariff.is_none()
    {
        tokio::spawn(price_watch::notify_operator(
            "Unable to load the approved tariff. Check the operator pricing file.",
        ));
    }
    let monitor = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            let _ = run::recover(&monitor, chrono::Utc::now() - chrono::Duration::minutes(2)).await;
            let _ = sqlx::query("DELETE FROM sessions WHERE expires_at<=now()")
                .execute(&monitor.pool)
                .await;
        }
    });
    tokio::spawn(schedules::worker(app.clone()));
    let frontend = variable("ALPHA_FRONTEND")?;
    let site = ServeDir::new(&frontend).fallback(ServeFile::new(format!("{frontend}/index.html")));
    let api = Router::new()
        .merge(platform::router())
        .merge(analysis_files::router())
        .merge(odoo::router())
        .merge(portraits::router())
        .route("/health", get(|| async { Json(json!({"status":"ok"})) }))
        .route("/ready", get(readiness))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/session", get(auth::session))
        .route("/workspaces/{workspace}", get(work::view))
        .route(
            "/workspaces/{workspace}/agents/{agent}/schedule",
            get(schedules::get).post(schedules::save),
        )
        .route("/workspaces/{workspace}/commands", post(work::apply))
        .route("/workspaces/{workspace}/app-catalog", get(composio::page))
        .route(
            "/workspaces/{workspace}/app-connections",
            get(composio::connections),
        )
        .route(
            "/workspaces/{workspace}/app-connections/{slug}/{action}",
            post(composio::update),
        )
        .route("/workspaces/{workspace}/runs", post(run::request))
        .route(
            "/workspaces/{workspace}/agents/{agent}/capture-event",
            post(run::capture),
        )
        .route(
            "/events/{workspace}/{connection}/{agent}",
            post(run::signed_event),
        )
        .route(
            "/workspaces/{workspace}/composio/{action}",
            post(composio::manage),
        )
        .fallback(|| async { error::Error::missing() })
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ));
    let router=Router::new().nest("/api",api).fallback_service(site)
        .layer(SetResponseHeaderLayer::if_not_present(header::X_CONTENT_TYPE_OPTIONS,HeaderValue::from_static("nosniff")))
        .layer(SetResponseHeaderLayer::if_not_present(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static("default-src 'self'; connect-src 'self' https://4d4f16c61d89ec64e760039c4ec50717.r2.cloudflarestorage.com; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https://logos.composio.dev; font-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'")))
        .layer(SetResponseHeaderLayer::if_not_present(header::REFERRER_POLICY,HeaderValue::from_static("no-referrer")))
        .with_state(app);
    let bind = if hosted {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    let listener = tokio::net::TcpListener::bind(SocketAddr::from((bind, port))).await?;
    println!("Sydekyks listening on {bind}:{port}");
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod hosted_tests {
    use super::*;
    #[test]
    fn public_url_requires_an_https_origin() {
        assert_eq!(
            public_origin("https://app.sydekyks.com/").unwrap(),
            "https://app.sydekyks.com"
        );
        for invalid in [
            "http://app.sydekyks.com",
            "https://example.test/a",
            "https://user@example.test",
            "https://example.test/?x=1",
            "",
        ] {
            assert!(public_origin(invalid).is_err());
        }
    }
}

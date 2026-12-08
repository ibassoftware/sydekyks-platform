//! Tenant-scoped Odoo 11 JSON-RPC with explicit, bounded business operations.
pub(crate) mod actions;
pub(crate) mod bills;
mod records;
use crate::{
    App, auth, db,
    error::{Error, Result},
    model::Role,
    provider, work,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, post},
};
use chrono::{NaiveDate, TimeZone};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub const APP: &str = "odoo11";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_RESPONSE: usize = 256_000;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    database: String,
    username: String,
    #[serde(with = "password")]
    password: Zeroizing<String>,
}
mod password {
    use serde::{Deserialize, Deserializer, Serializer};
    use zeroize::Zeroizing;

    pub fn serialize<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Zeroizing<String>, D::Error> {
        String::deserialize(input).map(Zeroizing::new)
    }
}

impl Credentials {
    fn validate(&self) -> Result<()> {
        if self.database.is_empty()
            || self.database.len() > 63
            || !self
                .database
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            || self.username.trim() != self.username
            || self.username.is_empty()
            || self.username.len() > 254
            || self.username.chars().any(char::is_control)
            || self.password.is_empty()
            || self.password.len() > 1024
            || self.password.chars().any(char::is_control)
        {
            return Err(Error::bad(
                "Check the iBAS database name, login and password.",
            ));
        }
        Ok(())
    }
}

#[derive(sqlx::FromRow)]
pub struct Connection {
    pub revision: Uuid,
    origin: String,
    company_id: i64,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}
impl Connection {
    async fn session(&self, app: &App, workspace: &str) -> Result<Session> {
        let data = Zeroizing::new(provider::decrypt(
            app,
            &purpose(workspace),
            &self.nonce,
            &self.ciphertext,
        )?);
        let credentials: Credentials = serde_json::from_str(&data)
            .map_err(|_| Error::unavailable("Reconnect iBAS in Connections."))?;
        let client = Rpc::build(app, &self.origin).await?;
        let uid = client.authenticate(&credentials).await?;
        Ok(Session {
            client,
            credentials,
            uid,
        })
    }
}

fn purpose(workspace: &str) -> String {
    format!("odoo-11/{workspace}")
}

fn https_origin(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.host_str().is_some_and(|host| {
            host.contains('.')
                && !host.ends_with('.')
                && !host.contains(':')
                && host.parse::<IpAddr>().is_err()
        })
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

fn approved(app: &App, value: &str) -> Option<Url> {
    let candidate = https_origin(value)?;
    app.config
        .odoo_allowed_origins
        .iter()
        .filter_map(|origin| https_origin(origin))
        .any(|origin| origin == candidate)
        .then_some(candidate)
}

fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_broadcast()
                && !ip.is_documentation()
                && a > 0
                && a < 224
                && !matches!(
                    (a, b, c),
                    (100, 64..=127, _) | (192, 0, 0 | 2) | (192, 88, 99) | (198, 18 | 19, _)
                )
        }
        IpAddr::V6(ip) => {
            let [prefix, subnet, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&prefix)
                && !(prefix == 0x2001 && subnet <= 0x01ff)
                && !(prefix == 0x2001 && subnet == 0x0db8)
                && prefix != 0x2002
                && prefix != 0x3fff
        }
    }
}

struct Rpc {
    http: Client,
    endpoint: Url,
}

fn unavailable() -> Error {
    Error::unavailable("Could not verify the iBAS server response.")
}

#[derive(Debug)]
enum RpcFailure {
    Unavailable,
    Rejected,
}
impl From<RpcFailure> for Error {
    fn from(value: RpcFailure) -> Self {
        match value {
            RpcFailure::Unavailable => unavailable(),
            RpcFailure::Rejected => Error::conflict(
                "iBAS rejected the request. Check the connection and record permissions.",
            ),
        }
    }
}

impl Rpc {
    async fn build(app: &App, origin: &str) -> Result<Self> {
        let origin = approved(app, origin).ok_or_else(|| {
            Error::bad("Use an HTTPS iBAS server approved by the platform operator.")
        })?;
        let host = origin.host_str().ok_or_else(unavailable)?;
        let addresses: Vec<SocketAddr> =
            tokio::time::timeout(Duration::from_secs(3), tokio::net::lookup_host((host, 443)))
                .await
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable())?
                .take(32)
                .collect();
        if addresses.is_empty()
            || addresses
                .iter()
                .any(|address| !public_address(address.ip()))
        {
            return Err(unavailable());
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .resolve_to_addrs(host, &addresses)
            .connect_timeout(Duration::from_secs(3))
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| unavailable())?;
        let endpoint = origin.join("jsonrpc").map_err(|_| unavailable())?;
        Ok(Self { http, endpoint })
    }

    async fn call(
        &self,
        service: &str,
        method: &str,
        args: Value,
    ) -> std::result::Result<Value, RpcFailure> {
        let id = Uuid::new_v4().to_string();
        let body = json!({
            "jsonrpc": "2.0", "id": id, "method": "call",
            "params": {"service": service, "method": method, "args": args}
        });
        let mut response = self
            .http
            .post(self.endpoint.clone())
            .json(&body)
            .send()
            .await
            .map_err(|_| RpcFailure::Unavailable)?;
        if !response.status().is_success() {
            return Err(RpcFailure::Unavailable);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| RpcFailure::Unavailable)?
        {
            if bytes.len() + chunk.len() > MAX_RESPONSE {
                return Err(RpcFailure::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        let mut envelope: Value =
            serde_json::from_slice(&bytes).map_err(|_| RpcFailure::Unavailable)?;
        if envelope["id"].as_str() != Some(&id) || envelope["jsonrpc"] != "2.0" {
            return Err(RpcFailure::Unavailable);
        }
        if envelope.get("error").is_some() && envelope.get("result").is_none() {
            return Err(RpcFailure::Rejected);
        }
        if envelope.get("result").is_none() || envelope.get("error").is_some() {
            return Err(RpcFailure::Unavailable);
        }
        Ok(envelope["result"].take())
    }

    async fn version(&self) -> Result<()> {
        let server = self.call("common", "version", json!([])).await?;
        if server["server_version_info"][0].as_i64() != Some(11) {
            return Err(Error::bad("Connect an Odoo 11 or iBAS 11 instance."));
        }
        Ok(())
    }

    async fn authenticate(&self, credentials: &Credentials) -> Result<i64> {
        self.call(
            "common",
            "authenticate",
            json!([
                credentials.database,
                credentials.username,
                credentials.password.as_str(),
                {}
            ]),
        )
        .await?
        .as_i64()
        .filter(|uid| *uid > 0)
        .ok_or_else(|| Error::bad("iBAS could not authenticate this database and login."))
    }
}

struct Session {
    client: Rpc,
    credentials: Credentials,
    uid: i64,
}
impl Session {
    async fn execute(
        &self,
        model: &str,
        method: &str,
        positional: Value,
        options: Value,
    ) -> std::result::Result<Value, RpcFailure> {
        self.client
            .call(
                "object",
                "execute_kw",
                json!([
                    self.credentials.database,
                    self.uid,
                    self.credentials.password.as_str(),
                    model,
                    method,
                    positional,
                    options
                ]),
            )
            .await
    }

    async fn company(&self) -> Result<i64> {
        let rows = self
            .execute(
                "res.users",
                "read",
                json!([[self.uid]]),
                json!({"fields":["company_id"]}),
            )
            .await?;
        rows[0]["company_id"][0]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or_else(|| Error::bad("Set a default company for the iBAS integration user."))
    }

    async fn verify(&self) -> Result<i64> {
        let company = self.company().await?;
        let can_read = self
            .execute(
                "crm.lead",
                "check_access_rights",
                json!(["read"]),
                json!({"raise_exception":false}),
            )
            .await?;
        if can_read.as_bool() != Some(true) {
            return Err(Error::bad("Grant the iBAS user read access to CRM leads."));
        }
        Ok(company)
    }
}

pub fn enabled(app: &App) -> bool {
    app.config
        .odoo_allowed_origins
        .iter()
        .any(|origin| https_origin(origin).is_some())
}

pub async fn configured(app: &App, workspace: &str) -> Result<bool> {
    if !enabled(app) {
        return Ok(false);
    }
    let origin: Option<String> =
        sqlx::query_scalar("SELECT origin FROM odoo_connections WHERE workspace=$1")
            .bind(workspace)
            .fetch_optional(&app.pool)
            .await?;
    Ok(origin.is_some_and(|origin| approved(app, &origin).is_some()))
}

pub async fn connection(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
) -> Result<Option<Connection>> {
    Ok(
        sqlx::query_as("SELECT revision, origin, company_id, nonce, ciphertext FROM odoo_connections WHERE workspace=$1 FOR SHARE")
            .bind(workspace)
            .fetch_optional(&mut **tx)
            .await?,
    )
}

async fn owner_tx<'a>(
    app: &'a App,
    workspace: &str,
    account: Uuid,
    lock: bool,
) -> Result<Transaction<'a, Postgres>> {
    let mut tx = app.pool.begin().await?;
    let (ws, _) = db::load(&mut tx, workspace, lock).await?;
    let actor = db::actor(&mut tx, &ws, account).await?;
    work::allow(actor.role == Role::Owner && !actor.invited)?;
    Ok(tx)
}

async fn owner(app: &App, workspace: &str, headers: &HeaderMap) -> Result<Uuid> {
    if !enabled(app) {
        return Err(Error::missing());
    }
    let account = auth::account(app, headers).await?;
    db::membership(&app.pool, workspace, account).await?;
    Ok(account)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    origin: String,
    credentials: Credentials,
    revision: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    revision: Uuid,
}

pub fn router() -> Router<App> {
    Router::new()
        .merge(actions::router())
        .merge(bills::router())
        .route(
            "/workspaces/{workspace}/odoo-connection",
            get(details).post(save),
        )
        .route(
            "/workspaces/{workspace}/odoo-connection/test",
            post(test_saved),
        )
        .route(
            "/workspaces/{workspace}/odoo-connection/disconnect",
            post(disconnect),
        )
}

async fn details(
    State(app): State<App>,
    Path(workspace): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let account = owner(&app, &workspace, &headers).await?;
    let mut tx = owner_tx(&app, &workspace, account, false).await?;
    let row: Option<(String, Uuid)> =
        sqlx::query_as("SELECT origin,revision FROM odoo_connections WHERE workspace=$1")
            .bind(&workspace)
            .fetch_optional(&mut *tx)
            .await?;
    Ok(Json(match row {
        Some((origin, revision)) => {
            json!({"connected":approved(&app,&origin).is_some(),"origin":origin,"revision":revision})
        }
        None => json!({"connected":false}),
    }))
}

async fn save(
    State(app): State<App>,
    Path(workspace): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Save>,
) -> Result<Json<Value>> {
    auth::same_origin(&app, &headers)?;
    let account = owner(&app, &workspace, &headers).await?;
    owner_tx(&app, &workspace, account, false)
        .await?
        .commit()
        .await?;
    let origin = approved(&app, &input.origin)
        .ok_or_else(|| Error::bad("Use an HTTPS iBAS server approved by the platform operator."))?;
    input.credentials.validate()?;
    let _slot = app
        .source_slots
        .try_acquire()
        .map_err(|_| Error::unavailable("Connection verification is busy. Try again shortly."))?;
    let client = Rpc::build(&app, origin.as_str()).await?;
    client.version().await?;
    let uid = client.authenticate(&input.credentials).await?;
    let session = Session {
        client,
        credentials: input.credentials,
        uid,
    };
    let company = session.verify().await?;
    let secret = Zeroizing::new(serde_json::to_string(&session.credentials)?);
    let (nonce, ciphertext) = provider::encrypt(&app, &purpose(&workspace), &secret)?;
    let revision = Uuid::new_v4();
    let mut tx = owner_tx(&app, &workspace, account, true).await?;
    let current = connection(&mut tx, &workspace).await?;
    if current.as_ref().map(|value| value.revision) != input.revision {
        return Err(Error::conflict(
            "This connection changed. Reopen it before saving.",
        ));
    }
    sqlx::query("INSERT INTO odoo_connections(workspace,nonce,ciphertext,origin,company_id,revision) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(workspace) DO UPDATE SET nonce=excluded.nonce,ciphertext=excluded.ciphertext,origin=excluded.origin,company_id=excluded.company_id,revision=excluded.revision,checked_at=now()")
        .bind(&workspace).bind(nonce).bind(ciphertext).bind(origin.as_str()).bind(company).bind(revision).execute(&mut *tx).await?;
    audit(&mut tx, &workspace, account, "connect").await?;
    tx.commit().await?;
    Ok(Json(
        json!({"connected":true,"origin":origin.as_str(),"revision":revision}),
    ))
}

async fn test_saved(
    State(app): State<App>,
    Path(workspace): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Revision>,
) -> Result<Json<Value>> {
    auth::same_origin(&app, &headers)?;
    let account = owner(&app, &workspace, &headers).await?;
    let _slot = app
        .source_slots
        .try_acquire()
        .map_err(|_| Error::unavailable("Connection verification is busy. Try again shortly."))?;
    let mut tx = owner_tx(&app, &workspace, account, true).await?;
    let row = connection(&mut tx, &workspace)
        .await?
        .filter(|row| row.revision == input.revision)
        .ok_or_else(|| Error::conflict("This connection changed. Reopen it before testing."))?;
    let session = row.session(&app, &workspace).await?;
    session.client.version().await?;
    if session.verify().await? != row.company_id {
        return Err(Error::conflict(
            "The iBAS user’s company changed. Reconnect iBAS.",
        ));
    }
    tx.commit().await?;
    Ok(Json(
        json!({"connected":true,"origin":row.origin,"revision":row.revision}),
    ))
}

async fn disconnect(
    State(app): State<App>,
    Path(workspace): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Revision>,
) -> Result<Json<Value>> {
    auth::same_origin(&app, &headers)?;
    let account = owner(&app, &workspace, &headers).await?;
    let mut tx = owner_tx(&app, &workspace, account, true).await?;
    if sqlx::query("DELETE FROM odoo_connections WHERE workspace=$1 AND revision=$2")
        .bind(&workspace)
        .bind(input.revision)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        != 1
    {
        return Err(Error::conflict(
            "This connection changed. Reopen it before disconnecting.",
        ));
    }
    audit(&mut tx, &workspace, account, "disconnect").await?;
    tx.commit().await?;
    Ok(Json(json!({"connected":false})))
}

async fn audit(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    account: Uuid,
    action: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO odoo_connection_events(workspace,event,actor,action) VALUES($1,$2,$3,$4)",
    )
    .bind(workspace)
    .bind(Uuid::new_v4())
    .bind(account)
    .bind(action)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Contacts,
    Quotes,
    Pipeline,
    Bookings,
    Suppliers,
    VendorBills,
    VendorAccount,
    ServiceHistory,
    DeliveryBilling,
    Receivable,
    PrepareLeads,
    PrepareDraftBill,
}
impl Operation {
    pub const ALL: [Self; 12] = [
        Self::Contacts,
        Self::Quotes,
        Self::Pipeline,
        Self::Bookings,
        Self::Suppliers,
        Self::VendorBills,
        Self::VendorAccount,
        Self::ServiceHistory,
        Self::DeliveryBilling,
        Self::Receivable,
        Self::PrepareLeads,
        Self::PrepareDraftBill,
    ];

    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|operation| operation.slug() == slug)
    }

    pub fn agt_specific(self) -> bool {
        matches!(
            self,
            Self::ServiceHistory | Self::DeliveryBilling | Self::Receivable
        )
    }

    pub fn available(self, app: &App, workspace: &str) -> bool {
        !self.agt_specific()
            || app
                .config
                .odoo_agt_workspaces
                .iter()
                .any(|id| id == workspace)
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Contacts => "find_contacts",
            Self::Quotes => "find_quotes",
            Self::Pipeline => "open_pipeline",
            Self::Bookings => "confirmed_sales_by_rep",
            Self::Suppliers => "find_suppliers",
            Self::VendorBills => "find_vendor_bills",
            Self::VendorAccount => "resolve_vendor_bill_account",
            Self::ServiceHistory => "service_history",
            Self::DeliveryBilling => "review_delivery_billing",
            Self::Receivable => "review_receivable",
            Self::PrepareLeads => actions::TOOL,
            Self::PrepareDraftBill => bills::TOOL,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Contacts => "Find iBAS contacts",
            Self::Quotes => "Find iBAS quotes and orders",
            Self::Pipeline => "Read open iBAS opportunities",
            Self::Bookings => "Read confirmed iBAS sales by rep",
            Self::Suppliers => "Find iBAS suppliers",
            Self::VendorBills => "Find iBAS vendor bills by reference",
            Self::VendorAccount => "Resolve an approved vendor bill account",
            Self::ServiceHistory => "Read an AGT job and its service reports",
            Self::DeliveryBilling => "Review AGT delivery billing",
            Self::Receivable => "Review an AGT customer receivable",
            Self::PrepareLeads => "Prepare iBAS leads for confirmation",
            Self::PrepareDraftBill => "Prepare iBAS draft vendor bill for confirmation",
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Self::Contacts => "Find the CRM contacts matching a person or company name.",
            Self::Quotes => "Find the quotes and orders matching a customer or reference.",
            Self::Pipeline => {
                "Find open opportunities with an expected close date in the selected window."
            }
            Self::Bookings => {
                "Group confirmed sales orders by salesperson and sum untaxed amounts in one currency."
            }
            Self::Suppliers => "Find supplier companies by name in the connected company.",
            Self::VendorBills => "Find bills for a supplier and an exact invoice reference.",
            Self::VendorAccount => "Resolve the line account for a use case mapped by Finance.",
            Self::ServiceHistory => {
                "Find a completed job, its service reports, fitted parts, and documented recommendations."
            }
            Self::DeliveryBilling => {
                "Review a completed delivery, its originating order and matching customer invoices by customer name or delivery reference."
            }
            Self::Receivable => {
                "Check a customer invoice and its current outstanding balance, comparing the original due date to a supplied date."
            }
            Self::PrepareLeads => {
                "Show the selected leads in chat so the requester can review and save them in iBAS."
            }
            Self::PrepareDraftBill => {
                "Review one untaxed PHP vendor-bill line with an approved GL rule and confirm saving it as an unposted draft."
            }
        }
    }

    pub fn row(self) -> Value {
        let confirms = matches!(self, Self::PrepareLeads | Self::PrepareDraftBill);
        json!({"slug":self.slug(),"name":self.name(),"description":self.detail(),"readOnly":!confirms,"requiresConfirmation":confirms})
    }

    pub fn schema(self) -> Value {
        if self == Self::PrepareLeads {
            return actions::schema();
        }
        if self == Self::PrepareDraftBill {
            return bills::schema();
        }
        let date = json!({"type":"string","format":"date","description":"Calendar date, YYYY-MM-DD. Inclusive."});
        let limit = json!({"type":"integer","minimum":1,"maximum":15,"default":5});
        let (properties, required) = match self {
            Self::Contacts | Self::Quotes | Self::Suppliers => (
                json!({"query":{"type":"string","minLength":2,"maxLength":80},"limit":limit}),
                json!(["query"]),
            ),
            Self::Pipeline => (
                json!({"start":date,"end":date,"limit":limit}),
                json!(["start", "end"]),
            ),
            Self::Bookings => (
                json!({"start":date,"end":date,"currency":{"type":"string","description":"ISO currency code, for example PHP."}}),
                json!(["start", "end", "currency"]),
            ),
            Self::VendorBills => (
                json!({"supplier_id":{"type":"integer","minimum":1},"reference":{"type":"string","maxLength":160}}),
                json!(["supplier_id", "reference"]),
            ),
            Self::VendorAccount => (
                json!({"rule":{"type":"string","description":"The exact Finance-approved rule key specified in the agent instructions."}}),
                json!(["rule"]),
            ),
            Self::ServiceHistory => (
                json!({"reference":{"type":"string","minLength":2,"maxLength":90,"description":"Exact job order reference."}}),
                json!(["reference"]),
            ),
            Self::DeliveryBilling => {
                return json!({
                    "type":"object","additionalProperties":false,
                    "properties":{
                        "reference":{"type":"string","minLength":2,"maxLength":90,"description":"Exact delivery reference."},
                        "customer":{"type":"string","minLength":2,"maxLength":80,"description":"Company name from the request."},
                        "delivered_on":date,
                    },
                    "oneOf":[
                        {"required":["reference"],"not":{"anyOf":[{"required":["customer"]},{"required":["delivered_on"]}]}},
                        {"required":["customer"],"not":{"required":["reference"]}}
                    ]
                });
            }
            Self::Receivable => (
                json!({"reference":{"type":"string","minLength":2,"maxLength":90,"description":"Exact customer invoice number, with any prefix."},"as_of":date}),
                json!(["reference", "as_of"]),
            ),
            Self::PrepareLeads | Self::PrepareDraftBill => unreachable!(),
        };
        json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
    }

    pub fn prepare(self, args: &Value, timezone: &str, company: i64) -> Result<ReadRequest> {
        let company_filter = json!(["company_id", "=", company]);
        let mut options =
            json!({"context":{"force_company":company,"allowed_company_ids":[company]}});
        let (model, fields, method, positional) = match self {
            Self::Contacts => {
                let input: Search = parse(args)?;
                let query = search_pattern(&input.query)?;
                options["limit"] = json!(input.limit()?);
                options["order"] = json!("name asc, id asc");
                (
                    "res.partner",
                    CONTACT_FIELDS,
                    "search_read",
                    json!([[
                        "|",
                        company_filter,
                        ["company_id", "=", false],
                        "|",
                        ["name", "ilike", query],
                        ["parent_id.name", "ilike", query]
                    ]]),
                )
            }
            Self::Quotes => {
                let input: Search = parse(args)?;
                let query = search_pattern(&input.query)?;
                options["limit"] = json!(input.limit()?);
                options["order"] = json!("date_order desc, id desc");
                (
                    "sale.order",
                    QUOTE_FIELDS,
                    "search_read",
                    json!([[
                        company_filter,
                        "|",
                        ["name", "ilike", query],
                        ["partner_id.name", "ilike", query]
                    ]]),
                )
            }
            Self::Pipeline => {
                let input: Pipeline = parse(args)?;
                let (start, end) = dates(&input.start, &input.end)?;
                options["limit"] = json!(limit(input.limit)?);
                options["order"] = json!("date_deadline asc, id asc");
                (
                    "crm.lead",
                    PIPELINE_FIELDS,
                    "search_read",
                    json!([[
                        company_filter,
                        ["type", "=", "opportunity"],
                        ["active", "=", true],
                        ["date_closed", "=", false],
                        ["date_deadline", ">=", start.to_string()],
                        ["date_deadline", "<=", end.to_string()]
                    ]]),
                )
            }
            Self::Bookings => {
                let input: Bookings = parse(args)?;
                let (start, end) = dates(&input.start, &input.end)?;
                if input.currency.len() != 3
                    || !input.currency.bytes().all(|b| b.is_ascii_uppercase())
                {
                    return Err(Error::bad(
                        "Supply an uppercase three-letter currency such as PHP.",
                    ));
                }
                let end = end
                    .succ_opt()
                    .ok_or_else(|| Error::bad("Check the end date."))?;
                let timezone: chrono_tz::Tz = timezone
                    .parse()
                    .map_err(|_| Error::bad("Set a valid workspace timezone."))?;
                let start = utc_bound(timezone, start)?;
                let end = utc_bound(timezone, end)?;
                options["limit"] = json!(101);
                options["lazy"] = json!(false);
                options["groupby"] = json!(["user_id"]);
                (
                    "sale.order",
                    BOOKING_FIELDS,
                    "read_group",
                    json!([[
                        company_filter,
                        ["state", "in", ["sale", "done"]],
                        ["pricelist_id.currency_id.name", "=", input.currency],
                        ["confirmation_date", ">=", start],
                        ["confirmation_date", "<", end]
                    ]]),
                )
            }
            Self::Suppliers => {
                let input: Search = parse(args)?;
                let query = search_pattern(&input.query)?;
                options["limit"] = json!(input.limit()?);
                options["order"] = json!("name asc, id asc");
                (
                    "res.partner",
                    CONTACT_FIELDS,
                    "search_read",
                    json!([[
                        "|",
                        company_filter,
                        ["company_id", "=", false],
                        ["supplier", "=", true],
                        ["name", "ilike", query]
                    ]]),
                )
            }
            Self::VendorBills => {
                let input: VendorBillLookup = parse(args)?;
                let reference = work::limited(&input.reference, 160, false)?;
                if input.supplier_id <= 0 || reference.chars().any(char::is_control) {
                    return Err(Error::bad(
                        "Supply an iBAS supplier ID and invoice reference.",
                    ));
                }
                options["limit"] = json!(15);
                options["order"] = json!("date_invoice desc, id desc");
                (
                    "account.invoice",
                    BILL_FIELDS,
                    "search_read",
                    json!([[
                        company_filter,
                        ["type", "=", "in_invoice"],
                        ["partner_id", "=", input.supplier_id],
                        ["reference", "=", reference]
                    ]]),
                )
            }
            Self::VendorAccount => return Err(Error::bad("Choose an approved Finance rule.")),
            Self::ServiceHistory | Self::DeliveryBilling | Self::Receivable => {
                return Err(Error::bad("Choose the matching AGT record review."));
            }
            Self::PrepareLeads | Self::PrepareDraftBill => {
                return Err(Error::bad("Prepare the record for chat confirmation."));
            }
        };
        options["fields"] = json!(fields);
        Ok(ReadRequest {
            operation: self,
            model,
            method,
            positional,
            options,
            fields,
        })
    }
}

const CONTACT_FIELDS: &[&str] = &["id", "name", "parent_id", "function", "city"];
const QUOTE_FIELDS: &[&str] = &[
    "id",
    "name",
    "partner_id",
    "user_id",
    "date_order",
    "state",
    "amount_untaxed",
    "currency_id",
];
const PIPELINE_FIELDS: &[&str] = &[
    "id",
    "name",
    "partner_id",
    "user_id",
    "stage_id",
    "date_deadline",
    "planned_revenue",
    "probability",
];
const BOOKING_FIELDS: &[&str] = &["user_id", "amount_untaxed"];
const BILL_FIELDS: &[&str] = &[
    "id",
    "number",
    "reference",
    "partner_id",
    "date_invoice",
    "amount_total",
    "currency_id",
    "state",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VendorBillLookup {
    supplier_id: i64,
    reference: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GlLookup {
    rule: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    limit: Option<u16>,
}
impl Search {
    fn limit(&self) -> Result<u16> {
        limit(self.limit)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pipeline {
    start: String,
    end: String,
    limit: Option<u16>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bookings {
    start: String,
    end: String,
    currency: String,
}

fn parse<'a, T: Deserialize<'a>>(args: &'a Value) -> Result<T> {
    T::deserialize(args).map_err(|_| Error::bad("Supply the required fields for this iBAS tool."))
}

fn search_pattern(value: &str) -> Result<String> {
    let value = value.trim();
    if !(2..=80).contains(&value.chars().count()) || value.chars().any(char::is_control) {
        return Err(Error::bad(
            "Enter a person, company or record reference to find.",
        ));
    }
    Ok(value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_"))
}

fn limit(value: Option<u16>) -> Result<u16> {
    let limit = value.unwrap_or(5);
    (1..=15)
        .contains(&limit)
        .then_some(limit)
        .ok_or_else(|| Error::bad("Choose between 1 and 15 results."))
}

fn dates(start: &str, end: &str) -> Result<(NaiveDate, NaiveDate)> {
    let problem = || Error::bad("Enter an ordered date range of up to 366 days as YYYY-MM-DD.");
    let parse = |value: &str| {
        let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| problem())?;
        (value.len() == 10 && date.to_string() == value)
            .then_some(date)
            .ok_or_else(problem)
    };
    let start = parse(start)?;
    let end = parse(end)?;
    if !(0..366).contains(&(end - start).num_days()) {
        return Err(problem());
    }
    Ok((start, end))
}

fn utc_bound(timezone: chrono_tz::Tz, day: NaiveDate) -> Result<String> {
    timezone
        .from_local_datetime(&day.and_time(chrono::NaiveTime::MIN))
        .earliest()
        .map(|value| value.naive_utc().format("%Y-%m-%d %H:%M:%S").to_string())
        .ok_or_else(|| Error::bad("That date has no midnight in the selected workspace timezone."))
}

pub struct ReadRequest {
    operation: Operation,
    model: &'static str,
    method: &'static str,
    positional: Value,
    options: Value,
    fields: &'static [&'static str],
}

impl Connection {
    pub fn company_id(&self) -> i64 {
        self.company_id
    }

    pub async fn vendor_account(&self, app: &App, workspace: &str, args: &Value) -> Result<Value> {
        let input: GlLookup = parse(args)?;
        let rule = input.rule.trim();
        let session = self.session(app, workspace).await?;
        let account = self
            .resolve_vendor_account(app, workspace, &session, rule)
            .await?;
        Ok(json!({"rule":rule,"account_code":account["code"],"account_name":account["name"]}))
    }

    async fn resolve_vendor_account(
        &self,
        app: &App,
        workspace: &str,
        session: &Session,
        rule: &str,
    ) -> Result<Value> {
        let code = app
            .config
            .odoo_vendor_gl_rules
            .get(workspace)
            .and_then(|rules| rules.get(rule))
            .filter(|code| {
                !code.is_empty() && code.len() <= 64 && !code.chars().any(char::is_control)
            })
            .ok_or_else(|| {
                Error::conflict("Ask Finance to verify an approved GL mapping for this use case.")
            })?;
        let rows = session.execute(
            "account.account", "search_read",
            json!([[["company_id","=",self.company_id],["code","=",code],["deprecated","=",false]]]),
            json!({"fields":["id","code","name"],"limit":2,"context":{"force_company":self.company_id}}),
        ).await?;
        let matches = rows.as_array().ok_or_else(unavailable)?;
        let [account] = matches.as_slice() else {
            return Err(Error::conflict(
                "The Finance mapping needs to identify one active account in this company.",
            ));
        };
        if account["code"] != code.as_str() || account["name"].as_str().is_none() {
            return Err(unavailable());
        }
        Ok(account.clone())
    }

    pub async fn read(&self, app: &App, workspace: &str, request: ReadRequest) -> Result<Value> {
        let session = self.session(app, workspace).await?;
        let raw = session
            .execute(
                request.model,
                request.method,
                request.positional,
                request.options,
            )
            .await?;
        let rows = raw.as_array().ok_or_else(unavailable)?;
        if request.operation == Operation::Bookings && rows.len() > 100 {
            return Err(Error::conflict(
                "This period spans more than 100 salesperson groups. Ask for a narrower period.",
            ));
        }
        let mut result = Vec::new();
        for row in rows {
            let item = row.as_object().ok_or_else(unavailable)?;
            let mut selected = serde_json::Map::new();
            for field in request.fields {
                if let Some(value) = item.get(*field) {
                    selected.insert(field.to_string(), value.clone());
                }
            }
            if request.operation != Operation::Bookings
                && let Some(id) = row["id"].as_i64().filter(|id| *id > 0)
            {
                selected.insert(
                    "record_url".into(),
                    json!(self.record_url(request.model, id)),
                );
            }
            if request.operation == Operation::Bookings {
                selected.insert("confirmed_order_count".into(), row["__count"].clone());
            }
            result.push(Value::Object(selected));
        }
        if request.operation == Operation::Bookings {
            result.sort_by(|first, second| {
                second["amount_untaxed"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .total_cmp(&first["amount_untaxed"].as_f64().unwrap_or(0.0))
            });
        }
        Ok(json!({"records":result}))
    }

    fn record_url(&self, model: &str, id: i64) -> String {
        format!("{}web#id={id}&model={model}&view_type=form", self.origin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::post;

    #[test]
    fn only_a_canonical_https_dns_origin_is_accepted() {
        let origin = https_origin("https://iBas.example.com").unwrap();
        assert_eq!(origin.as_str(), "https://ibas.example.com/");
        for rejected in [
            "http://ibas.example.com/",
            "https://user:pass@ibas.example.com/",
            "https://ibas.example.com:8443/",
            "https://ibas.example.com/web",
            "https://ibas.example.com/?db=prod",
            "https://ibas.example.com/#web",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://ibas.example.com./",
        ] {
            assert!(https_origin(rejected).is_none());
        }
        for blocked_ip in [
            "127.0.0.1",
            "169.254.169.254",
            "10.0.0.2",
            "100.64.0.1",
            "192.168.10.1",
            "::ffff:127.0.0.1",
            "fd00::1",
        ] {
            assert!(!public_address(blocked_ip.parse().unwrap()), "{blocked_ip}");
        }
        assert!(public_address("8.8.8.8".parse().unwrap()));
        assert!(public_address("2606:4700:4700::1111".parse().unwrap()));
    }

    #[test]
    fn books_use_one_currency_company_and_inclusive_local_end_date() {
        let request = Operation::Bookings
            .prepare(
                &json!({"start":"2026-11-01","end":"2026-11-30","currency":"PHP"}),
                "Asia/Manila",
                7,
            )
            .unwrap();
        assert_eq!(request.model, "sale.order");
        assert_eq!(request.method, "read_group");
        assert_eq!(request.options["groupby"], json!(["user_id"]));
        assert_eq!(
            request.positional,
            json!([[
                ["company_id", "=", 7],
                ["state", "in", ["sale", "done"]],
                ["pricelist_id.currency_id.name", "=", "PHP"],
                ["confirmation_date", ">=", "2026-10-31 16:00:00"],
                ["confirmation_date", "<", "2026-11-30 16:00:00"]
            ]])
        );
        assert!(
            Operation::Bookings
                .prepare(
                    &json!({"start":"2026-12-01","end":"2026-11-30","currency":"PHP"}),
                    "Asia/Manila",
                    7
                )
                .is_err()
        );
    }

    #[test]
    fn lookup_rejects_agent_chosen_rpc_parameters() {
        assert!(
            Operation::Quotes
                .prepare(
                    &json!({"query":"AGT","model":"res.users"}),
                    "Asia/Manila",
                    7
                )
                .is_err()
        );
        assert!(
            Operation::Contacts
                .prepare(&json!({"query":"AGT","limit":1000}), "Asia/Manila", 7)
                .is_err()
        );
        let request = Operation::Quotes
            .prepare(&json!({"query":"%sample_"}), "Asia/Manila", 7)
            .unwrap();
        assert_eq!(
            request.positional[0][2],
            json!(["name", "ilike", "\\%sample\\_"])
        );
        assert!(!request.fields.contains(&"access_token"));
    }

    #[test]
    fn vendor_bill_reference_reads_are_exact_and_company_scoped() {
        let request = Operation::VendorBills
            .prepare(
                &json!({"supplier_id":32,"reference":" SI-4082 "}),
                "Asia/Manila",
                7,
            )
            .unwrap();
        assert_eq!(request.model, "account.invoice");
        assert_eq!(
            request.positional,
            json!([[
                ["company_id", "=", 7],
                ["type", "=", "in_invoice"],
                ["partner_id", "=", 32],
                ["reference", "=", "SI-4082"]
            ]])
        );
        assert!(
            Operation::VendorBills
                .prepare(
                    &json!({"supplier_id":0,"reference":"SI-4082"}),
                    "Asia/Manila",
                    7
                )
                .is_err()
        );
        assert!(
            parse::<GlLookup>(&json!({"rule":"maintenance","account_code":"unapproved"})).is_err()
        );
    }

    #[tokio::test]
    async fn authenticates_and_calls_the_odoo_11_services() {
        let expected = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = expected.local_addr().unwrap();
        let router = Router::new().route(
            "/jsonrpc",
            post(async |Json(request): Json<Value>| {
                assert_eq!(request["jsonrpc"], "2.0");
                assert_eq!(request["method"], "call");
                let args = &request["params"]["args"];
                let result = match request["params"]["method"].as_str().unwrap() {
                    "version" => {
                        assert_eq!(request["params"]["service"], "common");
                        json!({"server_version_info":[11,0,0,"final",0,"e"]})
                    }
                    "authenticate" => {
                        assert_eq!(request["params"]["service"], "common");
                        assert_eq!(
                            args,
                            &json!(["agt_test", "integration@example.net", "synthetic-pass", {}])
                        );
                        json!(21)
                    }
                    "execute_kw" => {
                        assert_eq!(request["params"]["service"], "object");
                        assert_eq!(args[0], "agt_test");
                        assert_eq!(args[1], 21);
                        assert_eq!(args[2], "synthetic-pass");
                        if args[3] == "res.users" {
                            assert_eq!(args[4], "read");
                            assert_eq!(args[5], json!([[21]]));
                            json!([{"id":21,"company_id":[7,"Test AGT"]}])
                        } else {
                            assert_eq!(args[3], "crm.lead");
                            assert_eq!(args[4], "check_access_rights");
                            assert_eq!(args[5], json!(["read"]));
                            json!(true)
                        }
                    }
                    _ => panic!("unexpected RPC call"),
                };
                Json(json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
            }),
        );
        let server = tokio::spawn(async { axum::serve(expected, router).await.unwrap() });
        let endpoint = Url::parse(&format!("http://{addr}/jsonrpc")).unwrap();
        let client = Rpc {
            http: Client::new(),
            endpoint,
        };
        let credentials: Credentials = serde_json::from_value(json!({"database":"agt_test","username":"integration@example.net","password":"synthetic-pass"})).unwrap();
        client.version().await.unwrap();
        let uid = client.authenticate(&credentials).await.unwrap();
        let session = Session {
            client,
            credentials,
            uid,
        };
        assert_eq!(session.verify().await.unwrap(), 7);
        server.abort();
    }
}

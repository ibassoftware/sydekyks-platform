use crate::{
    App, auth, db,
    error::{Error, Result},
    model::ChatAttachment,
    work,
};
use alpha_composio::analysis::Analysis;
use axum::{
    Json, Router,
    body::{Bytes, to_bytes},
    extract::{DefaultBodyLimit, Path, State},
    http::HeaderMap,
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

const MAX_BYTES: i64 = 8 * 1024 * 1024;
const MAX_CHAT_FILES: i64 = 24;
const MAX_WORKSPACE_BYTES: i64 = 256 * 1024 * 1024;
const ROOT: &str = "/workspaces/{workspace}/agents/{agent}/analysis";

pub fn router() -> Router<App> {
    Router::new().nest(
        ROOT,
        Router::new()
            .route("/files", get(list))
            .route("/upload", post(upload))
            .route("/files/{id}/confirm", post(confirm))
            .route(
                "/files/{id}/content",
                get(relay_download)
                    .put(relay_upload)
                    .layer(DefaultBodyLimit::max(MAX_BYTES as usize)),
            )
            .route("/files/{id}/download", get(download))
            .route("/files/{id}/save", post(save_file))
            .route("/files/{id}/restore", post(restore_file)),
    )
}

#[derive(Clone, FromRow, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    pub id: Uuid,
    pub name: String,
    #[serde(skip_serializing)]
    pub path: String,
    pub size: i64,
    pub kind: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub saved: bool,
    pub sha256: Option<String>,
}

#[derive(Deserialize)]
struct Upload {
    name: String,
    size: i64,
    sha256: String,
}

fn adapter(app: &App) -> Result<Analysis> {
    Analysis::new(&app.config.composio_key).map_err(Error::unavailable)
}

fn valid_file(name: &str, result: bool) -> Result<&str> {
    let name = name.trim();
    let allowed = name.len() <= 140
        && !name.starts_with('.')
        && !name.chars().any(|c| {
            c.is_control() || matches!(c,'/'|'\\'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        });
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or_default();
    if !allowed
        || !(matches!(
            ext.to_ascii_lowercase().as_str(),
            "xlsx"
                | "csv"
                | "tsv"
                | "txt"
                | "py"
                | "json"
                | "pdf"
                | "md"
                | "docx"
                | "log"
                | "yaml"
                | "yml"
                | "xml"
        ) || result && ext.eq_ignore_ascii_case("png"))
    {
        return Err(Error::bad("Choose a supported file with a plain filename."));
    }
    Ok(ext)
}

pub fn output_path(name: &str) -> Result<(Uuid, String)> {
    let ext = valid_file(name, true)?;
    let id = Uuid::new_v4();
    Ok((id, format!("{}.{}", id.simple(), ext.to_ascii_lowercase())))
}

async fn principal(
    app: &App,
    headers: &HeaderMap,
    workspace: &str,
    agent: &str,
    writing: bool,
) -> Result<String> {
    auth::same_origin(app, headers)?;
    let account = auth::account(app, headers).await?;
    db::membership(&app.pool, workspace, account).await?;
    let mut tx = app.pool.begin().await?;
    let (ws, _) = db::load(&mut tx, workspace, false).await?;
    let actor = db::actor(&mut tx, &ws, account).await?;
    let record = ws.agent(agent).ok_or_else(Error::missing)?;
    work::allow(record.can_chat(&actor) && record.state != "Draft")?;
    if writing && record.state != "Active" {
        return Err(Error::conflict("Resume the agent to upload a file."));
    }
    Ok(actor.id)
}

// Unique subject per (workspace, person, agent). The locked placeholder prevents parallel
// requests creating separate, mutually invisible remote sessions for the same conversation.
pub async fn session(app: &App, workspace: &str, person: &str, agent: &str) -> Result<String> {
    let client = adapter(app)?;
    let mut tx = app.pool.begin().await?;
    sqlx::query("INSERT INTO analysis_sessions(workspace,person,agent,subject) VALUES ($1,$2,$3,$4) ON CONFLICT (workspace,person,agent) DO NOTHING")
        .bind(workspace).bind(person).bind(agent).bind(Uuid::new_v4()).execute(&mut *tx).await?;
    let (subject,sid):(Uuid, Option<String>)=sqlx::query_as("SELECT subject,remote_id FROM analysis_sessions WHERE workspace=$1 AND person=$2 AND agent=$3 FOR UPDATE")
        .bind(workspace).bind(person).bind(agent).fetch_one(&mut *tx).await?;
    let sid = if let Some(sid) = sid {
        sid
    } else {
        let sid = client
            .create(&format!("sydekyks-{}", subject.simple()))
            .await
            .map_err(Error::unavailable)?;
        sqlx::query("UPDATE analysis_sessions SET remote_id=$2 WHERE subject=$1")
            .bind(subject)
            .bind(&sid)
            .execute(&mut *tx)
            .await?;
        sid
    };
    tx.commit().await?;
    Ok(sid)
}

pub async fn reset_session(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    person: &str,
    agent: &str,
) -> Result<()> {
    let sid: Option<String> = sqlx::query_scalar("SELECT remote_id FROM analysis_sessions WHERE workspace=$1 AND person=$2 AND agent=$3 FOR UPDATE")
        .bind(workspace).bind(person).bind(agent).fetch_optional(&mut **tx).await?.flatten();
    if let Some(sid) = sid {
        sqlx::query("UPDATE analysis_files SET archived_session=$4 WHERE workspace=$1 AND person=$2 AND agent=$3 AND archived_session IS NULL")
            .bind(workspace).bind(person).bind(agent).bind(&sid).execute(&mut **tx).await?;
        sqlx::query("UPDATE analysis_sessions SET remote_id=NULL, subject=$4 WHERE workspace=$1 AND person=$2 AND agent=$3")
            .bind(workspace).bind(person).bind(agent).bind(Uuid::new_v4()).execute(&mut **tx).await?;
    }
    Ok(())
}

pub async fn available(
    app: &App,
    workspace: &str,
    person: &str,
    agent: &str,
) -> Result<Vec<FileInfo>> {
    Ok(sqlx::query_as("SELECT id,name,path,size,kind,created_at,expires_at,saved,sha256 FROM analysis_files WHERE workspace=$1 AND person=$2 AND agent=$3 AND archived_session IS NULL AND ready AND expires_at>now() ORDER BY created_at,id")
        .bind(workspace).bind(person).bind(agent).fetch_all(&app.pool).await?)
}

pub async fn selected_uploads(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    person: &str,
    agent: &str,
    ids: &[Uuid],
) -> Result<Vec<ChatAttachment>> {
    if ids.len() > MAX_CHAT_FILES as usize {
        return Err(Error::bad("Too many file attachments for one message."));
    }
    let files: Vec<ChatAttachment> = sqlx::query_as(
        "SELECT id,name,size,kind FROM analysis_files
         WHERE workspace=$1 AND person=$2 AND agent=$3 AND id=ANY($4)
           AND archived_session IS NULL AND kind='input' AND ready AND expires_at>now()
         ORDER BY array_position($4,id) FOR SHARE",
    )
    .bind(workspace)
    .bind(person)
    .bind(agent)
    .bind(ids)
    .fetch_all(&mut **tx)
    .await?;
    if files.len() != ids.len() {
        return Err(Error::bad(
            "An attachment is unavailable or repeated. Choose a current file from this chat.",
        ));
    }
    Ok(files)
}

async fn list(
    State(app): State<App>,
    Path((workspace, agent)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let person = principal(&app, &headers, &workspace, &agent, false).await?;
    let files:Vec<FileInfo>=sqlx::query_as("SELECT id,name,path,size,kind,created_at,expires_at,saved,sha256 FROM analysis_files WHERE workspace=$1 AND person=$2 AND agent=$3 AND archived_session IS NULL AND ready AND (expires_at>now() OR saved) ORDER BY created_at,id")
        .bind(&workspace).bind(person).bind(&agent).fetch_all(&app.pool).await?;
    Ok(Json(
        json!({"enabled":!app.config.composio_key.trim().is_empty(),"canSave":storage().is_ok(),"files":files}),
    ))
}

// Serialize capacity decisions across this tenant's chats, without locking the workspace
// JSON document used by agent runs. Failed/abandoned upload grants count until they expire.
async fn reserve_file(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    person: &str,
    agent: &str,
    size: i64,
) -> Result<()> {
    if !(1..=MAX_BYTES).contains(&size) {
        return Err(Error::bad("Files must be between 1 byte and 8 MiB."));
    }
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 8149))")
        .bind(workspace)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "DELETE FROM analysis_files WHERE workspace=$1 AND NOT saved AND expires_at<=now()",
    )
    .bind(workspace)
    .execute(&mut **tx)
    .await?;
    let (bytes,count):(i64,i64)=sqlx::query_as("SELECT COALESCE(SUM(size),0)::bigint,COUNT(*) FILTER(WHERE person=$2 AND agent=$3 AND archived_session IS NULL) FROM analysis_files WHERE workspace=$1")
        .bind(workspace).bind(person).bind(agent).fetch_one(&mut **tx).await?;
    if bytes + size > MAX_WORKSPACE_BYTES || count >= MAX_CHAT_FILES {
        return Err(Error::conflict(
            "This workspace or chat has reached its analysis file limit.",
        ));
    }
    Ok(())
}

async fn upload(
    State(app): State<App>,
    Path((workspace, agent)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<Upload>,
) -> Result<Json<Value>> {
    let person = principal(&app, &headers, &workspace, &agent, true).await?;
    let name = input.name.trim();
    valid_file(name, false)?;
    if input.sha256.len() != 64
        || !input
            .sha256
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(Error::bad("A SHA-256 digest is required for uploads."));
    }
    if !(1..=MAX_BYTES).contains(&input.size) {
        return Err(Error::bad("Files must be between 1 byte and 8 MiB."));
    }
    let (id, path) = output_path(name)?;
    let sid = session(&app, &workspace, &person, &agent).await?;
    let mut tx = app.pool.begin().await?;
    let current: Option<String> = sqlx::query_scalar("SELECT remote_id FROM analysis_sessions WHERE workspace=$1 AND person=$2 AND agent=$3 FOR SHARE")
        .bind(&workspace).bind(&person).bind(&agent).fetch_one(&mut *tx).await?;
    if current.as_deref() != Some(&sid) {
        return Err(Error::conflict(
            "This chat changed. Attach your file in the new chat.",
        ));
    }
    reserve_file(&mut tx, &workspace, &person, &agent, input.size).await?;
    sqlx::query("INSERT INTO analysis_files(id,workspace,person,agent,name,path,size,kind,sha256,expires_at) VALUES ($1,$2,$3,$4,$5,$6,$7,'input',$8,now()+interval '20 minutes')")
        .bind(id).bind(&workspace).bind(&person).bind(&agent).bind(name).bind(&path).bind(input.size).bind(&input.sha256).execute(&mut *tx).await?;
    let url = adapter(&app)?
        .upload_url(&sid, &path)
        .await
        .map_err(Error::unavailable)?;
    tx.commit().await?;
    Ok(Json(json!({"id":id,"uploadUrl":url})))
}

async fn entry(
    app: &App,
    workspace: &str,
    person: &str,
    agent: &str,
    id: Uuid,
) -> Result<(FileInfo, bool, String)> {
    #[derive(FromRow)]
    struct Entry {
        #[sqlx(flatten)]
        file: FileInfo,
        ready: bool,
        remote_id: String,
    }
    let r:Entry=sqlx::query_as("SELECT id,name,path,size,kind,created_at,expires_at,saved,sha256,ready,COALESCE(archived_session,remote_id) AS remote_id FROM analysis_files JOIN analysis_sessions USING(workspace,person,agent) WHERE workspace=$1 AND person=$2 AND agent=$3 AND id=$4 AND (expires_at>now() OR saved)")
        .bind(workspace).bind(person).bind(agent).bind(id).fetch_optional(&app.pool).await?.ok_or_else(Error::missing)?;
    Ok((r.file, r.ready, r.remote_id))
}

async fn confirm(
    State(app): State<App>,
    Path((workspace, agent, id)): Path<(String, String, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let person = principal(&app, &headers, &workspace, &agent, true).await?;
    let (file, ready, sid) = entry(&app, &workspace, &person, &agent, id).await?;
    if file.kind != "input" {
        return Err(Error::missing());
    }
    if !ready {
        let observed = adapter(&app)?
            .size(&sid, &file.path)
            .await
            .map_err(Error::unavailable)?;
        if observed != Some(file.size) {
            return Err(Error::conflict(
                "The upload is missing or its size differs. Upload the file again.",
            ));
        }
        // The staging URL may already have been used when the grant was created.
        let n=sqlx::query("UPDATE analysis_files SET ready=true,expires_at=created_at+interval '24 hours' WHERE id=$1 AND expires_at>now()").bind(id).execute(&app.pool).await?.rows_affected();
        if n == 0 {
            return Err(Error::missing());
        }
    }
    Ok(Json(json!({"id":id})))
}

async fn relay_upload(
    State(app): State<App>,
    Path((workspace, agent, id)): Path<(String, String, Uuid)>,
    request: axum::extract::Request,
) -> Result<Json<Value>> {
    let person = principal(&app, request.headers(), &workspace, &agent, true).await?;
    let (file, ready, sid) = entry(&app, &workspace, &person, &agent, id).await?;
    if ready || file.kind != "input" {
        return Err(Error::bad("The upload grant is no longer open."));
    }
    let permit = app
        .source_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::unavailable("File transfer is busy. Try again shortly."))?;
    let bytes = tokio::time::timeout(
        std::time::Duration::from_secs(35),
        to_bytes(request.into_body(), file.size as usize),
    )
    .await
    .map_err(|_| Error::bad("The upload timed out."))?
    .map_err(|_| Error::bad("Upload exceeded the granted size."))?;
    if bytes.len() as i64 != file.size {
        return Err(Error::bad("Upload size does not match."));
    }
    verify_digest(&bytes, &file)?;
    let url = adapter(&app)?
        .upload_url(&sid, &file.path)
        .await
        .map_err(Error::unavailable)?;
    let response = app
        .http
        .put(url)
        .body(bytes)
        .send()
        .await
        .map_err(|_| Error::unavailable("The remote file upload was interrupted."))?;
    drop(permit);
    if !response.status().is_success() {
        return Err(Error::unavailable("Remote storage rejected the upload."));
    }
    Ok(Json(json!({"id":id})))
}

async fn download(
    State(app): State<App>,
    Path((workspace, agent, id)): Path<(String, String, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let person = principal(&app, &headers, &workspace, &agent, false).await?;
    let (file, ready, sid) = entry(&app, &workspace, &person, &agent, id).await?;
    if !ready {
        return Err(Error::missing());
    }
    let url = if file.saved {
        storage()?.download_url(&file)?
    } else {
        adapter(&app)?
            .download_url(&sid, &file.path)
            .await
            .map_err(Error::unavailable)?
    };
    Ok(Json(json!({"url":url,"sha256":file.sha256})))
}

#[allow(clippy::too_many_arguments)]
pub async fn register_result(
    app: &App,
    workspace: &str,
    person: &str,
    agent: &str,
    run_id: &str,
    sid: &str,
    id: Uuid,
    name: &str,
    path: &str,
) -> Result<FileInfo> {
    let ext = valid_file(name, true)?.to_ascii_lowercase();
    if path != format!("{}.{}", id.simple(), ext) {
        return Err(Error::bad("Invalid analysis result path."));
    }
    let mine: Option<String> = sqlx::query_scalar(
        "SELECT remote_id FROM analysis_sessions WHERE workspace=$1 AND person=$2 AND agent=$3",
    )
    .bind(workspace)
    .bind(person)
    .bind(agent)
    .fetch_optional(&app.pool)
    .await?
    .flatten();
    if mine.as_deref() != Some(sid) {
        return Err(Error::missing());
    }
    let size = adapter(app)?
        .size(sid, path)
        .await
        .map_err(Error::unavailable)?
        .ok_or_else(|| Error::conflict("The sandbox did not produce the requested file."))?;
    let mut tx = app.pool.begin().await?;
    let (mut ws, _) = db::load(&mut tx, workspace, true).await?;
    let step = ws
        .runs
        .iter_mut()
        .find(|r| r.id == run_id && r.agent_id == agent && r.by == person && r.status == "Running")
        .and_then(|r| r.analysis_steps.last_mut())
        .filter(|s| s.tool == "Remote Python" && s.status == "Completed" && s.result_file.is_none())
        .ok_or_else(|| Error::conflict("This run can no longer accept a generated file."))?;
    reserve_file(&mut tx, workspace, person, agent, size).await?;
    let row=sqlx::query_as("INSERT INTO analysis_files(id,workspace,person,agent,name,path,size,kind,ready) VALUES ($1,$2,$3,$4,$5,$6,$7,'result',true) RETURNING id,name,path,size,kind,created_at,expires_at,saved,sha256")
        .bind(id).bind(workspace).bind(person).bind(agent).bind(name).bind(path).bind(size).fetch_one(&mut *tx).await?;
    step.result_file = Some(ChatAttachment {
        id,
        name: name.to_owned(),
        size,
        kind: "result".into(),
    });
    db::save(&mut tx, &ws).await?;
    tx.commit().await?;
    Ok(row)
}

// An optional operator-owned S3-compatible bucket keeps a file only on explicit save.
// The default upload and analysis paths never touch this bucket.
#[derive(Deserialize)]
struct Archive {
    endpoint: String,
    bucket: String,
    region: String,
    access_key: String,
    secret_key: String,
}

fn storage() -> Result<Archive> {
    let missing = || Error::unavailable("Durable file storage needs operator configuration.");
    let path = std::env::var("SYDEKYKS_ANALYSIS_ARCHIVE").map_err(|_| missing())?;
    let config: Archive = crate::read_file(&path).map_err(|_| missing())?;
    if config.region.is_empty()
        || config.access_key.is_empty()
        || config.secret_key.is_empty()
        || config.bucket.is_empty()
        || !config
            .bucket
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'.'))
    {
        return Err(missing());
    }
    Ok(config)
}

impl Archive {
    fn download_url(&self, file: &FileInfo) -> Result<String> {
        self.signed_url("GET", file, Utc::now())
    }

    // SigV4 presigned URLs keep credential handling server-side and work with private
    // AWS S3, R2 and other path-style S3 endpoints. Names in the key are server UUIDs.
    fn signed_url(&self, method: &str, file: &FileInfo, now: DateTime<Utc>) -> Result<String> {
        use hmac::{Hmac, Mac};
        use sha2::{Digest, Sha256};
        fn sign(key: &[u8], value: &str) -> Vec<u8> {
            let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes any length");
            mac.update(value.as_bytes());
            mac.finalize().into_bytes().to_vec()
        }
        fn encode(value: &str) -> String {
            value
                .bytes()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b'~') {
                        char::from(c).to_string()
                    } else {
                        format!("%{c:02X}")
                    }
                })
                .collect()
        }

        let mut url = reqwest::Url::parse(&self.endpoint)
            .map_err(|_| Error::unavailable("Invalid archive endpoint."))?;
        if url.scheme() != "https"
            || url.host_str().is_none()
            || url.path() != "/"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(Error::unavailable(
                "The archive needs an HTTPS endpoint origin.",
            ));
        }
        let host = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str().unwrap()),
            None => url.host_str().unwrap().to_owned(),
        };
        let path = format!("/{}/analysis/{}", self.bucket, file.path);
        url.set_path(&path);
        let day = now.format("%Y%m%d").to_string();
        let timestamp = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{day}/{}/s3/aws4_request", self.region);
        let credential = encode(&format!("{}/{}", self.access_key, scope));
        let query = format!(
            "X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential={credential}&X-Amz-Date={timestamp}&X-Amz-Expires=300&X-Amz-SignedHeaders=host"
        );
        let canonical = format!("{method}\n{path}\n{query}\nhost:{host}\n\nhost\nUNSIGNED-PAYLOAD");
        let signable = format!(
            "AWS4-HMAC-SHA256\n{timestamp}\n{scope}\n{}",
            hex::encode(Sha256::digest(canonical))
        );
        let key = sign(format!("AWS4{}", self.secret_key).as_bytes(), &day);
        let key = sign(&key, &self.region);
        let key = sign(&key, "s3");
        let key = sign(&key, "aws4_request");
        let signature = hex::encode(sign(&key, &signable));
        url.set_query(Some(&format!("{query}&X-Amz-Signature={signature}")));
        Ok(url.into())
    }
}

fn verify_digest(bytes: &[u8], file: &FileInfo) -> Result<()> {
    use sha2::{Digest, Sha256};
    if file
        .sha256
        .as_ref()
        .is_some_and(|digest| *digest != hex::encode(Sha256::digest(bytes)))
    {
        return Err(Error::conflict(
            "The file contents changed. Upload a new version.",
        ));
    }
    Ok(())
}

async fn bounded_get(app: &App, url: String, file: &FileInfo) -> Result<Bytes> {
    let size = file.size;
    let failed =
        || Error::unavailable("The stored file could not be read. Check its availability.");
    if !(1..=MAX_BYTES).contains(&size) {
        return Err(failed());
    }
    let mut resp = app
        .http
        .get(url)
        .send()
        .await
        .map_err(|_| failed())?
        .error_for_status()
        .map_err(|_| failed())?;
    if resp.content_length().is_some_and(|n| n != size as u64) {
        return Err(failed());
    }
    let mut body = Vec::with_capacity(size as usize);
    while let Some(chunk) = resp.chunk().await.map_err(|_| failed())? {
        if body.len() + chunk.len() > size as usize {
            return Err(failed());
        }
        body.extend_from_slice(&chunk);
    }
    if body.len() != size as usize {
        return Err(failed());
    }
    verify_digest(&body, file)?;
    Ok(body.into())
}

async fn transfer(app: &App, src: String, dst: String, file: &FileInfo) -> Result<()> {
    let _slot = app
        .source_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::unavailable("File transfer is busy. Try again shortly."))?;
    let bytes = bounded_get(app, src, file).await?;
    app.http
        .put(dst)
        .body(bytes)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| Error::unavailable("The storage service could not confirm the transfer."))?;
    Ok(())
}

async fn relay_download(
    State(app): State<App>,
    Path((workspace, agent, id)): Path<(String, String, Uuid)>,
    headers: HeaderMap,
) -> Result<axum::response::Response> {
    use axum::{
        http::{HeaderValue, header},
        response::IntoResponse,
    };
    let person = principal(&app, &headers, &workspace, &agent, false).await?;
    let (file, ready, sid) = entry(&app, &workspace, &person, &agent, id).await?;
    if !ready {
        return Err(Error::missing());
    }
    let _slot = app
        .source_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::unavailable("File transfer is busy. Try again shortly."))?;
    let url = if file.saved {
        storage()?.download_url(&file)?
    } else {
        adapter(&app)?
            .download_url(&sid, &file.path)
            .await
            .map_err(Error::unavailable)?
    };
    let name: String = file
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut res = bounded_get(&app, url, &file).await?.into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    res.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
            .map_err(|_| Error::bad("Invalid filename."))?,
    );
    Ok(res)
}

async fn save_file(
    State(app): State<App>,
    Path((workspace, agent, id)): Path<(String, String, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let person = principal(&app, &headers, &workspace, &agent, false).await?;
    let (file, ready, sid) = entry(&app, &workspace, &person, &agent, id).await?;
    if !ready {
        return Err(Error::missing());
    }
    if !file.saved {
        let dst = storage()?.signed_url("PUT", &file, Utc::now())?;
        let src = adapter(&app)?
            .download_url(&sid, &file.path)
            .await
            .map_err(Error::unavailable)?;
        transfer(&app, src, dst, &file).await?;
        sqlx::query("UPDATE analysis_files SET saved=true WHERE id=$1")
            .bind(file.id)
            .execute(&app.pool)
            .await?;
    }
    Ok(Json(json!({"id":id,"saved":true})))
}

async fn restore_file(
    State(app): State<App>,
    Path((workspace, agent, id)): Path<(String, String, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let person = principal(&app, &headers, &workspace, &agent, true).await?;
    let (file, ready, sid) = entry(&app, &workspace, &person, &agent, id).await?;
    if !ready || !file.saved {
        return Err(Error::missing());
    }
    if file.expires_at <= Utc::now() {
        let src = storage()?.download_url(&file)?;
        let dst = adapter(&app)?
            .upload_url(&sid, &file.path)
            .await
            .map_err(Error::unavailable)?;
        transfer(&app, src, dst, &file).await?;
        sqlx::query("UPDATE analysis_files SET expires_at=now()+interval '24 hours' WHERE id=$1")
            .bind(file.id)
            .execute(&app.pool)
            .await?;
    }
    Ok(Json(json!({"id":id})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn file() -> FileInfo {
        FileInfo {
            id: Uuid::nil(),
            name: "Q&A.xlsx".into(),
            path: "00000000000000000000000000000000.xlsx".into(),
            size: 3,
            kind: "input".into(),
            created_at: Utc::now(),
            expires_at: Utc::now(),
            saved: false,
            sha256: Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into()),
        }
    }

    #[test]
    fn file_types_and_machine_paths() {
        for name in [
            "Résumé.PDF",
            "readme.md",
            "brief.DoCx",
            "data.XLSX",
            "page.txt",
            "a.py",
            "log.json",
            "people.tsv",
            "region.csv",
        ] {
            assert!(valid_file(name, false).is_ok());
            let (id, path) = output_path(name).unwrap();
            assert!(path.starts_with(&id.simple().to_string()) && !path.contains('/'));
        }
        for name in [
            "a.html",
            "sample.xlsm",
            "a.exe",
            "../book.xlsx",
            "folder\\file.csv",
            ".hidden.pdf",
            "",
        ] {
            assert!(valid_file(name, false).is_err());
        }
        assert!(valid_file("result.png", false).is_err());
        assert!(valid_file("result.png", true).is_ok());
    }

    #[test]
    fn binds_upload_to_immutable_bytes_and_hides_mount_path() {
        let file = file();
        assert!(verify_digest(b"abc", &file).is_ok());
        assert!(verify_digest(b"xyz", &file).is_err());
        assert!(serde_json::to_value(file).unwrap().get("path").is_none());
    }

    #[test]
    fn archive_urls_bind_method_object_and_expiration() {
        let a = Archive {
            endpoint: "https://demo.s3.example".into(),
            bucket: "test-bucket".into(),
            region: "us-east-1".into(),
            access_key: "test-key".into(),
            secret_key: "test-secret".into(),
        };
        let at = Utc.with_ymd_and_hms(2026, 11, 30, 0, 0, 0).unwrap();
        let mut artifact = file();
        let get = a.signed_url("GET", &artifact, at).unwrap();
        let url = reqwest::Url::parse(&get).unwrap();
        assert_eq!(
            url.path(),
            "/test-bucket/analysis/00000000000000000000000000000000.xlsx"
        );
        let values: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(values["X-Amz-Expires"], "300");
        assert_eq!(
            values["X-Amz-Credential"],
            "test-key/20261130/us-east-1/s3/aws4_request"
        );
        // Independent AWS botocore S3SigV4QueryAuth vector for the synthetic inputs above.
        assert_eq!(
            values["X-Amz-Signature"],
            "c7fcae49ffe05b237b171e7a2e28a9cc160c9fd291cb826786adb15ce6b0b2ea"
        );
        assert_ne!(get, a.signed_url("PUT", &artifact, at).unwrap());
        artifact.path = "00000000000000000000000000000001.xlsx".into();
        assert_ne!(get, a.signed_url("GET", &artifact, at).unwrap());
    }
}

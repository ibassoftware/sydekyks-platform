use crate::{
    App, auth, db,
    error::{Error, Result},
    work,
};
use axum::{
    Json, Router,
    body::{Bytes, to_bytes},
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use image::{
    ImageDecoder, ImageFormat, ImageReader, codecs::jpeg::JpegEncoder, imageops::FilterType,
};
use serde_json::{Value, json};
use std::io::Cursor;
use uuid::Uuid;

const MAX_BYTES: usize = 6 * 1024 * 1024;
const MAX_DIMENSION: u32 = 4096;
const AVATAR_EDGE: u32 = 512;

pub fn router() -> Router<App> {
    Router::new()
        .route("/agent-portraits/{portrait}", get(read))
        .route(
            "/workspaces/{workspace}/agents/{agent}/portrait",
            post(upload),
        )
        .route(
            "/workspaces/{workspace}/agents/{agent}/portrait/remove",
            post(remove),
        )
}

fn raster_error() -> Error {
    Error::bad("Choose a JPEG, PNG or WebP image up to 6 MB and 4,096 pixels on each side.")
}

fn encode(bytes: Bytes) -> Result<Vec<u8>> {
    let format = image::guess_format(&bytes).map_err(|_| raster_error())?;
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
    ) {
        return Err(raster_error());
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(80 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| raster_error())?;
    let orientation = decoder.orientation().map_err(|_| raster_error())?;
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(|_| raster_error())?;
    image.apply_orientation(orientation);
    let thumbnail = image.resize_to_fill(AVATAR_EDGE, AVATAR_EDGE, FilterType::Triangle);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 88)
        .encode_image(&thumbnail.to_rgb8())
        .map_err(|_| raster_error())?;
    Ok(jpeg)
}

async fn read(
    State(app): State<App>,
    Path(portrait): Path<Uuid>,
    headers: HeaderMap,
) -> Result<impl IntoResponse> {
    let account = auth::account(&app, &headers).await?;
    let mut tx = app.pool.begin().await?;
    let (workspace, agent, jpeg): (String, String, Vec<u8>) = sqlx::query_as(
        "SELECT a.workspace,a.agent,a.jpeg FROM agent_portraits a
         JOIN memberships m ON m.workspace=a.workspace
         WHERE a.id=$1 AND m.account=$2",
    )
    .bind(portrait)
    .bind(account)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(Error::missing)?;
    let (ws, _) = db::load(&mut tx, &workspace, false).await?;
    let actor = db::actor(&mut tx, &ws, account).await?;
    if actor.invited
        || !ws.agent(&agent).is_some_and(|agent| {
            agent.visible_to(&actor) && agent.custom_portrait == Some(portrait)
        })
    {
        return Err(Error::missing());
    }
    tx.commit().await?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        jpeg,
    ))
}

async fn authorized(app: &App, headers: &HeaderMap, workspace: &str, agent: &str) -> Result<Uuid> {
    auth::same_origin(app, headers)?;
    let account = auth::account(app, headers).await?;
    db::membership(&app.pool, workspace, account).await?;
    let mut tx = app.pool.begin().await?;
    let (ws, _) = db::load(&mut tx, workspace, false).await?;
    let actor = db::actor(&mut tx, &ws, account).await?;
    work::allow(!actor.invited && ws.agent(agent).is_some_and(|agent| agent.can_edit(&actor)))?;
    tx.commit().await?;
    Ok(account)
}

async fn upload(
    State(app): State<App>,
    Path((workspace, agent)): Path<(String, String)>,
    request: Request,
) -> Result<Json<Value>> {
    let account = authorized(&app, request.headers(), &workspace, &agent).await?;
    let _slot = app
        .source_slots
        .try_acquire()
        .map_err(|_| Error::unavailable("Portrait uploads are busy. Try again shortly."))?;
    let bytes = to_bytes(request.into_body(), MAX_BYTES)
        .await
        .map_err(|_| {
            Error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Choose an image up to 6 MB.".into(),
            )
        })?;
    let jpeg = tokio::task::spawn_blocking(move || encode(bytes))
        .await
        .map_err(|_| Error::unavailable("The portrait could not be processed."))??;
    update(&app, &workspace, &agent, account, Some(jpeg)).await
}

async fn remove(
    State(app): State<App>,
    Path((workspace, agent)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let account = authorized(&app, &headers, &workspace, &agent).await?;
    update(&app, &workspace, &agent, account, None).await
}

async fn update(
    app: &App,
    workspace: &str,
    agent: &str,
    account: Uuid,
    jpeg: Option<Vec<u8>>,
) -> Result<Json<Value>> {
    let mut tx = app.pool.begin().await?;
    let (mut ws, _) = db::load(&mut tx, workspace, true).await?;
    let actor = db::actor(&mut tx, &ws, account).await?;
    let record = ws
        .agent_list
        .iter_mut()
        .find(|row| row.id == agent)
        .ok_or_else(Error::missing)?;
    work::allow(!actor.invited && record.can_edit(&actor))?;
    record.custom_portrait = if let Some(jpeg) = jpeg {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO agent_portraits(workspace,agent,id,jpeg) VALUES($1,$2,$3,$4)
             ON CONFLICT(workspace,agent) DO UPDATE SET id=excluded.id,jpeg=excluded.jpeg",
        )
        .bind(workspace)
        .bind(agent)
        .bind(id)
        .bind(jpeg)
        .execute(&mut *tx)
        .await?;
        Some(id)
    } else {
        sqlx::query("DELETE FROM agent_portraits WHERE workspace=$1 AND agent=$2")
            .bind(workspace)
            .bind(agent)
            .execute(&mut *tx)
            .await?;
        None
    };
    let revision = db::save(&mut tx, &ws).await?;
    work::decorate(app, &mut tx, &mut ws).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"result":true,"view":db::view(&ws,actor,revision)}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    #[test]
    fn encodes_a_square_and_rejects_non_raster_input() {
        let photo = image::DynamicImage::new_rgb8(670, 624);
        let mut bytes = Cursor::new(Vec::new());
        photo.write_to(&mut bytes, ImageFormat::Png).unwrap();
        let jpeg = encode(Bytes::from(bytes.into_inner())).unwrap();
        let stored = image::load_from_memory_with_format(&jpeg, ImageFormat::Jpeg).unwrap();
        assert_eq!(stored.dimensions(), (AVATAR_EDGE, AVATAR_EDGE));
        assert!(
            encode(Bytes::from_static(
                b"<svg xmlns='http://www.w3.org/2000/svg'/>"
            ))
            .is_err()
        );
    }
}

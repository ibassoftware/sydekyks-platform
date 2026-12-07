use crate::{
    App, auth, db,
    error::{Error, Result},
    run, work,
};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

#[derive(FromRow, Serialize)]
#[serde(rename_all = "camelCase")]
struct Schedule {
    revision: Uuid,
    enabled: bool,
    minutes: i32,
    daily_at: Option<NaiveTime>,
    timezone: String,
    task: String,
    next_at: DateTime<Utc>,
    last_at: Option<DateTime<Utc>>,
    last_run: Option<String>,
    last_outcome: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Edit {
    revision: Option<Uuid>,
    enabled: bool,
    minutes: i32,
    daily_at: Option<NaiveTime>,
    task: Option<String>,
}

async fn load(tx: &mut Transaction<'_, Postgres>, w: &str, a: &str) -> Result<Option<Schedule>> {
    Ok(sqlx::query_as("SELECT revision,enabled,minutes,daily_at,timezone,COALESCE(task,'') AS task,next_at,last_at,last_run,last_outcome FROM agent_schedules WHERE workspace=$1 AND agent=$2")
       .bind(w).bind(a).fetch_optional(&mut **tx).await?)
}

fn next_time(
    anchor: DateTime<Utc>,
    after: DateTime<Utc>,
    minutes: i32,
    daily: Option<NaiveTime>,
    zone: &str,
) -> Result<DateTime<Utc>> {
    if minutes < 30 {
        return Err(Error::bad("Choose an interval of at least 30 minutes."));
    }
    if let Some(time) = daily {
        let tz = zone
            .parse::<Tz>()
            .map_err(|_| Error::bad("Choose a valid workspace time zone."))?;
        let mut date = after.with_timezone(&tz).date_naive();
        for _ in 0..3 {
            let wall = date.and_time(time);
            // At a spring-forward gap, use the first available minute. A repeated hour fires once.
            for offset in 0..=180 {
                if let Some(next) = tz
                    .from_local_datetime(&(wall + Duration::minutes(offset)))
                    .earliest()
                {
                    if next.with_timezone(&Utc) > after {
                        return Ok(next.with_timezone(&Utc));
                    }
                    break;
                }
            }
            date = date
                .succ_opt()
                .ok_or_else(|| Error::bad("Schedule date is out of range."))?;
        }
        return Err(Error::bad(
            "Unable to resolve the daily time in this time zone.",
        ));
    }
    let seconds = i64::from(minutes) * 60;
    let steps = (after - anchor).num_seconds().max(0) / seconds + 1;
    anchor
        .checked_add_signed(Duration::seconds(seconds * steps))
        .ok_or_else(|| Error::bad("The interval exceeds the supported date range."))
}

pub async fn get(
    State(app): State<App>,
    Path((w, a)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let account = auth::account(&app, &headers).await?;
    db::membership(&app.pool, &w, account).await?;
    let mut tx = app.pool.begin().await?;
    let (ws, _) = db::load(&mut tx, &w, false).await?;
    let actor = db::actor(&mut tx, &ws, account).await?;
    work::allow(ws.agent(&a).ok_or_else(Error::missing)?.can_edit(&actor))?;
    Ok(Json(json!({"schedule":load(&mut tx,&w,&a).await?})))
}
pub async fn save(
    State(app): State<App>,
    Path((w, a)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<Edit>,
) -> Result<Json<Value>> {
    auth::same_origin(&app, &headers)?;
    let account = auth::account(&app, &headers).await?;
    db::membership(&app.pool, &w, account).await?;
    let mut tx = app.pool.begin().await?;
    let (ws, _) = db::load(&mut tx, &w, true).await?;
    let actor = db::actor(&mut tx, &ws, account).await?;
    let agent = ws.agent(&a).ok_or_else(Error::missing)?;
    work::allow(agent.can_edit(&actor))?;
    if input.enabled && (agent.current_version == 0 || agent.state != "Active") {
        return Err(Error::conflict(
            "Publish and activate this agent before starting a schedule.",
        ));
    }
    if input.daily_at.is_some() && input.minutes != 1440 {
        return Err(Error::bad(
            "Choose a daily interval for a time-of-day schedule.",
        ));
    }
    let previous = load(&mut tx, &w, &a).await?;
    if previous.as_ref().map(|s| s.revision) != input.revision {
        return Err(Error::conflict(
            "This schedule changed. Reload its settings before saving.",
        ));
    }
    // Older clients can still send a task. A cadence-only edit preserves existing text.
    let task = match input.task {
        Some(text) => Some(work::limited(&text, 8000, true)?).filter(|s| !s.is_empty()),
        None => previous
            .as_ref()
            .filter(|s| !s.task.is_empty())
            .map(|s| s.task.clone()),
    };
    let now = Utc::now();
    let eligible_after = previous
        .as_ref()
        .and_then(|s| s.last_at)
        .map_or(now, |last| {
            now.max(last + Duration::minutes(30) - Duration::seconds(1))
        });
    let next = next_time(
        now,
        eligible_after,
        input.minutes,
        input.daily_at,
        &ws.timezone,
    )?;
    sqlx::query("INSERT INTO agent_schedules(workspace,agent,owner_account,revision,enabled,minutes,daily_at,timezone,task,next_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT(workspace,agent) DO UPDATE SET owner_account=excluded.owner_account,revision=excluded.revision,enabled=excluded.enabled,minutes=excluded.minutes,daily_at=excluded.daily_at,timezone=excluded.timezone,task=excluded.task,next_at=excluded.next_at,lease_until=NULL")
        .bind(&w).bind(&a).bind(account).bind(Uuid::new_v4()).bind(input.enabled).bind(input.minutes).bind(input.daily_at).bind(&ws.timezone).bind(task).bind(next).execute(&mut *tx).await?;
    let result = load(&mut tx, &w, &a).await?;
    tx.commit().await?;
    Ok(Json(json!({"schedule":result})))
}

#[derive(FromRow)]
pub struct Due {
    pub workspace: String,
    pub agent: String,
    pub owner_account: Uuid,
    pub revision: Uuid,
    pub next_at: DateTime<Utc>,
    minutes: i32,
    daily_at: Option<NaiveTime>,
    timezone: String,
    pub task: Option<String>,
}
impl Due {
    pub async fn active(&self, tx: &mut Transaction<'_, Postgres>) -> Result<()> {
        let ok:Option<bool>=sqlx::query_scalar("SELECT enabled FROM agent_schedules WHERE workspace=$1 AND agent=$2 AND revision=$3 AND next_at=$4 FOR UPDATE")
            .bind(&self.workspace).bind(&self.agent).bind(self.revision).bind(self.next_at).fetch_optional(&mut **tx).await?;
        if ok != Some(true) {
            return Err(Error::conflict("The schedule was changed or paused."));
        }
        Ok(())
    }
}
async fn dispatch(app: App, due: Due) -> Result<()> {
    let dispatched = run::scheduled(&app, &due).await;
    let (run, status, enabled) = match dispatched {
        Ok(value) => {
            let run = &value.0["result"]["run"];
            let status = run["status"].as_str().unwrap_or("Unknown");
            (
                run["id"].as_str().map(str::to_owned),
                status.to_string(),
                !matches!(status, "Blocked" | "Uncertain"),
            )
        }
        Err(e)
            if matches!(
                e.0,
                StatusCode::SERVICE_UNAVAILABLE | StatusCode::INTERNAL_SERVER_ERROR
            ) =>
        {
            return Err(e);
        }
        Err(e) => (None, e.1, false),
    };
    let finished = Utc::now();
    let earliest = finished + Duration::minutes(30);
    let mut next = next_time(
        due.next_at,
        finished,
        due.minutes,
        due.daily_at,
        &due.timezone,
    )?;
    if next < earliest {
        next = if due.daily_at.is_some() {
            next_time(
                due.next_at,
                earliest - Duration::milliseconds(1),
                due.minutes,
                due.daily_at,
                &due.timezone,
            )?
        } else {
            earliest
        };
    }
    sqlx::query("UPDATE agent_schedules SET enabled=$5,lease_until=NULL,last_at=now(),last_run=$6,last_outcome=$7,next_at=$8 WHERE workspace=$1 AND agent=$2 AND revision=$3 AND next_at=$4")
        .bind(&due.workspace).bind(&due.agent).bind(due.revision).bind(due.next_at).bind(enabled).bind(run).bind(status).bind(next).execute(&app.pool).await?;
    Ok(())
}
pub async fn worker(app: App) {
    let mut tasks = tokio::task::JoinSet::new();
    let mut timer = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        timer.tick().await;
        while tasks.try_join_next().is_some() {}
        while tasks.len() < 4 {
            let due=sqlx::query_as::<_,Due>("WITH due AS (SELECT workspace,agent FROM agent_schedules WHERE enabled AND next_at<=now() AND (lease_until IS NULL OR lease_until<=now()) ORDER BY next_at LIMIT 1 FOR UPDATE SKIP LOCKED) UPDATE agent_schedules s SET lease_until=now()+interval '5 minutes' FROM due WHERE (s.workspace,s.agent)=(due.workspace,due.agent) RETURNING s.workspace,s.agent,s.owner_account,s.revision,s.next_at,s.minutes,s.daily_at,s.timezone,s.task")
                .fetch_optional(&app.pool).await;
            let Ok(Some(due)) = due else { break };
            let app = app.clone();
            tasks.spawn(async move {
                if dispatch(app, due).await.is_err() {
                    eprintln!("Scheduled run deferred for retry.");
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interval_floor_and_coalescing() {
        let now: DateTime<Utc> = "2026-11-30T07:00:00Z".parse().unwrap();
        assert!(next_time(now, now, 29, None, "UTC").is_err());
        assert_eq!(
            next_time(now, now + Duration::minutes(96), 30, None, "UTC").unwrap(),
            now + Duration::minutes(120)
        );
    }
    #[test]
    fn daily_dst() {
        let after = "2026-03-28T12:00:00Z".parse().unwrap();
        let time = NaiveTime::from_hms_opt(2, 30, 0);
        assert_eq!(
            next_time(after, after, 1440, time, "Europe/Paris")
                .unwrap()
                .to_rfc3339(),
            "2026-03-29T01:00:00+00:00"
        );
        let after = "2026-10-25T00:31:00Z".parse().unwrap();
        assert_eq!(
            next_time(after, after, 1440, time, "Europe/Paris")
                .unwrap()
                .to_rfc3339(),
            "2026-10-26T01:30:00+00:00"
        );
    }
}

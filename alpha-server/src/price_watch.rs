use crate::{App, meter::Tariff};
use chrono::{DateTime, NaiveDate, Utc};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, types::Json};
use std::{sync::RwLock, time::Duration};

const SOURCE: &str = "https://api-docs.deepseek.com/quick_start/pricing/";

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    #[default]
    Pending,
    Matched,
    Changed,
    Unrecognized,
    FetchFailed,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    status: Status,
    blocked: bool,
    checked_at: Option<DateTime<Utc>>,
    last_match: Option<DateTime<Utc>>,
    calendar_low: bool,
}
impl Observation {
    fn update(&self, status: Status, calendar_low: bool, now: DateTime<Utc>) -> Self {
        Self {
            status,
            calendar_low,
            checked_at: Some(now),
            last_match: if status == Status::Matched {
                Some(now)
            } else {
                self.last_match
            },
            blocked: match status {
                Status::Matched => false,
                Status::Changed | Status::Unrecognized => true,
                _ => self.blocked,
            },
        }
    }
}

pub struct Watch(RwLock<Observation>);
impl Watch {
    pub async fn load(pool: &PgPool, model: &str) -> anyhow::Result<Self> {
        let row: Option<Json<Observation>> =
            sqlx::query_scalar("SELECT observation FROM managed_price_watch WHERE model=$1")
                .bind(model)
                .fetch_optional(pool)
                .await?;
        Ok(Self(RwLock::new(row.map(|r| r.0).unwrap_or_default())))
    }
    pub fn status(&self) -> Observation {
        self.0.read().expect("price watch").clone()
    }
    pub fn blocked(&self) -> bool {
        self.0.read().expect("price watch").blocked
    }
}

fn micros(cell: &str) -> Option<u64> {
    let price = cell.strip_prefix('$')?;
    let (whole, fraction) = price.split_once('.').unwrap_or((price, ""));
    if whole.is_empty()
        || !whole.bytes().all(|c| c.is_ascii_digit())
        || fraction.len() > 6
        || !fraction.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let f = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()?
    };
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(f * 10u64.pow(6 - fraction.len() as u32))
}

fn compare(html: &str, tariff: &Tariff) -> Status {
    let document = Html::parse_document(html);
    let table = Selector::parse("table").unwrap();
    let tr = Selector::parse("tr").unwrap();
    let td = Selector::parse("td, th").unwrap();
    let p = Selector::parse("p").unwrap();
    let clean = |node: scraper::ElementRef<'_>| {
        node.text()
            .flat_map(str::split_whitespace)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let schedule = tariff
        .supplier_schedule_note
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if !document.select(&p).any(|para| clean(para) == schedule) {
        return Status::Unrecognized;
    }
    for tab in document.select(&table) {
        let mut rows = tab.select(&tr);
        let Some(header) = rows.next() else { continue };
        let names = header.select(&td).map(clean).collect::<Vec<_>>();
        if names.first().map(String::as_str) != Some("MODEL") {
            continue;
        }
        let Some(index) = names
            .iter()
            .skip(1)
            .position(|name| name.split_whitespace().next() == Some(tariff.model.as_str()))
        else {
            return Status::Unrecognized;
        };
        let mut bucket = None;
        let mut values = [[None; 3]; 2];
        for row in rows {
            let cells = row.select(&td).map(clean).collect::<Vec<_>>();
            if let Some(label) = cells.iter().find(|s| s.contains("TOKENS")) {
                bucket = match label.as_str() {
                    "1M INPUT TOKENS (CACHE HIT)" => Some(0),
                    "1M INPUT TOKENS (CACHE MISS)" => Some(1),
                    "1M OUTPUT TOKENS" => Some(2),
                    _ => None,
                };
            }
            let Some((position, side)) =
                cells
                    .iter()
                    .enumerate()
                    .find_map(|(i, v)| match v.as_str() {
                        "OFF-PEAK" => Some((i, 0)),
                        "PEAK" => Some((i, 1)),
                        _ => None,
                    })
            else {
                continue;
            };
            let Some(b) = bucket else {
                return Status::Unrecognized;
            };
            let Some(value) = cells.get(position + index + 1).and_then(|s| micros(s)) else {
                return Status::Unrecognized;
            };
            if values[side][b].replace(value).is_some() {
                return Status::Unrecognized;
            }
        }
        if values.iter().flatten().any(Option::is_none) {
            return Status::Unrecognized;
        }
        for (seen, approved) in values.iter().zip([tariff.off_peak, tariff.peak]) {
            if *seen
                != [
                    Some(approved.cached_microusd_per_million),
                    Some(approved.uncached_microusd_per_million),
                    Some(approved.output_microusd_per_million),
                ]
            {
                return Status::Changed;
            }
        }
        return Status::Matched;
    }
    Status::Unrecognized
}

async fn observe(http: &reqwest::Client, tariff: &Tariff) -> Status {
    let Ok(mut response) = http.get(SOURCE).send().await else {
        return Status::FetchFailed;
    };
    if !response.status().is_success() {
        return Status::FetchFailed;
    }
    let mut bytes = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if bytes.len() + chunk.len() <= 1024 * 1024 => {
                bytes.extend_from_slice(&chunk)
            }
            Ok(None) => break,
            Ok(Some(_)) => return Status::Unrecognized,
            Err(_) => return Status::FetchFailed,
        }
    }
    std::str::from_utf8(&bytes)
        .map(|s| compare(s, tariff))
        .unwrap_or(Status::Unrecognized)
}

fn calendar_low(through: NaiveDate, now: DateTime<Utc>) -> bool {
    (through - now.date_naive()).num_days() < 60
}

pub async fn notify_operator(message: &str) {
    eprintln!("Managed pricing: {message}");
    #[cfg(target_os = "macos")]
    {
        // All notification bodies are fixed operator messages, never supplier or customer input.
        let script = format!("display notification \"{message}\" with title \"Sydekyks pricing\"");
        let mut command = tokio::process::Command::new("/usr/bin/osascript");
        command.args(["-e", &script]).kill_on_drop(true);
        let _ = tokio::time::timeout(Duration::from_secs(5), command.status()).await;
    }
}

pub async fn monitor(app: App) {
    let Some(rule) = app.config.managed_tariff.as_ref() else {
        return;
    };
    loop {
        let previous = app.price_watch.status();
        let status = observe(&app.http, rule).await;
        let now = Utc::now();
        let next = previous.update(status, calendar_low(rule.calendar_through, now), now);
        // A newly observed mismatch takes effect immediately. A recovery is made durable first.
        if next.blocked {
            app.price_watch.0.write().expect("price watch").blocked = true;
        }
        let saved = sqlx::query(
            "INSERT INTO managed_price_watch(model,observation) VALUES($1,$2)
             ON CONFLICT(model) DO UPDATE SET observation=excluded.observation",
        )
        .bind(&rule.model)
        .bind(Json(&next))
        .execute(&app.pool)
        .await
        .is_ok();
        if saved {
            *app.price_watch.0.write().expect("price watch") = next.clone();
            if next.status != previous.status {
                let message = match next.status {
                    Status::Changed => Some(
                        "Supplier prices changed. Review the approved tariff to resume Managed AI.",
                    ),
                    Status::Unrecognized => Some(
                        "The supplier pricing terms or table changed. Review the tariff to resume Managed AI.",
                    ),
                    Status::FetchFailed => Some(
                        "Supplier pricing could not be checked. The service will retry in 15 minutes.",
                    ),
                    Status::Matched if previous.status != Status::Pending => {
                        Some("The published prices match the approved tariff again.")
                    }
                    _ => None,
                };
                if let Some(message) = message {
                    notify_operator(message).await;
                }
            }
            if next.calendar_low && !previous.calendar_low {
                notify_operator("Holiday calendar coverage is running low. Review the next official holiday calendar.").await;
            }
        } else {
            eprintln!(
                "Managed pricing: cannot persist the supplier check; retrying in 15 minutes."
            );
        }
        tokio::time::sleep(Duration::from_secs(if saved && status == Status::Matched {
            6 * 3600
        } else {
            15 * 60
        }))
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rule() -> Tariff {
        serde_json::from_str(include_str!("../pricing/deepseek-flash.json")).unwrap()
    }
    fn page(rule: &Tariff) -> String {
        let mut page = String::from(
            "<table><tr><td>MODEL</td><td>other</td><td>deepseek-flash<sup>(1)</sup></td></tr>",
        );
        for (label, a, b) in [
            ("1M INPUT TOKENS<br>(CACHE HIT)", "0.003", "0.006"),
            ("1M INPUT TOKENS<br>(CACHE MISS)", "0.15", "0.3"),
            ("1M OUTPUT TOKENS", "0.6", "1.2"),
        ] {
            page += &format!(
                "<tr><td>{label}</td><td>OFF-PEAK</td><td>$9</td><td>${a}</td></tr><tr><td>PEAK</td><td>$18</td><td>${b}</td></tr>"
            );
        }
        format!("{page}</table><p>{}</p>", rule.supplier_schedule_note)
    }
    #[test]
    fn comparison_uses_the_configured_column_and_all_rates_and_schedule_terms() {
        let rule = rule();
        let sample = page(&rule);
        assert_eq!(compare(&sample, &rule), Status::Matched);
        assert_eq!(
            compare(&sample.replace("$0.003", "$0.004"), &rule),
            Status::Changed
        );
        assert_eq!(
            compare(&sample.replace("06:00", "07:00"), &rule),
            Status::Unrecognized
        );
        assert_eq!(
            compare(&sample.replace("CACHE MISS", "READ"), &rule),
            Status::Unrecognized
        );
        assert_eq!(
            compare(&sample.replace("deepseek-flash", "another-model"), &rule),
            Status::Unrecognized
        );
        assert_eq!(
            compare(&sample.replace("$1.2", "n/a"), &rule),
            Status::Unrecognized
        );
        assert_eq!(
            compare(&sample.replace("$9", "$42"), &rule),
            Status::Matched
        );
    }
    #[test]
    fn transient_fetch_failure_preserves_price_decision_until_confirmed() {
        let now = Utc::now();
        let ok = Observation::default().update(Status::Matched, false, now);
        let outage = ok.update(Status::FetchFailed, false, now);
        assert!(!outage.blocked);
        let prior = outage.update(Status::Changed, false, now);
        let restored: Observation =
            serde_json::from_value(serde_json::to_value(&prior).unwrap()).unwrap();
        assert!(restored.update(Status::FetchFailed, true, now).blocked);
        assert!(!restored.update(Status::Matched, true, now).blocked);
        assert!(calendar_low(now.date_naive(), now));
    }
}

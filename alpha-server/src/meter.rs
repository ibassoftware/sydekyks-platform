use chrono::{DateTime, Datelike, Duration, NaiveDate, Timelike, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Rates {
    pub cached_microusd_per_million: u64,
    pub uncached_microusd_per_million: u64,
    pub output_microusd_per_million: u64,
}

impl Rates {
    fn combine(self, other: Self, select: fn(u64, u64) -> u64) -> Self {
        Self {
            cached_microusd_per_million: select(
                self.cached_microusd_per_million,
                other.cached_microusd_per_million,
            ),
            uncached_microusd_per_million: select(
                self.uncached_microusd_per_million,
                other.uncached_microusd_per_million,
            ),
            output_microusd_per_million: select(
                self.output_microusd_per_million,
                other.output_microusd_per_million,
            ),
        }
    }
    fn valid(self) -> bool {
        self.uncached_microusd_per_million > 0 && self.output_microusd_per_million > 0
    }

    /// Millionths of a microdollar, before any rounding.
    fn cost(self, cached: u64, uncached: u64, output: u64) -> Option<u128> {
        [
            (cached, self.cached_microusd_per_million),
            (uncached, self.uncached_microusd_per_million),
            (output, self.output_microusd_per_million),
        ]
        .into_iter()
        .try_fold(0u128, |total, (n, r)| {
            total.checked_add(u128::from(n) * u128::from(r))
        })
    }
}

const SUPPLIER_MICROUSD_PER_CREDIT: u64 = 150_000;
pub fn display_credits(cost: u128) -> f64 {
    cost as f64 / (SUPPLIER_MICROUSD_PER_CREDIT as f64 * 1_000_000.0)
}
pub(crate) fn units(cost: u128) -> Option<i64> {
    i64::try_from(cost.div_ceil(u128::from(SUPPLIER_MICROUSD_PER_CREDIT) * 1_000_000 / 100)).ok()
}

/// Frozen at admission so a rate change cannot reprice an existing execution.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxPrice {
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list_microusd: Option<u32>,
    pub retail_microusd: u64,
    pub retail_microusd_per_credit: u64,
    pub executed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icypeas: Option<IcypeasUsage>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IcypeasUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_microusd: Option<u32>,
    pub retail_hundredths_microusd: u64,
    pub hundredths_per_result: u32,
    pub results: u32,
}

impl SandboxPrice {
    pub fn quote(configured_list_microusd: u32) -> Self {
        // Composio Platform, Pro "Sandbox execution" add-on. A zero legacy
        // setting meant unpriced and now uses the reviewed public list rate.
        let (version, list) = match configured_list_microusd {
            0 | 100 => ("composio-pro-sandbox-2026-11-30", 100),
            rate => ("operator-sandbox-v1", rate),
        };
        Self {
            version: version.into(),
            list_microusd: Some(list),
            retail_microusd: u64::from(list) * 2,
            retail_microusd_per_credit: 300_000,
            executed: false,
            icypeas: None,
        }
    }

    pub fn app_call(list: u32) -> Self {
        Self {
            version: "composio-app-session-v1".into(),
            list_microusd: Some(list),
            retail_microusd: u64::from(list) * 2,
            retail_microusd_per_credit: 300_000,
            executed: false,
            icypeas: None,
        }
    }

    pub fn native_odoo(retail_microusd: u32) -> Self {
        Self {
            version: "native-odoo-workspace-v1".into(),
            list_microusd: None,
            retail_microusd: u64::from(retail_microusd),
            retail_microusd_per_credit: 300_000,
            executed: false,
            icypeas: None,
        }
    }

    pub fn icypeas(unit_microusd: u32, hundredths_per_result: u32, results: u32) -> Self {
        let supplier =
            u64::from(unit_microusd) * u64::from(hundredths_per_result) * u64::from(results);
        Self {
            version: "icypeas-3x-2026-12-07".into(),
            list_microusd: None,
            retail_microusd: (supplier * 3).div_ceil(100),
            retail_microusd_per_credit: 300_000,
            executed: false,
            icypeas: Some(IcypeasUsage {
                unit_microusd: Some(unit_microusd),
                retail_hundredths_microusd: supplier * 3,
                hundredths_per_result,
                results,
            }),
        }
    }
    /// Same unrounded accounting units as managed model receipts. The wallet
    /// represents $0.15 of supplier value or $0.30 at the reference retail price.
    pub fn unit_cost(&self) -> Option<u128> {
        if let Some(usage) = &self.icypeas {
            let hundredths = u128::from(usage.retail_hundredths_microusd);
            return (hundredths * u128::from(SUPPLIER_MICROUSD_PER_CREDIT) * 10_000)
                .checked_div(u128::from(self.retail_microusd_per_credit));
        }
        (u128::from(self.retail_microusd) * u128::from(SUPPLIER_MICROUSD_PER_CREDIT) * 1_000_000)
            .checked_div(u128::from(self.retail_microusd_per_credit))
    }
}

#[derive(Clone, Deserialize)]
pub struct RateWindow {
    pub model: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    #[serde(flatten)]
    pub rates: Rates,
}

pub struct Tokens {
    pub input: u64,
    pub cached: u64,
    pub uncached: u64,
    pub output: u64,
}

#[derive(Clone, Deserialize)]
pub struct Tariff {
    pub model: String,
    pub version: String,
    pub peak_hours_utc: Vec<[u32; 2]>,
    pub off_peak: Rates,
    pub peak: Rates,
    pub calendar_from: NaiveDate,
    pub calendar_through: NaiveDate,
    pub holidays: Vec<[NaiveDate; 2]>,
    pub supplier_schedule_note: String,
}

impl Tariff {
    pub fn valid(&self, model: &str) -> bool {
        let hours = self
            .peak_hours_utc
            .iter()
            .map(|[start, end]| format!("{start:02}:00 - {end:02}:00"))
            .collect::<Vec<_>>()
            .join(" and ");
        let published_rule = format!(
            "Peak hours are {hours} UTC, Monday through Friday, excluding Chinese public holidays."
        );
        self.model == model
            && !self.version.trim().is_empty()
            && !self.peak_hours_utc.is_empty()
            && self.supplier_schedule_note.contains(&published_rule)
            && self.peak.valid()
            && self.off_peak.valid()
            && self.calendar_from <= self.calendar_through
            && self.peak_hours_utc.iter().all(|[s, e]| s < e && *e <= 24)
            && self
                .peak_hours_utc
                .windows(2)
                .all(|pair| pair[0][1] <= pair[1][0])
            && self
                .holidays
                .iter()
                .all(|[s, e]| self.calendar_from <= *s && s <= e && *e <= self.calendar_through)
    }

    // Published rules have UTC hour boundaries. Two possible rates after the reviewed
    // calendar ends still bound the cost without guessing a holiday or stopping service.
    fn band(&self, at: DateTime<Utc>) -> Band {
        let date = at.date_naive();
        let peak = date.weekday().number_from_monday() <= 5
            && self
                .peak_hours_utc
                .iter()
                .any(|[s, e]| (*s..*e).contains(&at.hour()));
        let known = (self.calendar_from..=self.calendar_through).contains(&date);
        let holiday = self.holidays.iter().any(|[s, e]| s <= &date && &date <= e);
        let hour = date.and_hms_opt(at.hour(), 0, 0).unwrap().and_utc();
        let rates = if peak && !known {
            vec![self.off_peak, self.peak]
        } else if peak && !holiday {
            vec![self.peak]
        } else {
            vec![self.off_peak]
        };
        Band {
            from: hour,
            until: hour + Duration::hours(1),
            rates,
        }
    }

    pub fn quote(&self, at: DateTime<Utc>) -> Quote {
        let first = self.band(at);
        let next = self.band(first.until);
        let bands = if next.from
            <= at + Duration::seconds(crate::provider::MANAGED_TIMEOUT_SECONDS as i64 + 5)
        {
            vec![first, next]
        } else {
            vec![first]
        };
        Quote {
            version: self.version.clone(),
            bands,
        }
    }
}

#[derive(Clone)]
struct Band {
    from: DateTime<Utc>,
    until: DateTime<Utc>,
    rates: Vec<Rates>,
}

pub struct Quote {
    version: String,
    bands: Vec<Band>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PricingReceipt {
    pub version: String,
    pub dispatched: DateTime<Utc>,
    pub received: DateTime<Utc>,
    pub provider_response_id: Option<String>,
    pub applicable_rates: Vec<Rates>,
    pub min_model_units: i64,
    pub max_model_units: i64,
}

impl PricingReceipt {
    pub(crate) fn unrounded(&self, usage: &crate::model::ModelUsage) -> Option<u128> {
        let rates = self
            .applicable_rates
            .iter()
            .copied()
            .reduce(|a, b| a.combine(b, u64::min))?;
        rates.cost(
            usage.cached_input_tokens?,
            usage.uncached_input_tokens?,
            usage.output_tokens,
        )
    }
}

impl Quote {
    pub fn explicit<'a>(
        model: &str,
        windows: impl Iterator<Item = &'a RateWindow>,
        at: DateTime<Utc>,
    ) -> Result<Self, &'static str> {
        let end = at + Duration::seconds(crate::provider::MANAGED_TIMEOUT_SECONDS as i64 + 5);
        let mut relevant: Vec<_> = windows
            .filter(|w| w.model == model && w.ends_at > at && w.starts_at <= end)
            .collect();
        relevant.sort_by_key(|w| w.starts_at);
        let mut cursor = at;
        let mut bands = Vec::new();
        for w in relevant {
            if !w.rates.valid() || w.ends_at <= w.starts_at || w.starts_at > cursor {
                return Err(
                    "Managed AI has a gap in its approved prices. Ask the operator to renew pricing.",
                );
            }
            if !bands.is_empty() && w.starts_at < cursor {
                return Err(
                    "Managed AI pricing windows overlap. Ask the operator to check the rates.",
                );
            }
            bands.push(Band {
                from: w.starts_at,
                until: w.ends_at,
                rates: vec![w.rates],
            });
            cursor = w.ends_at;
        }
        if cursor <= end {
            return Err(
                "Managed AI needs approved rates for this request. Ask the operator to renew pricing.",
            );
        }
        Ok(Self {
            version: "explicit-window".into(),
            bands,
        })
    }

    pub fn reserve(&self, max_input: u64, max_output: u64) -> Option<i64> {
        let ceiling = self
            .bands
            .iter()
            .flat_map(|b| b.rates.iter().copied())
            .reduce(|a, b| a.combine(b, u64::max))?;
        units(
            ceiling
                .cost(max_input, 0, max_output)?
                .max(ceiling.cost(0, max_input, max_output)?),
        )
    }

    pub fn settle(
        &self,
        dispatched: DateTime<Utc>,
        received: DateTime<Utc>,
        tokens: Tokens,
        provider_response_id: Option<String>,
    ) -> Option<PricingReceipt> {
        if received < dispatched
            || dispatched < self.bands.first()?.from
            || received >= self.bands.last()?.until
            || tokens.cached.checked_add(tokens.uncached)? != tokens.input
        {
            return None;
        }
        let mut rates = Vec::new();
        for rate in self
            .bands
            .iter()
            .filter(|b| b.from <= received && b.until > dispatched)
            .flat_map(|b| &b.rates)
        {
            if !rates.contains(rate) {
                rates.push(*rate);
            }
        }
        let floor = rates
            .iter()
            .copied()
            .reduce(|a, b| a.combine(b, u64::min))?;
        let ceiling = rates
            .iter()
            .copied()
            .reduce(|a, b| a.combine(b, u64::max))?;
        Some(PricingReceipt {
            version: self.version.clone(),
            dispatched,
            received,
            provider_response_id,
            applicable_rates: rates,
            min_model_units: units(floor.cost(tokens.cached, tokens.uncached, tokens.output)?)?,
            max_model_units: units(ceiling.cost(tokens.cached, tokens.uncached, tokens.output)?)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_odoo_uses_the_configured_retail_fee() {
        let fee = SandboxPrice::native_odoo(3_000);
        assert_eq!(units(fee.unit_cost().unwrap()), Some(1));
        assert_eq!(display_credits(fee.unit_cost().unwrap()), 0.01);
        assert!(!fee.executed);
    }

    fn time(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }
    fn tariff() -> Tariff {
        serde_json::from_str(include_str!("../pricing/deepseek-flash.json")).unwrap()
    }
    fn usage() -> Tokens {
        Tokens {
            input: 1_000_000,
            cached: 0,
            uncached: 1_000_000,
            output: 100_000,
        }
    }
    fn check(rule: &Tariff, from: &str, to: &str, expected: [i64; 3]) {
        let at = time(from);
        let quote = rule.quote(at);
        let reserved = quote.reserve(1_000_000, 100_000).unwrap();
        let receipt = quote
            .settle(at, time(to), usage(), Some("test-receipt".into()))
            .unwrap();
        assert_eq!(
            [reserved, receipt.min_model_units, receipt.max_model_units],
            expected
        );
        assert!(receipt.max_model_units <= reserved);
        assert_eq!(
            receipt.provider_response_id.as_deref(),
            Some("test-receipt")
        );
    }
    #[test]
    fn recurring_boundaries_and_unused_reservation() {
        let rule = tariff();
        assert!(rule.valid("deepseek-flash"));
        check(
            &rule,
            "2026-11-30T00:59:55Z",
            "2026-11-30T01:00:03Z",
            [280, 140, 280],
        );
        check(
            &rule,
            "2026-11-30T09:59:55Z",
            "2026-11-30T10:00:03Z",
            [280, 140, 280],
        );
        check(
            &rule,
            "2026-11-30T00:59:55Z",
            "2026-11-30T00:59:59Z",
            [280, 140, 140],
        );
        check(
            &rule,
            "2026-11-30T01:00:00Z",
            "2026-11-30T01:00:03Z",
            [280, 280, 280],
        );
        check(
            &rule,
            "2026-11-30T10:00:00Z",
            "2026-11-30T10:00:03Z",
            [140, 140, 140],
        );
    }
    #[test]
    fn weekends_holidays_and_unpublished_calendar_remain_bounded() {
        let rule = tariff();
        check(
            &rule,
            "2027-01-01T02:00:00Z",
            "2027-01-01T02:00:01Z",
            [140, 140, 140],
        );
        check(
            &rule,
            "2027-02-08T07:00:00Z",
            "2027-02-08T07:00:01Z",
            [140, 140, 140],
        );
        check(
            &rule,
            "2026-12-05T02:00:00Z",
            "2026-12-05T02:00:03Z",
            [140, 140, 140],
        );
        check(
            &rule,
            "2028-01-03T07:00:00Z",
            "2028-01-03T07:00:03Z",
            [280, 140, 280],
        );
        check(
            &rule,
            "2028-01-03T22:00:00Z",
            "2028-01-03T22:00:03Z",
            [140, 140, 140],
        );
    }
    #[test]
    fn bounds_count_each_token_class_when_prices_move_in_different_directions() {
        let mut rule = tariff();
        rule.peak.output_microusd_per_million = 300_000;
        check(
            &rule,
            "2026-11-30T00:59:55Z",
            "2026-11-30T01:00:03Z",
            [240, 120, 240],
        );
        rule.peak_hours_utc = vec![[4, 6]];
        assert!(!rule.valid("deepseek-flash"));
    }
    #[test]
    fn explicit_windows_accept_adjacency_and_reject_gaps_overlaps_and_invalid_usage() {
        let rule = tariff();
        let at = time("2026-11-30T09:59:55Z");
        let edge = at + Duration::seconds(5);
        let before = RateWindow {
            model: rule.model.clone(),
            starts_at: at,
            ends_at: edge,
            rates: rule.peak,
        };
        let after = RateWindow {
            model: rule.model.clone(),
            starts_at: edge,
            ends_at: edge + Duration::hours(1),
            rates: rule.off_peak,
        };
        let quote = Quote::explicit(&rule.model, [&after, &before].into_iter(), at).unwrap();
        let result = quote.settle(at, edge, usage(), None).unwrap();
        assert_eq!((result.min_model_units, result.max_model_units), (140, 280));
        assert!(Quote::explicit(&rule.model, [&before, &before, &after].into_iter(), at).is_err());
        assert!(Quote::explicit(&rule.model, [&after].into_iter(), at).is_err());
        assert!(Quote::explicit(&rule.model, [&before].into_iter(), at).is_err());
        assert!(Quote::explicit("different", [&before, &after].into_iter(), at).is_err());
        assert!(quote.settle(edge, at, usage(), None).is_none());
        assert!(quote.settle(at, after.ends_at, usage(), None).is_none());
        assert!(
            quote
                .settle(
                    at,
                    edge,
                    Tokens {
                        cached: 1,
                        ..usage()
                    },
                    None
                )
                .is_none()
        );
        let current = rule.quote(time("2026-11-30T10:03:00Z"));
        let at = time("2026-11-30T10:03:00Z");
        for (tokens, expected) in [
            (
                Tokens {
                    input: 1_000_000,
                    cached: 1_000_000,
                    uncached: 0,
                    output: 0,
                },
                2,
            ),
            (
                Tokens {
                    input: 2,
                    cached: 1,
                    uncached: 1,
                    output: 1,
                },
                1,
            ),
            (
                Tokens {
                    input: 0,
                    cached: 0,
                    uncached: 0,
                    output: 0,
                },
                0,
            ),
        ] {
            assert_eq!(
                current
                    .settle(at, at, tokens, None)
                    .unwrap()
                    .min_model_units,
                expected
            );
        }
    }
}

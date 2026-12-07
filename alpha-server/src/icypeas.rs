//! Workspace-scoped Icypeas reads. Only reviewed operations can dispatch a request.
use crate::{
    App,
    error::{Error, Result},
    meter::SandboxPrice,
};
use serde_json::{Value, json};
use std::time::Duration;

pub const APP: &str = "icypeas";
const BASE: &str = "https://app.icypeas.com/api";
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Count,
    Search,
    Lookup,
    Async,
    Verify,
    Scrape,
}
pub struct Operation {
    pub slug: &'static str,
    pub name: &'static str,
    path: &'static str,
    kind: Kind,
    fields: &'static [&'static str],
    // Hundredths of a supplier credit per billable result.
    rate: u32,
}
macro_rules! op {
    ($slug:literal,$name:literal,$path:literal,$kind:ident,$fields:expr,$rate:literal) => {
        Operation {
            slug: $slug,
            name: $name,
            path: $path,
            kind: Kind::$kind,
            fields: $fields,
            rate: $rate,
        }
    };
}
pub const OPS: &[Operation] = &[
    op!(
        "find_people",
        "Find people",
        "/find-people",
        Search,
        &["query", "limit", "token"],
        2
    ),
    op!(
        "count_people",
        "Count matching people",
        "/find-people/count",
        Count,
        &["query"],
        0
    ),
    op!(
        "find_companies",
        "Find companies",
        "/find-companies",
        Search,
        &["query", "limit", "token"],
        2
    ),
    op!(
        "count_companies",
        "Count matching companies",
        "/find-companies/count",
        Count,
        &["query"],
        0
    ),
    op!(
        "find_email",
        "Find a professional email",
        "/email-search",
        Async,
        &["firstname", "lastname", "domainOrCompany"],
        100
    ),
    op!(
        "verify_email",
        "Verify an email",
        "/email-verification",
        Verify,
        &["email"],
        10
    ),
    op!(
        "domain_emails",
        "Find emails at a company",
        "/domain-search",
        Async,
        &["domainOrCompany"],
        100
    ),
    op!(
        "profile_url",
        "Find a LinkedIn profile URL",
        "/url-search/profile",
        Lookup,
        &["firstname", "lastname", "companyOrDomain", "jobTitle"],
        100
    ),
    op!(
        "company_url",
        "Find a LinkedIn company URL",
        "/url-search/company",
        Lookup,
        &["companyOrDomain"],
        100
    ),
    op!(
        "read_profile",
        "Read a LinkedIn profile",
        "/scrape/profile",
        Scrape,
        &["url"],
        150
    ),
    op!(
        "read_company",
        "Read a LinkedIn company profile",
        "/scrape/company",
        Scrape,
        &["url"],
        50
    ),
    op!(
        "reverse_email",
        "Find a profile from an email",
        "/reverse-email-lookup",
        Lookup,
        &["email"],
        1000
    ),
];
pub fn operation(slug: &str) -> Option<&'static Operation> {
    OPS.iter().find(|op| op.slug == slug)
}
impl Operation {
    pub fn schema(&self) -> Value {
        let mut props = json!({});
        for &field in self.fields {
            props[field] = match field {
                "query" => {
                    json!({"type":"object","description":"Icypeas filters. For people use currentJobTitle, firstname, lastname or currentCompanyName; for companies use name or industry. Text filters take {include:[values]}."})
                }
                "limit" => json!({"type":"integer","minimum":1,"maximum":25,"default":5}),
                _ => json!({"type":"string"}),
            };
        }
        let required: Vec<_> = self
            .fields
            .iter()
            .filter(|s| !matches!(**s, "limit" | "token" | "jobTitle"))
            .collect();
        json!({"type":"object","properties":props,"required":required,"additionalProperties":false})
    }
    pub fn row(&self) -> Value {
        json!({"slug":self.slug,"name":self.name,"description":self.description(),"readOnly":true})
    }
    fn description(&self) -> String {
        match self.kind {
            Kind::Count => "Free Icypeas count.".into(),
            Kind::Verify => "Uses 0.1 Icypeas credit per completed verification.".into(),
            Kind::Search => "Uses 0.02 Icypeas credit per returned result.".into(),
            _ => format!(
                "Uses {} Icypeas {} per match.",
                self.rate as f64 / 100.0,
                if self.rate == 100 {
                    "credit"
                } else {
                    "credits"
                }
            ),
        }
    }
    pub fn prepare(&self, args: &Value) -> std::result::Result<(Value, u32), &'static str> {
        let object = args.as_object().ok_or("Supply an arguments object.")?;
        if object.keys().any(|k| !self.fields.contains(&k.as_str())) {
            return Err("Use only the fields listed for this tool.");
        }
        if matches!(self.kind, Kind::Search | Kind::Count) {
            let query = args["query"]
                .as_object()
                .filter(|q| !q.is_empty())
                .ok_or("Provide at least one Icypeas search filter.")?;
            let mut body = json!({"query":query});
            let n = if self.kind == Kind::Search {
                let limit = args
                    .get("limit")
                    .map_or(Some(5), Value::as_u64)
                    .filter(|n| (1..=25).contains(n))
                    .ok_or("Choose between 1 and 25 results.")?;
                body["pagination"] = json!({"size":limit});
                if let Some(t) = args.get("token") {
                    body["pagination"]["token"] = json!(
                        t.as_str()
                            .filter(|v| v.len() <= 4096)
                            .ok_or("Invalid pagination token.")?
                    );
                }
                limit as u32
            } else {
                0
            };
            return Ok((body, n));
        }
        for &field in self.fields {
            if field == "jobTitle" && !object.contains_key(field) {
                continue;
            }
            let s = args[field]
                .as_str()
                .filter(|v| v.len() <= 500 && !v.chars().any(char::is_control))
                .ok_or("Supply the required text fields.")?;
            if !matches!(field, "firstname" | "lastname") && s.trim().is_empty() {
                return Err("A required field is empty.");
            }
        }
        if self.fields.contains(&"firstname")
            && ["firstname", "lastname"]
                .iter()
                .all(|f| args[*f].as_str().unwrap_or("").trim().is_empty())
        {
            return Err("Supply a first or last name.");
        }
        if self.kind == Kind::Scrape {
            let prefix = if self.slug == "read_company" {
                "https://www.linkedin.com/company/"
            } else {
                "https://www.linkedin.com/in/"
            };
            if !args["url"]
                .as_str()
                .is_some_and(|s| s.starts_with(prefix) && s.len() > prefix.len())
            {
                return Err("Supply the full LinkedIn URL for this type of profile.");
            }
        }
        Ok((args.clone(), 1))
    }
    pub fn price(&self, unit: u32, results: u32) -> SandboxPrice {
        SandboxPrice::icypeas(unit, self.rate, results)
    }
}
pub async fn configured(app: &App, workspace: &str) -> Result<bool> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS(SELECT FROM icypeas_connections WHERE workspace=$1)")
            .bind(workspace)
            .fetch_one(&app.pool)
            .await?,
    )
}
pub fn purpose(ws: &str) -> String {
    format!("icypeas/workspace/{ws}")
}

#[derive(Debug)]
pub enum Failure {
    Rejected(&'static str),
    Unknown,
}
async fn request(
    http: &reqwest::Client,
    base: &str,
    key: &str,
    path: &str,
    body: &Value,
    get: bool,
) -> std::result::Result<Value, Failure> {
    let url = format!("{base}{path}");
    let req = if get {
        {
            let mut target = reqwest::Url::parse(&url).map_err(|_| Failure::Unknown)?;
            target
                .query_pairs_mut()
                .append_pair("url", body["url"].as_str().unwrap_or(""));
            http.get(target)
        }
    } else {
        http.post(url).json(body)
    };
    let mut res = req
        .header("Authorization", key)
        .timeout(Duration::from_secs(16))
        .send()
        .await
        .map_err(|_| Failure::Unknown)?;
    if !res.status().is_success() {
        return Err(match res.status().as_u16() {
            401 | 403 => Failure::Rejected(
                "Icypeas rejected this key or its permissions. Ask your platform administrator to check the connection.",
            ),
            402 => Failure::Rejected("This Icypeas account needs supplier credits."),
            429 => Failure::Rejected("Icypeas is rate-limiting this workspace. Try again later."),
            400 | 422 => Failure::Rejected(
                "Icypeas rejected the search inputs. Check the fields and filters.",
            ),
            _ => Failure::Unknown,
        });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| Failure::Unknown)? {
        if bytes.len() + chunk.len() > 2_000_000 {
            return Err(Failure::Unknown);
        }
        bytes.extend(chunk);
    }
    let data: Value = serde_json::from_slice(&bytes).map_err(|_| Failure::Unknown)?;
    match data["success"].as_bool() {
        Some(true) => Ok(data),
        Some(false) if data["validationErrors"].is_array() => Err(Failure::Rejected(
            "Icypeas rejected the search inputs. Check the fields and filters.",
        )),
        _ => Err(Failure::Unknown),
    }
}
pub async fn validate(app: &App, key: &str) -> Result<()> {
    let res = request(
        &app.http,
        BASE,
        key,
        "/find-companies/count",
        &json!({"query":{"name":{"include":["Icypeas"]}}}),
        false,
    )
    .await;
    match res {
        Ok(v) if v["total"].is_u64() => Ok(()),
        Err(Failure::Rejected(msg)) => Err(Error::bad(msg)),
        _ => Err(Error::unavailable(
            "Could not verify the Icypeas key. Try again when the service is available.",
        )),
    }
}
pub struct Answer {
    pub count: u32,
    pub data: Value,
    pub id: Option<String>,
}
pub enum Dispatch {
    Done(Answer),
    Pending(String),
}
fn identifier(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.len() <= 200 && !s.chars().any(char::is_control))
        .map(str::to_owned)
}
impl Operation {
    fn decode(&self, v: Value, limit: u32) -> std::result::Result<Dispatch, Failure> {
        let id = identifier(&v["searchId"]);
        let (count, data) = match self.kind {
            Kind::Count => (
                0,
                json!({"total":v["total"].as_u64().ok_or(Failure::Unknown)?}),
            ),
            Kind::Search => {
                let rows = v["leads"].as_array().ok_or(Failure::Unknown)?;
                if rows.len() > limit as usize {
                    return Err(Failure::Unknown);
                }
                let data = rows
                    .iter()
                    .map(|row| {
                        let mut brief = json!({});
                        for field in [
                            "firstname",
                            "lastname",
                            "headline",
                            "profileUrl",
                            "lastJobTitle",
                            "lastCompanyName",
                            "lastCompanyWebsite",
                            "address",
                            "name",
                            "url",
                            "domain",
                            "website",
                            "industry",
                            "location",
                        ] {
                            if let Some(value) = row.get(field) {
                                brief[field] = value.clone();
                            }
                        }
                        brief
                    })
                    .collect::<Vec<_>>();
                (
                    rows.len() as u32,
                    json!({"results":data,"total":v["total"],"nextToken":v["pagination"]["token"]}),
                )
            }
            Kind::Async | Kind::Verify => {
                return Ok(Dispatch::Pending(
                    identifier(&v["item"]["_id"]).ok_or(Failure::Unknown)?,
                ));
            }
            _ => match v["status"].as_str() {
                Some("FOUND" | "DEBITED") => {
                    let result = v
                        .get("result")
                        .or_else(|| v.get("results"))
                        .filter(|v| !v.is_null())
                        .ok_or(Failure::Unknown)?;
                    (1, result.clone())
                }
                Some("NOT_FOUND" | "DEBITED_NOT_FOUND") => (0, json!({"found":false})),
                _ => return Err(Failure::Unknown),
            },
        };
        Ok(Dispatch::Done(Answer { count, data, id }))
    }
    pub async fn dispatch(
        &self,
        app: &App,
        key: &str,
        body: &Value,
        limit: u32,
    ) -> std::result::Result<Dispatch, Failure> {
        self.decode(
            request(
                &app.http,
                BASE,
                key,
                self.path,
                body,
                self.kind == Kind::Scrape,
            )
            .await?,
            limit,
        )
    }
    fn result(&self, id: &str, page: &Value) -> std::result::Result<Option<Answer>, Failure> {
        let row = page["items"]
            .as_array()
            .and_then(|a| a.iter().find(|r| r["_id"] == id))
            .ok_or(Failure::Unknown)?;
        let count = match row["status"].as_str() {
            Some("NONE" | "SCHEDULED" | "IN_PROGRESS") => return Ok(None),
            Some("FOUND" | "DEBITED") => 1,
            Some("NOT_FOUND" | "DEBITED_NOT_FOUND") => u32::from(self.kind == Kind::Verify),
            Some("BAD_INPUT" | "CREDITS_MISSING" | "INSUFFICIENT_FUNDS" | "ABORTED") => {
                return Err(Failure::Rejected(
                    "Icypeas could not complete this search. Check its inputs and account balance.",
                ));
            }
            _ => return Err(Failure::Unknown),
        };
        Ok(Some(Answer {
            count,
            data: json!({"status":row["status"],"result":row["results"]}),
            id: Some(id.into()),
        }))
    }
    pub async fn poll(
        &self,
        app: &App,
        key: &str,
        id: &str,
    ) -> std::result::Result<Answer, Failure> {
        let body = json!({"mode":"single","id":id});
        let deadline = tokio::time::Instant::now() + Duration::from_secs(48);
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(3)).await;
            // A rejected poll does not establish whether the original search was charged.
            let Ok(page) = request(
                &app.http,
                BASE,
                key,
                "/bulk-single-searchs/read",
                &body,
                false,
            )
            .await
            else {
                continue;
            };
            if let Some(answer) = self.result(id, &page)? {
                return Ok(answer);
            }
        }
        Err(Failure::Unknown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn list_is_bounded_and_bills_only_returned_rows() {
        let op = operation("find_people").unwrap();
        let (body, limit) = op
            .prepare(&json!({"query":{"firstname":{"include":["Ada"]}},"limit":5}))
            .unwrap();
        assert_eq!(body["pagination"]["size"], 5);
        let Dispatch::Done(answer) = op
            .decode(json!({"leads":[{"firstname":"Ada"}],"total":1000}), limit)
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(answer.count, 1);
        assert!(
            op.prepare(&json!({"query":{"name":{}},"limit":26}))
                .is_err()
        );
        assert!(
            op.prepare(&json!({"query":{"name":{}},"url":"https://example.org"}))
                .is_err()
        );
        assert!(op.decode(json!({"leads":[{},{}]}), 1).is_err());
        let credit = crate::meter::display_credits(op.price(19000, 1).unit_cost().unwrap());
        assert!((credit - 0.0038).abs() < 0.00000001);
        assert_eq!(
            op.price(4159, 1)
                .icypeas
                .unwrap()
                .retail_hundredths_microusd,
            24954
        );
    }
    #[test]
    fn supplier_settlement_depends_on_operation_and_terminal_status() {
        for (slug, status, expected) in [
            ("find_email", "FOUND", 1),
            ("domain_emails", "DEBITED", 1),
            ("find_email", "DEBITED_NOT_FOUND", 0),
            ("verify_email", "NOT_FOUND", 1),
        ] {
            let op = operation(slug).unwrap();
            let page = json!({"items":[{"_id":"one","status":status,"results":{}}]});
            assert_eq!(op.result("one", &page).unwrap().unwrap().count, expected);
            assert!(op.result("other", &page).is_err());
        }
        let op = operation("verify_email").unwrap();
        assert!(
            op.result(
                "one",
                &json!({"items":[{"_id":"one","status":"SCHEDULED"}]})
            )
            .unwrap()
            .is_none()
        );
        assert!(matches!(
            op.result(
                "one",
                &json!({"items":[{"_id":"one","status":"NEW_STATUS"}]})
            ),
            Err(Failure::Unknown)
        ));
        assert_eq!(
            operation("count_people")
                .unwrap()
                .price(19000, 0)
                .unit_cost(),
            Some(0)
        );
        for (slug, amount) in [
            ("find_email", 0.19),
            ("verify_email", 0.019),
            ("read_profile", 0.285),
            ("reverse_email", 1.9),
        ] {
            assert!(
                (crate::meter::display_credits(
                    operation(slug)
                        .unwrap()
                        .price(19000, 1)
                        .unit_cost()
                        .unwrap()
                ) - amount)
                    .abs()
                    < 1e-10
            );
        }
    }
}

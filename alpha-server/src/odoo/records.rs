//! Company-scoped, read-only workflows on AGT's iBAS installation.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    reference: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receivable {
    reference: String,
    as_of: String,
}

impl Connection {
    pub(crate) async fn read_agt_record(
        &self,
        app: &App,
        workspace: &str,
        operation: Operation,
        args: &Value,
    ) -> Result<Value> {
        let session = self.session(app, workspace).await?;
        let company = self.company_id;
        if session.company().await? != company {
            return Err(Error::conflict("Reconnect iBAS for the original company."));
        }
        let reader = Reader {
            connection: self,
            session: &session,
            company,
        };
        match operation {
            Operation::ServiceHistory => {
                let input: Reference = parse(args)?;
                reader
                    .service_history(&actions::bounded_text(&input.reference, 90)?)
                    .await
            }
            Operation::DeliveryBilling => {
                let input: Reference = parse(args)?;
                reader
                    .delivery_billing(&actions::bounded_text(&input.reference, 90)?)
                    .await
            }
            Operation::Receivable => {
                let input: Receivable = parse(args)?;
                let (as_of, _) = dates(&input.as_of, &input.as_of)?;
                reader
                    .receivable(&actions::bounded_text(&input.reference, 90)?, as_of)
                    .await
            }
            _ => Err(Error::bad("Choose the matching AGT record review.")),
        }
    }
}

struct Reader<'a> {
    connection: &'a Connection,
    session: &'a Session,
    company: i64,
}

impl Reader<'_> {
    async fn search(
        &self,
        model: &str,
        domain: Value,
        fields: &[&str],
        limit: usize,
    ) -> Result<Vec<Value>> {
        let raw = self
            .session
            .execute(
                model,
                "search_read",
                json!([domain]),
                json!({
                    "fields":fields,"limit":limit,"order":"id desc",
                    "context":{"force_company":self.company,"allowed_company_ids":[self.company]}
                }),
            )
            .await?;
        let rows = raw.as_array().ok_or_else(unavailable)?;
        rows.iter()
            .map(|row| {
                let id = row["id"]
                    .as_i64()
                    .filter(|id| *id > 0)
                    .ok_or_else(unavailable)?;
                let mut item = serde_json::Map::new();
                item.insert("id".into(), json!(id));
                item.insert(
                    "record_url".into(),
                    json!(self.connection.record_url(model, id)),
                );
                for &field in fields {
                    item.insert(field.into(), row[field].clone());
                }
                Ok(Value::Object(item))
            })
            .collect()
    }

    async fn exact(&self, model: &str, domain: Value, fields: &[&str]) -> Result<Value> {
        let mut rows = self.search(model, domain, fields, 2).await?;
        if rows.len() != 1 {
            return Err(Error::conflict(
                "The exact reference did not match one eligible record in the connected company.",
            ));
        }
        rows.pop().ok_or_else(unavailable)
    }

    async fn service_history(&self, reference: &str) -> Result<Value> {
        let job = self
            .exact(
                "asiaglobal.job_order",
                json!([
                    ["name", "=", reference],
                    ["state", "=", "done"],
                    ["customer_id.company_id", "=", self.company]
                ]),
                &["name", "state", "customer_id", "equipment_id"],
            )
            .await?;
        let mut reports = self
            .search(
                "asiaglobal.service_report",
                json!([
                    ["jo_id", "=", job["id"]],
                    ["jo_id.customer_id.company_id", "=", self.company]
                ]),
                &["name", "visit_date", "recommendation", "service_rendered"],
                6,
            )
            .await?;
        let more_reports = reports.len() > 5;
        reports.truncate(5);
        for report in &mut reports {
            for field in ["recommendation", "service_rendered"] {
                if let Some(text) = report[field].as_str() {
                    report[field] = json!(text.chars().take(500).collect::<String>());
                }
            }
            let mut parts = self
                .search(
                    "asiaglobal.service_report_parts",
                    json!([
                        ["service_report", "=", report["id"]],
                        [
                            "service_report.jo_id.customer_id.company_id",
                            "=",
                            self.company
                        ]
                    ]),
                    &["description", "product_qty"],
                    11,
                )
                .await?;
            report["more_parts"] = json!(parts.len() > 10);
            parts.truncate(10);
            report["parts"] = json!(parts);
        }
        Ok(json!({"job":job,"reports":reports,"more_reports":more_reports}))
    }

    async fn delivery_billing(&self, reference: &str) -> Result<Value> {
        let delivery = self
            .exact(
                "stock.picking",
                json!([
                    ["name", "=", reference],
                    ["company_id", "=", self.company],
                    ["state", "=", "done"],
                    ["picking_type_id.code", "=", "outgoing"]
                ]),
                &["name", "partner_id", "date_done", "origin"],
            )
            .await?;
        let origin = delivery["origin"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Error::conflict("This delivery does not identify an originating order.")
            })?;
        let order = self
            .exact(
                "sale.order",
                json!([
                    ["name", "=", origin],
                    ["company_id", "=", self.company],
                    ["state", "in", ["sale", "done"]]
                ]),
                &["name", "partner_id", "invoice_status"],
            )
            .await?;
        let mut invoices = self
            .search(
                "account.invoice",
                json!([
                    ["company_id", "=", self.company],
                    ["type", "=", "out_invoice"],
                    ["state", "!=", "cancel"],
                    "|",
                    "|",
                    ["invoice_line_ids.sale_line_ids.order_id", "=", order["id"]],
                    ["origin", "=", origin],
                    ["reference", "=", origin]
                ]),
                &["number", "state", "date_invoice"],
                11,
            )
            .await?;
        let more_invoices = invoices.len() > 10;
        invoices.truncate(10);
        let review = order["invoice_status"] == "to invoice" && invoices.is_empty();
        Ok(
            json!({"delivery":delivery,"order":order,"customer_invoices":invoices,
            "more_invoices":more_invoices,"needs_billing_review":review}),
        )
    }

    async fn receivable(&self, reference: &str, as_of: NaiveDate) -> Result<Value> {
        let mut invoice = self
            .exact(
                "account.invoice",
                json!([
                    ["number", "=", reference],
                    ["company_id", "=", self.company],
                    ["type", "=", "out_invoice"],
                    ["state", "in", ["open", "paid"]]
                ]),
                &[
                    "number",
                    "partner_id",
                    "state",
                    "date_invoice",
                    "date_due",
                    "residual",
                    "currency_id",
                ],
            )
            .await?;
        let issue = invoice["date_invoice"]
            .as_str()
            .and_then(|date| NaiveDate::parse_from_str(date, "%Y-%m-%d").ok());
        let due = invoice["date_due"]
            .as_str()
            .and_then(|date| NaiveDate::parse_from_str(date, "%Y-%m-%d").ok());
        let days = match (issue, due) {
            (Some(issue), Some(due))
                if issue <= as_of
                    && invoice["state"] == "open"
                    && invoice["residual"]
                        .as_f64()
                        .is_some_and(|balance| balance > 0.0) =>
            {
                Some((as_of - due).num_days().max(0))
            }
            _ => None,
        };
        invoice["due_comparison_date"] = json!(as_of.to_string());
        invoice["days_past_due"] = json!(days);
        invoice["balance_basis"] = json!("Current iBAS snapshot");
        Ok(invoice)
    }
}

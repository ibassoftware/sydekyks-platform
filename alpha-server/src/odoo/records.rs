//! Company-scoped, read-only workflows on AGT's iBAS installation.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    reference: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomerDelivery {
    customer: String,
    delivered_on: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DeliveryLookup {
    Reference(Reference),
    Customer(CustomerDelivery),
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
        timezone: &str,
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
            Operation::DeliveryBilling => match parse(args)? {
                DeliveryLookup::Reference(input) => {
                    let delivery = reader
                        .delivery_by_reference(&actions::bounded_text(&input.reference, 90)?)
                        .await?;
                    reader.delivery_billing(delivery).await
                }
                DeliveryLookup::Customer(input) => {
                    reader.customer_delivery_billing(input, timezone).await
                }
            },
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

const DELIVERY_FIELDS: &[&str] = &["name", "partner_id", "date_done", "origin"];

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
        self.search_ordered(model, domain, fields, limit, "id desc")
            .await
    }

    async fn search_ordered(
        &self,
        model: &str,
        domain: Value,
        fields: &[&str],
        limit: usize,
        order: &str,
    ) -> Result<Vec<Value>> {
        let raw = self
            .session
            .execute(
                model,
                "search_read",
                json!([domain]),
                json!({
                    "fields":fields,"limit":limit,"order":order,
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
        // Verified parent IDs and the integration user's record rules scope
        // these child reads. A repeated multi-level domain makes Odoo 11
        // expand the hierarchy before it applies the exact parent ID filter.
        let mut reports = self
            .search(
                "asiaglobal.service_report",
                json!([["jo_id", "=", job["id"]]]),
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
                    json!([["service_report", "=", report["id"]]]),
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

    async fn delivery_by_reference(&self, reference: &str) -> Result<Value> {
        self.exact(
            "stock.picking",
            json!([
                ["name", "=", reference],
                ["company_id", "=", self.company],
                ["state", "=", "done"],
                ["picking_type_id.code", "=", "outgoing"]
            ]),
            DELIVERY_FIELDS,
        )
        .await
    }

    async fn customer_delivery_billing(
        &self,
        input: CustomerDelivery,
        timezone: &str,
    ) -> Result<Value> {
        let name = search_pattern(&actions::bounded_text(&input.customer, 80)?)?;
        let mut customers = self
            .search(
                "res.partner",
                json!([
                    "|",
                    ["company_id", "=", self.company],
                    ["company_id", "=", false],
                    ["is_company", "=", true],
                    ["customer", "=", true],
                    ["name", "ilike", name]
                ]),
                &["name"],
                4,
            )
            .await?;
        if customers.len() != 1 {
            customers.truncate(3);
            return Ok(json!({"matching_customers":customers,"needs_customer":true}));
        }
        let customer = customers.pop().ok_or_else(unavailable)?;
        let mut domain = vec![
            json!(["company_id", "=", self.company]),
            json!(["partner_id.commercial_partner_id", "=", customer["id"]]),
            json!(["state", "=", "done"]),
            json!(["picking_type_id.code", "=", "outgoing"]),
            json!(["date_done", "!=", false]),
            json!(["origin", "!=", false]),
        ];
        if let Some(date) = &input.delivered_on {
            let (start, end) = dates(date, date)?;
            let end = end
                .succ_opt()
                .ok_or_else(|| Error::bad("Check the delivery date."))?;
            let timezone = timezone
                .parse()
                .map_err(|_| Error::bad("Set a valid workspace timezone."))?;
            domain.push(json!(["date_done", ">=", utc_bound(timezone, start)?]));
            domain.push(json!(["date_done", "<", utc_bound(timezone, end)?]));
        }
        let mut deliveries = self
            .search_ordered(
                "stock.picking",
                json!(domain),
                DELIVERY_FIELDS,
                4,
                "date_done desc, id desc",
            )
            .await?;
        if deliveries.is_empty() {
            return Ok(
                json!({"customer":customer,"delivered_on":input.delivered_on,"matching_deliveries":[]}),
            );
        }
        if input.delivered_on.is_some() && deliveries.len() > 1 {
            let more = deliveries.len() == 4;
            deliveries.truncate(3);
            return Ok(
                json!({"customer":customer,"delivered_on":input.delivered_on,
                "matching_deliveries":deliveries,"more_deliveries":more,"needs_delivery":true}),
            );
        }
        let mut review = self.delivery_billing(deliveries.remove(0)).await?;
        review["customer"] = customer;
        review["earlier_deliveries"] = json!(deliveries);
        review["selection"] = json!(if input.delivered_on.is_some() {
            "specified_date"
        } else {
            "latest_completed_delivery"
        });
        Ok(review)
    }

    async fn delivery_billing(&self, delivery: Value) -> Result<Value> {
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
                &["name", "partner_id", "invoice_status", "confirmation_date"],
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

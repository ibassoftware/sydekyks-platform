use super::*;
use crate::model::Workspace;
use sha2::{Digest, Sha256};
use sqlx::types::Json as DbJson;

pub const TOOL: &str = "prepare_draft_vendor_bill";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Input {
    supplier_id: i64,
    reference: String,
    date: NaiveDate,
    description: String,
    amount_minor: i32,
    rule: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    purchase_order: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PurchaseMatch {
    order_id: i64,
    line_id: i64,
    product_id: i64,
    uom_id: i64,
    number: String,
    received: f64,
    invoiced: f64,
    url: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Draft {
    input: Input,
    supplier: String,
    journal_id: i64,
    payable_id: i64,
    currency_id: i64,
    gl_id: i64,
    gl_code: String,
    gl_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    purchase: Option<PurchaseMatch>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    record_id: i64,
    url: String,
}

#[derive(sqlx::FromRow)]
struct Stored {
    revision: Uuid,
    proposal: DbJson<Draft>,
    receipt: Option<DbJson<Receipt>>,
    status: String,
    confirmed_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub fn schema() -> Value {
    json!({"type":"object","properties":{
        "supplier_id":{"type":"integer","minimum":1,"description":"An existing supplier ID returned by find_suppliers."},
        "reference":{"type":"string","maxLength":160},
        "date":{"type":"string","format":"date"},
        "description":{"type":"string","maxLength":200},
        "amount_minor":{"type":"integer","minimum":1,"maximum":100000000,"description":"The PHP amount in centavos for one line with no tax."},
        "rule":{"type":"string","maxLength":64,"description":"Exact authorized GL rule in the published instructions."},
        "purchase_order":{"type":"string","maxLength":90,"description":"Exact PO number printed on the invoice. Omit for an explicitly non-PO bill."}
    },"required":["supplier_id","reference","date","description","amount_minor","rule"],"additionalProperties":false})
}

fn clean(args: &Value) -> Result<Input> {
    let mut input: Input = parse(args)?;
    input.reference = actions::bounded_text(&input.reference, 160)?;
    input.description = actions::bounded_text(&input.description, 200)?;
    input.rule = actions::bounded_text(&input.rule, 64)?;
    input.purchase_order = input
        .purchase_order
        .as_deref()
        .map(|number| actions::bounded_text(number, 90))
        .transpose()?;
    if input.supplier_id <= 0 || !(1..=100_000_000).contains(&input.amount_minor) {
        return Err(Error::bad(
            "Supply an existing vendor and a positive PHP amount.",
        ));
    }
    Ok(input)
}

fn context(company: i64) -> Value {
    json!({"force_company":company,"allowed_company_ids":[company],"tracking_disable":true,
        "mail_create_nosubscribe":true,"mail_notify_force_send":false})
}

fn single(rows: &Value) -> Result<&Value> {
    let rows = rows.as_array().ok_or_else(unavailable)?;
    let [row] = rows.as_slice() else {
        return Err(Error::conflict(
            "Ask Finance to verify the supplier or journal configuration.",
        ));
    };
    Ok(row)
}

fn id(value: &Value) -> Result<i64> {
    value.as_i64().filter(|id| *id > 0).ok_or_else(unavailable)
}

async fn match_purchase(
    connection: &Connection,
    session: &Session,
    input: &Input,
    number: &str,
) -> Result<PurchaseMatch> {
    let company = connection.company_id;
    let ctx = context(company);
    let orders = session
        .execute(
            "purchase.order",
            "search_read",
            json!([[
                ["name", "=", number],
                ["partner_id", "=", input.supplier_id],
                ["company_id", "=", company],
                ["state", "in", ["purchase", "done"]],
                ["currency_id.name", "=", "PHP"]
            ]]),
            json!({"fields":["id","name"],"limit":2,"context":ctx}),
        )
        .await?;
    let Some([order]) = orders.as_array().map(Vec::as_slice) else {
        return Err(Error::conflict(
            "A unique confirmed PHP purchase order could not be found for this supplier and reference.",
        ));
    };
    let order_id = id(&order["id"])?;
    let records = session.execute("purchase.order.line", "search_read",
        json!([[["company_id","=",company],["order_id","=",order_id],["name","=",input.description],
            ["is_downpayment","=",false]]]),
        json!({"fields":["id","name","product_id","product_uom","price_unit","qty_received","qty_invoiced","taxes_id"],"limit":2,"context":ctx})).await?;
    let Some([line]) = records.as_array().map(Vec::as_slice) else {
        return Err(Error::conflict(
            "A unique line on the purchase order could not be matched to the invoice description.",
        ));
    };
    if !line["taxes_id"].as_array().is_some_and(Vec::is_empty)
        || line["price_unit"]
            .as_f64()
            .is_none_or(|cost| (cost * 100.0).round() != f64::from(input.amount_minor))
    {
        return Err(Error::conflict(
            "The invoice price or tax differs from the purchase order. Ask Finance to review it.",
        ));
    }
    let received = line["qty_received"].as_f64().ok_or_else(unavailable)?;
    let invoiced = line["qty_invoiced"].as_f64().ok_or_else(unavailable)?;
    if invoiced < 0.0 || received - invoiced < 1.0 {
        return Err(Error::conflict(
            "The purchase order has fewer than one received unit available to bill.",
        ));
    }
    Ok(PurchaseMatch {
        order_id,
        line_id: id(&line["id"])?,
        product_id: id(&line["product_id"][0])?,
        uom_id: id(&line["product_uom"][0])?,
        number: number.into(),
        received,
        invoiced,
        url: connection.record_url("purchase.order", order_id),
    })
}

impl Draft {
    async fn resolve(
        app: &App,
        workspace: &str,
        connection: &Connection,
        session: &Session,
        input: Input,
    ) -> Result<Self> {
        let company = connection.company_id;
        let ctx = context(company);
        let gl = connection
            .resolve_vendor_account(app, workspace, session, &input.rule)
            .await?;
        let suppliers = session.execute("res.partner", "search_read",
            json!([[["id","=",input.supplier_id],["supplier","=",true],"|",["company_id","=",company],["company_id","=",false]]]),
            json!({"fields":["name","property_account_payable_id","invoice_warn"],"limit":1,"context":ctx})).await?;
        let supplier = single(&suppliers)?;
        if supplier["invoice_warn"] != "no-message" {
            return Err(Error::conflict(
                "Ask Finance to review this supplier's invoice warning.",
            ));
        }
        let payable_id = id(&supplier["property_account_payable_id"][0])?;
        let accounts = session
            .execute(
                "account.account",
                "search_read",
                json!([[
                    ["id", "=", payable_id],
                    ["company_id", "=", company],
                    ["deprecated", "=", false],
                    ["internal_type", "=", "payable"]
                ]]),
                json!({"fields":["id"],"limit":1,"context":ctx}),
            )
            .await?;
        single(&accounts)?;
        let journals = session
            .execute(
                "account.journal",
                "search_read",
                json!([[
                    ["type", "=", "purchase"],
                    ["company_id", "=", company],
                    ["active", "=", true]
                ]]),
                json!({"fields":["id","currency_id"],"limit":2,"context":ctx}),
            )
            .await?;
        let journal = single(&journals)?;
        let companies = session
            .execute(
                "res.company",
                "read",
                json!([[company]]),
                json!({"fields":["currency_id"],"context":ctx}),
            )
            .await?;
        let company_currency = &single(&companies)?["currency_id"];
        let currency = journal["currency_id"]
            .as_array()
            .map(|_| &journal["currency_id"])
            .unwrap_or(company_currency);
        if currency[1] != "PHP" {
            return Err(Error::conflict(
                "This draft tool requires a PHP vendor-bill journal.",
            ));
        }
        let purchase = match input.purchase_order.as_deref() {
            Some(number) => Some(match_purchase(connection, session, &input, number).await?),
            None => None,
        };
        Ok(Self {
            input,
            supplier: supplier["name"].as_str().ok_or_else(unavailable)?.into(),
            journal_id: id(&journal["id"])?,
            payable_id,
            currency_id: id(&currency[0])?,
            gl_id: id(&gl["id"])?,
            gl_code: gl["code"].as_str().ok_or_else(unavailable)?.into(),
            gl_name: gl["name"].as_str().ok_or_else(unavailable)?.into(),
            purchase,
        })
    }

    fn values(&self, company: i64) -> Value {
        let mut values = json!({"type":"in_invoice","state":"draft","company_id":company,"partner_id":self.input.supplier_id,
            "journal_id":self.journal_id,"currency_id":self.currency_id,"account_id":self.payable_id,
            "payment_term_id":false,"fiscal_position_id":false,"partner_bank_id":false,
            "reference":self.input.reference,"date_invoice":self.input.date,
            "invoice_line_ids":[[0,0,{"name":self.input.description,"account_id":self.gl_id,
                "quantity":1,"price_unit":f64::from(self.input.amount_minor)/100.0,"invoice_line_tax_ids":[[6,0,[]]]}]]});
        if let Some(purchase) = &self.purchase {
            values["origin"] = json!(purchase.number);
            let line = &mut values["invoice_line_ids"][0][2];
            line["purchase_line_id"] = json!(purchase.line_id);
            line["product_id"] = json!(purchase.product_id);
            line["uom_id"] = json!(purchase.uom_id);
        }
        values
    }

    fn public(&self) -> Value {
        json!({"supplier":self.supplier,"reference":self.input.reference,"date":self.input.date,
            "description":self.input.description,"amountMinor":self.input.amount_minor,
            "glCode":self.gl_code,"glName":self.gl_name,
            "purchase":self.purchase.as_ref().map(|p|json!({"number":p.number,"received":p.received,"invoiced":p.invoiced,"url":p.url}))})
    }
}

pub async fn prepare(
    app: &App,
    tx: &mut Transaction<'_, Postgres>,
    ws: &Workspace,
    run_index: usize,
    account: Uuid,
    connection: &Connection,
    args: &Value,
) -> Result<String> {
    let run = &ws.runs[run_index];
    work::allow(run.kind == "Chat" && !run.shared)?;
    let input = clean(args)?;
    let session = connection.session(app, &ws.id).await?;
    let draft = Draft::resolve(app, &ws.id, connection, &session, input).await?;
    let changed = sqlx::query("INSERT INTO odoo_bill_actions(workspace,run_id,requested_by,revision,proposal) VALUES($1,$2,$3,$4,$5) ON CONFLICT(workspace,run_id) DO NOTHING")
        .bind(&ws.id).bind(&run.id).bind(account).bind(connection.revision).bind(DbJson(&draft))
        .execute(&mut **tx).await?.rows_affected();
    if changed == 0 {
        return Err(Error::conflict(
            "Review the existing draft bill card in this chat.",
        ));
    }
    Ok(json!({"draft":draft.public(),"instructions":"Ask the requester to review the bill card and confirm saving the draft in iBAS."}).to_string())
}

pub fn router() -> Router<App> {
    Router::new()
        .route("/workspaces/{workspace}/odoo-bills/{run_id}", get(details))
        .route(
            "/workspaces/{workspace}/odoo-bills/{run_id}/confirm",
            post(confirm),
        )
}

async fn row(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    run: &str,
    account: Uuid,
) -> Result<Stored> {
    sqlx::query_as("SELECT revision,proposal,receipt,status,confirmed_at FROM odoo_bill_actions WHERE workspace=$1 AND run_id=$2 AND requested_by=$3 FOR UPDATE")
        .bind(workspace).bind(run).bind(account).fetch_optional(&mut **tx).await?.ok_or_else(Error::missing)
}

fn payload(row: &Stored) -> Value {
    let status = if row.status == "processing"
        && row
            .confirmed_at
            .is_some_and(|at| chrono::Utc::now() - at > chrono::Duration::minutes(3))
    {
        "incomplete"
    } else {
        &row.status
    };
    json!({"status":status,"draft":row.proposal.0.public(),"receipt":row.receipt})
}

async fn details(
    State(app): State<App>,
    Path((workspace, run)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let account = actions::session_account(&app, &workspace, &headers).await?;
    let mut tx = app.pool.begin().await?;
    actions::check_actor(&mut tx, &workspace, &run, account, None).await?;
    let row = row(&mut tx, &workspace, &run, account).await?;
    tx.commit().await?;
    Ok(Json(payload(&row)))
}

async fn confirm(
    State(app): State<App>,
    Path((workspace, run)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    auth::same_origin(&app, &headers)?;
    let account = actions::session_account(&app, &workspace, &headers).await?;
    let _slot = app
        .source_slots
        .try_acquire()
        .map_err(|_| Error::unavailable("The iBAS connection is busy."))?;
    let mut tx = app.pool.begin().await?;
    actions::check_actor(&mut tx, &workspace, &run, account, Some(TOOL)).await?;
    let mut stored = row(&mut tx, &workspace, &run, account).await?;
    if stored.status != "pending" {
        return Ok(Json(payload(&stored)));
    }
    if !connection(&mut tx, &workspace)
        .await?
        .is_some_and(|row| row.revision == stored.revision)
    {
        return Err(Error::conflict(
            "The iBAS connection changed. Prepare the vendor bill again.",
        ));
    }
    sqlx::query("UPDATE odoo_bill_actions SET status='processing',confirmed_at=now() WHERE workspace=$1 AND run_id=$2")
        .bind(&workspace).bind(&run).execute(&mut *tx).await?;
    tx.commit().await?;
    let outcome = save(&app, &workspace, &stored).await;
    stored.receipt = outcome.ok().map(DbJson);
    stored.status = if stored.receipt.is_some() {
        "completed"
    } else {
        "incomplete"
    }
    .into();
    sqlx::query(
        "UPDATE odoo_bill_actions SET status=$3,receipt=$4 WHERE workspace=$1 AND run_id=$2",
    )
    .bind(workspace)
    .bind(run)
    .bind(&stored.status)
    .bind(&stored.receipt)
    .execute(&app.pool)
    .await?;
    Ok(Json(payload(&stored)))
}

async fn save(app: &App, workspace: &str, stored: &Stored) -> Result<Receipt> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT id FROM workspaces WHERE id=$1 FOR KEY SHARE")
        .bind(workspace)
        .fetch_one(&mut *tx)
        .await?;
    let connection = connection(&mut tx, workspace)
        .await?
        .filter(|row| row.revision == stored.revision)
        .ok_or_else(|| Error::conflict("The iBAS connection changed."))?;
    let session = connection.session(app, workspace).await?;
    let company = connection.company_id;
    if session.company().await? != company {
        return Err(Error::conflict(
            "The iBAS integration user's company changed.",
        ));
    }
    let approved = &stored.proposal.0;
    if let Some(purchase) = &approved.purchase {
        let lock = format!(
            "odoo.purchase.bill:{}:{company}:{}",
            connection.origin, purchase.order_id
        );
        let obtained: bool =
            sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(lock)
                .fetch_one(&mut *tx)
                .await?;
        if !obtained {
            return Err(Error::conflict(
                "A draft for this iBAS purchase order is already being saved.",
            ));
        }
    }
    let input = serde_json::to_value(&approved.input)?;
    let draft = Draft::resolve(app, workspace, &connection, &session, parse(&input)?).await?;
    if draft.public() != approved.public() || draft.values(company) != approved.values(company) {
        return Err(Error::conflict(
            "Configuration changed. Prepare the vendor bill again.",
        ));
    }
    let ctx = context(company);
    let invoices = session
        .execute(
            "account.invoice",
            "search",
            json!([[
                ["company_id", "=", company],
                ["type", "=", "in_invoice"],
                ["partner_id", "=", draft.input.supplier_id],
                ["reference", "=", draft.input.reference]
            ]]),
            json!({"limit":1,"context":ctx}),
        )
        .await?;
    if !invoices.as_array().is_some_and(Vec::is_empty) {
        return Err(Error::conflict(
            "Check the existing iBAS invoice reference before saving again.",
        ));
    }
    let fingerprint = Sha256::digest(serde_json::to_vec(&json!([
        company,
        draft.input.supplier_id,
        draft.input.reference
    ]))?);
    let created = sqlx::query("INSERT INTO odoo_bill_dispatches(workspace,revision,fingerprint) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
        .bind(workspace).bind(connection.revision).bind(fingerprint.as_slice()).execute(&app.pool).await?.rows_affected();
    if created == 0 {
        return Err(Error::conflict(
            "Check the previous iBAS write for this reference.",
        ));
    }
    let outcome = session
        .execute(
            "account.invoice",
            "create",
            json!([draft.values(company)]),
            json!({"context":ctx}),
        )
        .await;
    if matches!(outcome, Err(RpcFailure::Rejected)) {
        sqlx::query("DELETE FROM odoo_bill_dispatches WHERE workspace=$1 AND revision=$2 AND fingerprint=$3 AND record_id IS NULL")
            .bind(workspace).bind(connection.revision).bind(fingerprint.as_slice()).execute(&app.pool).await?;
    }
    let record_id = id(&outcome?)?;
    sqlx::query("UPDATE odoo_bill_dispatches SET record_id=$4 WHERE workspace=$1 AND revision=$2 AND fingerprint=$3")
        .bind(workspace).bind(connection.revision).bind(fingerprint.as_slice()).bind(record_id).execute(&app.pool).await?;
    let records = session.execute("account.invoice", "read", json!([[record_id]]), json!({"fields":["type","state","move_id","amount_total","invoice_line_ids"],"context":ctx})).await?;
    let bill = single(&records)?;
    let mut fields = vec!["account_id"];
    if draft.purchase.is_some() {
        fields.push("purchase_line_id");
    }
    let lines = session
        .execute(
            "account.invoice.line",
            "read",
            json!([bill["invoice_line_ids"]]),
            json!({"fields":fields,"context":ctx}),
        )
        .await?;
    let line = single(&lines)?;
    if bill["state"] != "draft"
        || bill["type"] != "in_invoice"
        || bill["move_id"] != false
        || bill["amount_total"]
            .as_f64()
            .is_none_or(|amount| (amount * 100.0).round() != f64::from(draft.input.amount_minor))
        || id(&line["account_id"][0])? != draft.gl_id
        || draft
            .purchase
            .as_ref()
            .is_some_and(|p| line["purchase_line_id"][0].as_i64() != Some(p.line_id))
    {
        return Err(unavailable());
    }
    tx.commit().await?;
    Ok(Receipt {
        record_id,
        url: connection.record_url("account.invoice", record_id),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn purchase_reference_and_odoo_line_are_present_only_on_a_matched_draft() {
        let args = json!({"supplier_id":1599,"reference":"AGT-PO-DEMO-001","date":"2026-05-05",
            "description":"POWER WINDOW MOTOR","amount_minor":375000,"rule":"company_vehicle_maintenance"});
        let mut draft = Draft {
            input: clean(&args).unwrap(),
            supplier: "Sample vendor".into(),
            journal_id: 2,
            payable_id: 646,
            currency_id: 37,
            gl_id: 492,
            gl_code: "602900".into(),
            gl_name: "Vehicle maintenance".into(),
            purchase: None,
        };
        let non_po = draft.values(1);
        assert!(non_po.get("origin").is_none());
        assert!(
            non_po["invoice_line_ids"][0][2]
                .get("purchase_line_id")
                .is_none()
        );
        assert_eq!(non_po["state"], "draft");
        draft.purchase = Some(PurchaseMatch {
            order_id: 7276,
            line_id: 121795,
            product_id: 34255,
            uom_id: 1,
            number: "PO/2026/0411".into(),
            received: 2.0,
            invoiced: 0.0,
            url: String::new(),
        });
        let matched = draft.values(1);
        let line = &matched["invoice_line_ids"][0][2];
        assert_eq!(matched["origin"], "PO/2026/0411");
        assert_eq!(line["purchase_line_id"], 121795);
        assert_eq!(line["quantity"], 1);
        assert_eq!(line["price_unit"].as_f64(), Some(3750.0));
    }
}

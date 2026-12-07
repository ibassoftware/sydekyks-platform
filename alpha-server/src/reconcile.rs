use crate::{
    db,
    error::{Error, Result},
    model::Charge,
    work,
};
use serde::Deserialize;
use sqlx::PgPool;

#[derive(Deserialize)]
pub struct Receipt {
    workspace: String,
    run_id: String,
    outcome: String,
    llm_units: i64,
    tool_units: i64,
    evidence: String,
}

pub async fn apply(pool: &PgPool, receipt: Receipt) -> Result<()> {
    let evidence = work::limited(&receipt.evidence, 2_000, false)?;
    if !matches!(receipt.outcome.as_str(), "charged" | "undispatched")
        || !(0..=100_000_000).contains(&receipt.llm_units)
        || !(0..=100_000_000).contains(&receipt.tool_units)
        || receipt.outcome == "undispatched" && (receipt.llm_units != 0 || receipt.tool_units != 0)
    {
        return Err(Error::bad(
            "Use a verified outcome and integer Credit subunits.",
        ));
    }
    let mut tx = pool.begin().await?;
    let (mut workspace, _) = db::load(&mut tx, &receipt.workspace, true).await?;
    let existing: Option<(i64, i64, String, String)> = sqlx::query_as(
        "SELECT llm_units,tool_units,evidence,outcome FROM operator_reconciliation WHERE workspace=$1 AND run_id=$2",
    )
    .bind(&receipt.workspace).bind(&receipt.run_id).fetch_optional(&mut *tx).await?;
    if let Some(existing) = existing {
        return if existing
            == (
                receipt.llm_units,
                receipt.tool_units,
                evidence,
                receipt.outcome,
            ) {
            Ok(())
        } else {
            Err(Error::conflict(
                "A different reconciliation was already applied to this run.",
            ))
        };
    }
    let run = workspace
        .runs
        .iter_mut()
        .find(|run| run.id == receipt.run_id && run.status == "Uncertain")
        .ok_or_else(Error::missing)?;
    let approved = if receipt.outcome == "charged" {
        Charge::new(
            run.charge.llm + receipt.llm_units,
            run.charge.tools + receipt.tool_units,
        )
    } else {
        run.charge.clone()
    };
    if approved.total() > run.charge.total() + run.hold {
        return Err(Error::conflict(
            "Verified spend exceeds this reservation. Review the period before applying an adjustment.",
        ));
    }
    sqlx::query("INSERT INTO operator_reconciliation(workspace,run_id,llm_units,tool_units,evidence,outcome) VALUES ($1,$2,$3,$4,$5,$6)")
        .bind(&receipt.workspace).bind(&receipt.run_id).bind(receipt.llm_units).bind(receipt.tool_units)
        .bind(evidence).bind(&receipt.outcome).execute(&mut *tx).await?;
    run.charge = approved;
    run.hold = 0;
    run.status = if receipt.outcome == "charged" {
        "Completed"
    } else {
        "Cancelled"
    }
    .into();
    run.note = "The operator resolved this run from verified evidence. The unused reservation was released.".into();
    db::journal(&mut tx, &workspace.id, run).await?;
    db::save(&mut tx, &workspace).await?;
    tx.commit().await?;
    Ok(())
}

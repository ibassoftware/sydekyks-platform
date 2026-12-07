# Hosted deployment

The Rust app serves the built React frontend. The hosted installation lives in `/opt/sydekyks-mvp`. Docker Compose uses a dedicated PostgreSQL volume and exposes the app to the host proxy on loopback port 4182. The public origin is `https://app.sydekyks.com`. This mode skips rehearsal accounts and rejects test provider settings.

Use the deployment Dockerfile with the two crates' source and lockfile, SQL migrations, included JSON resources and the built frontend in `frontend/`. Supply private settings at runtime. The host's root-only `production.env` selects the app image and supplies the database password. `settings/providers.json`, `settings/local.json` and the approved tariff are mounted read-only and readable by container UID 10001. Back up the encryption keys with the database.

## Browser onboarding

On an empty hosted installation, configure the designated administrator with `SYDEKYKS_FOUNDER_EMAIL` in the root-owned production env. Mount `settings/smtp.json` at the private SMTP path configured in Compose. Its fields are `host`, `port`, `security` (starttls or ssl), `username`, `password` and `from`. The app uses authenticated TLS. Keep this file readable only by the app UID, and include it in the encrypted settings backup.

Open `/setup` or select **Create the first administrator account** on the sign-in page. The designated recipient verifies their email, chooses a password and names their personal workspace. The first claim closes setup. The personal workspace starts with zero funded Credits and supports the ordinary agent builder and chat.

Under **Platform admin**, use **Add tenant** to name a workspace, assign its owner and plan, and approve any opening Credits. Share the private activation link with the named owner. If the owner already has an active account, their existing sign-in opens the assigned workspace. **Add Credits** records a manual grant and reason for a selected workspace. **Owner invitation** retrieves an outstanding link or renews an expired one. Links last seven days and are consumed when the owner sets their password. Customer owners have access to their assigned workspaces. Platform administration grants no automatic membership in client workspaces.

## Backups and recovery

The `sydekyks-mvp-backup.timer` runs the encrypted database and settings backup daily. Keep the matching age identity offline. To restore, decrypt a backup into a private directory, check its SHA256SUMS, and use pg_restore against a new isolated PostgreSQL database before considering a production restore. Keep the legacy volume archive and its encryption identity separate. Do not mount legacy volumes into this app.

## Icypeas

In **Platform admin**, select **Connect Icypeas** beside the client workspace. Enter the key for that workspace and the contracted USD cost per 1,000 Icypeas credits. For a USD plan, divide the plan price by the included credits and multiply by 1,000. Saving a new key verifies it with a free company count. **Manage Icypeas** lets an administrator change the rate, replace the key or disconnect the workspace.

The workspace owner selects Icypeas operations in the agent’s **Tools & triggers**, chooses **Grant selected read tools**, and publishes. Each operation reserves its maximum charge against the run limits. The receipt uses the observed billable quantity, the supplier rate at dispatch and a 3× multiplier. One workspace Credit represents $0.30 at retail, and the ledger rounds the combined run once to 0.01 Credit. For example, at $19 per 1,000 supplier credits, one successful email lookup uses 0.190 workspace Credits before run rounding. Free counts have zero Icypeas fees. Unconfirmed dispatches retain their reservation for operator reconciliation.

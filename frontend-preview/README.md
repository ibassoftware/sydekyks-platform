# Sydekyks alpha frontend

The approved React and TypeScript workspace is served by the Rust alpha at **http://127.0.0.1:4181/**. The earlier preview address on port 4179 shows a link to the alpha when the Vite preview is running.

Start the complete application from its sibling `alpha-server` directory with `python3 run-alpha.py`. For a previously built workspace, use `python3 run-alpha.py --no-build`. The server stores data and sessions in a dedicated loopback PostgreSQL container. Restarting the app preserves the database and existing accounts.

Sign in with an account in the workspace’s ignored `output/private/platform-alpha/accounts.json`. The file belongs to the local operator. The alpha starts with independent Northstar Studio and Harbor Support workspaces and server-enforced roles. Earlier browser-only fixtures are separate from alpha state. The server accepts Sydekyks Managed AI and OpenAI BYOK.

Northstar Studio includes an Atlas draft and capture mailbox for reviewing an email, inspecting a citation, editing the exact draft, and recording a capture receipt. The runtime labels deterministic responses and capture delivery. PDF and text ingestion run on the server. Public HTTPS pages are imported as tenant-owned text snapshots.

See the [alpha server README](../alpha-server/README.md) for operations, access setup, routes, and integration scope.

## Remote analysis acceptance

After building the frontend, run `SYDEKYKS_LIVE_ANALYSIS_QA=1 node tests/live-analysis.browser.mjs` with Playwright and Chromium available. Set `PLAYWRIGHT_MODULE` to Playwright's module path or `CHROME_EXECUTABLE` to a Chromium installation when they are outside the default locations. The test targets the installed service on port 4181 and uses the dedicated, manually funded QA owner in `output/private/platform-alpha/live-qa-owner.json`.

This test makes live supplier calls. It uploads a synthetic workbook through chat, verifies the original download, calculates regional refund rates, and repeats the analysis after a page reload with cancelled rows excluded. It checks the downloaded CSV values and the Activity and Credit receipts. Screenshots and receipts are stored in the private QA directory.

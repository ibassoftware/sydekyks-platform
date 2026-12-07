import assert from 'node:assert/strict'
import { mkdir, readFile } from 'node:fs/promises'
import { randomUUID } from 'node:crypto'
import { fileURLToPath } from 'node:url'

if (process.env.SYDEKYKS_LIVE_ANALYSIS_QA !== '1') throw Error('Enable live synthetic QA explicitly.')
const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || 'playwright')
const base = 'http://127.0.0.1:4181'
const root = fileURLToPath(new URL('../../../../output/private/platform-alpha/', import.meta.url))
const evidence = root + 'qa-chat-review/'
process.umask(0o077)
await mkdir(evidence, { recursive: true, mode: 0o700 })
const owner = JSON.parse(await readFile(root + 'generic-analysis-qa-owner.json'))
const member = JSON.parse(await readFile(root + 'generic-analysis-qa-member.json'))
const workspace = 'generic-analysis-qa'
assert.equal(owner.workspace, workspace)
assert.equal(member.workspace, workspace)
assert.ok(member.email.endsWith('@generic-analysis-qa.example'))
const api = '/api/workspaces/' + workspace
const browser = await chromium.launch({ headless: true, ...(process.env.CHROME_EXECUTABLE ? { executablePath: process.env.CHROME_EXECUTABLE } : {}) })
try {
  const admin = await browser.newContext()
  const author = await browser.newContext({ viewport: { width: 1280, height: 850 } })
  const request = async (context, path, data) => {
    const response = data === undefined ? await context.request.get(base + path) : await context.request.post(base + path, { data })
    assert.ok(response.ok(), path + ' HTTP ' + response.status())
    return response.json()
  }
  await request(admin, '/api/auth/login', { email: owner.owner_email, password: owner.owner_password })
  await request(author, '/api/auth/login', { email: member.email, password: member.password })
  const ws = await request(admin, api)
  const person = ws.tenant.people.find(p => p.email === member.email)
  const name = 'Chat review QA'
  let agent = ws.tenant.agentList.find(a => a.draft.name === name)
  if (!agent) {
    const created = await request(admin, api + '/commands', { op: 'create_agent', template: 'blank' })
    const { draft } = created.view.tenant.agentList.find(a => a.id === created.result)
    const config = { ...draft, name, job: 'Draft customer support replies.', instructions: 'Help the user with support correspondence.',
      perRun: 100, monthly: 2000, chatIds: [ws.person.id, person.id], reviewerIds: [ws.person.id] }
    const publish = await request(admin, api + '/commands', { op: 'save_agent', agentId: created.result, config, publish: true })
    agent = publish.view.tenant.agentList.find(a => a.id === created.result)
  }
  assert.deepEqual(agent.draft.reviewerIds, [ws.person.id])
  const page = await author.newPage()
  const reviewer = await admin.newPage()
  const errors = []
  for (const tab of [page, reviewer]) tab.on('pageerror', e => errors.push(e.message))
  const chat = base + '/#/' + workspace + '/chat/' + agent.id
  await page.goto(chat)
  const send = async (text, tab = page) => {
    const composer = tab.locator('form.composer')
    await composer.getByRole('textbox').fill(text)
    const response = tab.waitForResponse(r => r.url() === base + api + '/runs' && r.request().method() === 'POST', { timeout: 180000 })
    await composer.getByRole('button', { name: 'Send', exact: true }).click()
    const result = await response
    assert.equal(result.status(), 200)
    return (await result.json()).result.run
  }
  let issue, drafted, queued
  if (process.env.SYDEKYKS_REVIEW_QA_REUSE_PENDING === '1') {
    const { tenant } = await request(author, api)
    const turns = tenant.chats[agent.id + '/' + person.id].filter(message => message.author === 'agent')
    const runs = new Map(tenant.runs.map(run => [run.id, run]))
    const index = turns.findLastIndex(message => {
      const run = runs.get(message.runId)
      return run?.status === 'Needs review' && run.analysisSteps.some(step => step.tool === 'Request review')
    })
    assert.ok(index > 0, 'A pending native review from a previous test is required')
    queued = runs.get(turns[index].runId)
    drafted = runs.get(turns[index - 1].runId)
    issue = drafted.note.match(/E42-[0-9a-f]{6}/)?.[0]
    assert.ok(issue)
  } else {
    issue = 'E42-' + randomUUID().slice(0, 6)
    drafted = await send('Alex reports export error ' + issue + ' in Chrome on Windows. Draft a two-sentence reply acknowledging the report and asking whether every export fails. Include the error code. Return just the reply, starting with “Hi Alex,” and signing off with “Best, Atlas”.')
    queued = await send('Put the reply you just drafted for Alex in my review queue, exactly as written.')
  }
  assert.equal(drafted.status, 'Completed', drafted.note)
  assert.ok(!drafted.approvalId)
  assert.equal(queued.status, 'Needs review', queued.note)
  assert.ok(queued.analysisSteps.some(step => step.tool === 'Request review' && step.status === 'Completed'))
  const submitted = (await request(author, api)).tenant.approvals.find(item => item.id === queued.approvalId)
  assert.equal(submitted.canReview, false)
  const draftBody = drafted.note.match(/Hi Alex,[\s\S]*?Best,\s*Atlas/)?.[0]
  assert.ok(draftBody?.includes(issue), 'The original reply contains the test case and signature')
  assert.ok(submitted.body === drafted.note || submitted.body === draftBody,
    'The proposal must exactly match the previous assistant response or its addressed and signed reply')
  const card = page.getByRole('group', { name: 'Review request', exact: true }).filter({ hasText: submitted.subject }).last()
  await card.getByText('Needs review', { exact: true }).waitFor()
  assert.equal(await card.getByRole('button', { name: 'Approve', exact: true }).count(), 0)
  for (const [device, width, height] of [['desktop', 1280, 850], ['mobile', 390, 844]]) {
    await page.setViewportSize({ width, height })
    await card.scrollIntoViewIfNeeded()
    const box = await card.boundingBox()
    assert.ok(box && box.x >= 0 && box.x + box.width <= width + 1)
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false)
    await page.screenshot({ path: evidence + 'chat-' + device + '.png' })
  }
  await card.getByRole('button', { name: 'Open approval' }).click()
  await page.waitForURL('**/approvals/' + submitted.id)
  const detailBody = page.locator('.mail-message')
  await detailBody.waitFor()
  assert.equal(await detailBody.textContent(), submitted.body)
  assert.equal(await page.getByRole('button', { name: 'Approve', exact: true }).count(), 0)
  await page.goto(chat)
  await card.getByText('Needs review', { exact: true }).waitFor()
  await reviewer.goto(base + '/#/' + workspace + '/home')
  await reviewer.getByRole('heading', { name: 'Needs your review' }).waitFor()
  await reviewer.locator('.review-preview-row').filter({ hasText: submitted.subject }).first().click()
  await reviewer.waitForURL('**/approvals/' + submitted.id)
  await reviewer.getByRole('button', { name: 'Approve', exact: true }).click()
  await reviewer.getByRole('dialog').getByRole('button', { name: 'Confirm approval' }).click()
  await reviewer.locator('.review-outcome').getByText('Approved', { exact: true }).waitFor()
  await card.getByText('Approved', { exact: true }).waitFor({ timeout: 40000 })
  await page.reload()
  await card.getByText('Approved', { exact: true }).waitFor()
  const final = await request(author, api)
  assert.equal(final.tenant.approvals.find(item => item.id === submitted.id).receipt, null)
  const originalMessage = final.tenant.chats[agent.id + '/' + person.id].find(item => item.runId === drafted.id && item.author === 'agent')
  const manualResponse = page.waitForResponse(r => r.url() === base + api + '/commands' && r.request().postDataJSON()?.messageId === originalMessage.id)
  await page.getByRole('button', { name: 'Request review', exact: true }).last().click()
  const manual = await (await manualResponse).json()
  assert.equal(manual.view.tenant.approvals.find(item => item.id === manual.result).body, originalMessage.text)
  await page.getByRole('group', { name: 'Review request' }).filter({ hasText: 'Needs review' }).last().getByRole('button', { name: 'Open approval' }).waitFor()
  await request(admin, api + '/commands', { op: 'review_approval', approvalId: manual.result, revision: 1, approve: false })
  await page.getByRole('group', { name: 'Review request' }).filter({ hasText: 'Declined' }).last().waitFor({ timeout: 40000 })
  await reviewer.goto(chat)
  const topic = 'Support draft ' + randomUUID().slice(0, 8)
  const proposalRun = await send('Submit this exact proposal for human review, using "' + topic + '" as the title and "We received your report." as the body.', reviewer)
  assert.equal(proposalRun.status, 'Needs review', proposalRun.note)
  const beforeApproval = await request(admin, api)
  const proposal = beforeApproval.tenant.approvals.find(a => a.id === proposalRun.approvalId)
  assert.equal(proposal.canReview, true)
  const inline = reviewer.getByRole('group', { name: 'Review request' }).filter({ hasText: proposal.subject }).last()
  const approve = inline.getByRole('button', { name: 'Approve', exact: true })
  await approve.waitFor()
  for (const [device, width, height] of [['desktop', 1280, 850], ['mobile', 390, 844]]) {
    await reviewer.setViewportSize({ width, height })
    await approve.scrollIntoViewIfNeeded()
    const box = await approve.boundingBox()
    assert.ok(box && box.x >= 0 && box.x + box.width <= width)
    await reviewer.screenshot({ path: evidence + 'inline-approve-' + device + '.png' })
  }
  const dialog = reviewer.getByRole('dialog', { name: 'Approve this proposal?' })
  await approve.click()
  await dialog.getByRole('button', { name: 'Back to draft' }).click()
  assert.equal((await request(admin, api)).tenant.approvals.find(a => a.id === proposal.id).status, 'Pending')
  await approve.click()
  const marker = 'QA-' + randomUUID().slice(0, 8)
  const amended = 'Approved reference ' + marker
  await request(admin, api + '/commands', { op: 'edit_approval', approvalId: proposal.id,
    revision: proposal.revision, subject: proposal.subject, body: amended })
  const confirm = dialog.getByRole('button', { name: 'Confirm approval' })
  if (await confirm.isEnabled()) await confirm.click()
  await dialog.getByText(/The draft changed/).waitFor()
  assert.equal((await request(admin, api)).tenant.approvals.find(a => a.id === proposal.id).status, 'Pending')
  await dialog.getByRole('button', { name: 'Back to draft' }).click()
  await approve.click()
  await dialog.getByText(amended, { exact: true }).waitFor()
  await confirm.click()
  await inline.getByText('Approved', { exact: true }).waitFor()
  assert.equal(reviewer.url(), chat)
  assert.equal(await approve.count(), 0)
  const approved = await request(admin, api)
  assert.equal(approved.tenant.runs.length, beforeApproval.tenant.runs.length)
  assert.deepEqual(approved.tenant.runs.find(r => r.id === proposalRun.id).charge, proposalRun.charge)
  await reviewer.reload()
  await inline.getByText('Approved', { exact: true }).waitFor()
  const followUp = await send('For the proposal titled "' + proposal.subject + '", what decision was recorded and what is the exact QA reference in its reviewed text? Give both in one sentence.', reviewer)
  assert.equal(followUp.status, 'Completed', followUp.note)
  assert.match(followUp.note, /approved/i)
  assert.ok(followUp.note.includes(marker), 'Agent reads the edited and approved revision on its next turn')
  assert.deepEqual(errors, [])
  console.log('PASS native review, requester permissions, inbox and inline approval, mobile and desktop, stale revision, edited decision read by the live agent, persisted status, unchanged approval charges.')
} finally {
  await browser.close()
}

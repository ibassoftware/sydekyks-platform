import assert from 'node:assert/strict'
import { createHmac, randomUUID } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import test from 'node:test'
import { pathToFileURL } from 'node:url'
import { resolve, sep } from 'node:path'

const origin = process.env.SYDEKYKS_ALPHA_URL ?? 'http://127.0.0.1:4181'
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/, 'Acceptance targets a local alpha')
const folder = process.env.SYDEKYKS_QA_PRIVATE_DIR
  ? pathToFileURL(resolve(process.env.SYDEKYKS_QA_PRIVATE_DIR) + sep)
  : new URL('../../../../output/private/platform-alpha/', import.meta.url)
const read = name => readFile(new URL(name, folder), 'utf8').then(JSON.parse)
const { accounts } = await read('accounts.json')
const path = tenant => '/workspaces/' + tenant
const sequence = randomUUID().slice(0, 8)
const note = 'Acceptance ' + sequence

async function request(url, { cookie, body, raw, header = {}, status = 200 } = {}) {
  const form = body instanceof FormData
  const response = await fetch(origin + '/api' + url, {
    method: body === undefined && raw === undefined ? 'GET' : 'POST',
    headers: {
      ...(cookie ? { Cookie: cookie } : {}),
      ...(body !== undefined && !form || raw !== undefined ? { 'Content-Type': 'application/json' } : {}),
      ...header,
    },
    body: raw ?? (form ? body : body === undefined ? undefined : JSON.stringify(body)),
  })
  const expected = Array.isArray(status) ? status : [status]
  assert.ok(expected.includes(response.status), url + ' returned HTTP ' + response.status + ', expected ' + expected.join(' or '))
  return { value: await response.json().catch(() => null), cookie: response.headers.get('set-cookie')?.split(';')[0] }
}

async function actor(person) {
  const { email, password } = accounts.find(account => account.person === person)
  const { cookie } = await request('/auth/login', { body: { email, password } })
  assert.ok(cookie, 'Session cookie issued')
  return {
    get: (url, status = 200) => request(url, { cookie, status }).then(item => item.value),
    post: (url, body, status = 200) => request(url, { cookie, body, status }).then(item => item.value),
    cookie,
  }
}

function command(session, tenant, body, status = 200) {
  return session.post(path(tenant) + '/commands', body, status)
}

const sum = line => line.llm + line.tools + line.execution
const creditInvariant = ({ tenant, creditSummary }) =>
  assert.equal(tenant.funded, creditSummary.available + creditSummary.used + creditSummary.committed)

test('only an explicit owner publication grants app reads, and rollback cannot restore removed grants', {
  skip: process.env.SYDEKYKS_ISOLATED_ACCEPTANCE !== '1',
}, async () => {
  const owner = await actor('camille')
  const builder = await actor('dina')
  const otherOwner = await actor('jules')
  const workspace = 'northstar'
  const created = await command(builder, workspace, { op: 'create_agent', template: 'blank' })
  const agentId = created.result
  const agentFrom = reply => reply.view.tenant.agentList.find(agent => agent.id === agentId)
  const selection = { toolkit: 'hackernews', kind: 'tools', slug: 'HACKERNEWS_GET_MAX_ITEM_ID', name: 'Get Max Item ID' }
  const config = { ...agentFrom(created).draft, name: 'Read access QA', job: 'Read public stories.',
    instructions: 'Use the requested source.', catalogSelections: [selection] }
  const publish = { op: 'save_agent', agentId, config, publish: true }
  const grant = { ...publish, authorizeAppReads: true }
  await command(otherOwner, workspace, grant, 404)
  await command(builder, workspace, grant, 403)
  await command(owner, workspace, { ...grant, publish: false }, 403)
  assert.deepEqual(agentFrom(await command(builder, workspace, publish)).liveAppReads ?? [], [])
  const granted = agentFrom(await command(owner, workspace, grant))
  const expected = ['hackernews/HACKERNEWS_GET_MAX_ITEM_ID']
  assert.deepEqual(granted.liveAppReads, expected)
  const expanded = { ...config, catalogSelections: [selection, { ...selection, slug: 'HACKERNEWS_GET_ITEM', name: 'Get item' }] }
  assert.deepEqual(agentFrom(await command(builder, workspace, { ...publish, config: expanded })).liveAppReads, expected)
  const cleared = { ...config, catalogSelections: [] }
  assert.deepEqual(agentFrom(await command(owner, workspace, { ...publish, config: cleared })).liveAppReads ?? [], [])
  const rolledBack = agentFrom(await command(owner, workspace, { op: 'rollback', agentId, version: granted.currentVersion }))
  assert.deepEqual(rolledBack.liveAppReads ?? [], [])
})

test('a private chat reply becomes one reviewable proposal, visible to its author and assigned reviewers', {
  skip: process.env.SYDEKYKS_ISOLATED_ACCEPTANCE !== '1',
}, async () => {
  const owner = await actor('camille')
  const author = await actor('leo')
  const other = await actor('dina')
  const workspace = 'northstar'
  const created = await command(owner, workspace, { op: 'create_agent', template: 'blank' })
  const agentId = created.result
  const { draft } = created.view.tenant.agentList.find(agent => agent.id === agentId)
  const config = { ...draft, art: 'marlin', name: 'Review QA', job: 'Draft support replies.', instructions: 'Help with the requested task.',
    chatIds: ['leo', 'camille'], reviewerIds: ['camille'], sourceIds: [] }
  await command(owner, workspace, { op: 'save_agent', agentId, config: { ...config, art: 'unlisted' }, publish: true }, 400)
  await command(owner, workspace, { op: 'save_agent', agentId, config, publish: true })
  const publishedAgent = (await owner.get(path(workspace))).tenant.agentList.find(item => item.id === agentId)
  assert.equal(publishedAgent.versions.at(-1).config.art, 'marlin')
  const chat = await author.post(path(workspace) + '/runs', {
    agentId, kind: 'Chat', requestId: randomUUID(), text: 'Draft a reply to Alex about export error E42.',
  })
  const run = chat.result.run
  assert.equal(run.status, 'Completed')
  assert.ok(!run.approvalId)
  const thread = agentId + '/leo'
  const message = chat.view.tenant.chats[thread].find(item => item.runId === run.id && item.author === 'agent')
  const submit = { op: 'request_message_review', agentId, messageId: message.id }
  await command(owner, workspace, submit, 404)
  const [first, retry] = await Promise.all([command(author, workspace, submit), command(author, workspace, submit)])
  assert.equal(first.result, retry.result)
  const proposal = first.view.tenant.approvals.find(item => item.id === first.result)
  assert.equal(proposal.runId, run.id)
  assert.equal(proposal.kind, 'decision')
  assert.equal(proposal.subject, 'Review reply from Review QA')
  assert.equal(proposal.body, message.text)
  assert.equal(proposal.canReview, false)
  assert.equal(first.view.tenant.runs.find(item => item.id === run.id).status, 'Needs review')
  const review = { op: 'review_approval', approvalId: proposal.id, revision: proposal.revision, approve: true }
  await command(author, workspace, review, 404)
  assert.ok(!(await other.get(path(workspace))).tenant.approvals.some(item => item.id === proposal.id))
  const before = await owner.get(path(workspace))
  assert.equal(before.tenant.approvals.find(item => item.id === proposal.id).canReview, true)
  assert.ok(!before.tenant.chats[thread])
  assert.ok(!before.tenant.runs.some(item => item.id === run.id))
  await command(owner, workspace, { op: 'edit_approval', approvalId: proposal.id, revision: proposal.revision,
    subject: 'Confirm E42', body: 'Does E42 happen on every export?' })
  await command(owner, workspace, review, 409)
  const approved = await command(owner, workspace, { ...review, revision: proposal.revision + 1 })
  assert.equal(approved.view.creditSummary.used, before.creditSummary.used)
  assert.equal(approved.view.creditSummary.committed, before.creditSummary.committed)
  const after = (await author.get(path(workspace))).tenant
  const decisions = after.approvals.filter(item => item.runId === run.id)
  assert.equal(decisions.length, 1)
  assert.equal(decisions[0].status, 'Approved')
  assert.equal(decisions[0].receipt, null)
  assert.equal(decisions[0].body, 'Does E42 happen on every export?')
  const settled = after.runs.find(item => item.id === run.id)
  assert.equal(settled.status, 'Completed')
  assert.deepEqual(settled.charge, run.charge)
  assert.equal(settled.approvalId, proposal.id)
  assert.equal((await command(author, workspace, submit)).result, proposal.id)
  await command(owner, workspace, { op: 'save_agent', agentId, config: { ...config, reviewerIds: [] }, publish: true })
  const unassigned = await author.post(path(workspace) + '/runs', {
    agentId, kind: 'Chat', requestId: randomUUID(), text: 'Draft another reply for the support team.',
  })
  const unassignedMessage = unassigned.view.tenant.chats[thread].find(item => item.runId === unassigned.result.run.id && item.author === 'agent')
  const noReviewer = await command(author, workspace, { ...submit, messageId: unassignedMessage.id }, 409)
  assert.match(noReviewer.error, /assign an approver/i)
  assert.ok(!(await author.get(path(workspace))).tenant.approvals.some(item => item.runId === unassigned.result.run.id))
})

test('authenticated PostgreSQL alpha: scope, retired knowledge, versions, providers, events, receipts, and Credits', async () => {
  const status = await request('/ready')
  assert.equal(status.value.managedMode, 'test', 'Run deterministic acceptance on a test installation')
  await request(path('northstar'), { status: 401 })
  const owner = await actor('camille')
  const member = await actor('leo')
  const harbor = await actor('jules')
  const partner = await actor('ren')
  const builder = await actor('dina')
  const connections = workspace => path(workspace) + '/app-connections'
  for (const [session, canManage] of [[owner, true], [partner, true], [builder, false], [member, false]]) {
    assert.equal((await session.get(connections('northstar'))).canManage, canManage)
  }
  await owner.get(connections('harbor'), 404)
  await harbor.get(connections('northstar'), 404)
  for (const action of ['link', 'status', 'revoke']) {
    const operation = workspace => connections(workspace) + '/notion/' + action
    await owner.post(operation('harbor'), {}, 404)
    await harbor.post(operation('northstar'), {}, 404)
    await member.post(operation('northstar'), {}, 403)
    await builder.post(operation('northstar'), {}, 403)
    await request(operation('northstar'), { body: {}, status: 401 })
  }
  creditInvariant(await owner.get(path('northstar')))
  assert.deepEqual((await owner.get('/session')).workspaces.map(item => item.id), ['northstar'])
  await owner.get(path('harbor'), 404)
  await harbor.get(path('northstar'), 404)
  await request(path('northstar') + '/commands', {
    cookie: owner.cookie, body: { op: 'create_agent', template: 'blank' },
    header: { Origin: 'https://other-example.invalid' }, status: 403,
  })
  const memberState = await member.get(path('northstar'))
  assert.equal(memberState.creditSummary, null)
  assert.deepEqual(memberState.tenant.billingRequests, [])
  assert.ok(!memberState.tenant.agentList.some(agent => agent.id === 'north-flux'))
  assert.deepEqual(memberState.tenant.sources, [])
  await command(member, 'northstar', { op: 'create_agent', template: 'blank' }, 403)
  await command(partner, 'northstar', { op: 'billing_request', kind: 'Funding', units: 800 }, 403)

  const migrated = (await owner.get(path('northstar'))).tenant
  assert.deepEqual(migrated.sources, [])
  assert.ok(migrated.agentList.every(a => !a.draft.sourceIds.length && a.versions.every(v => !v.config.sourceIds.length)))
  const form = new FormData()
  form.set('file', new File(['archived'], 'test.txt'))
  await builder.post(path('northstar') + '/sources/file', form, 404)
  await owner.post(path('northstar') + '/sources/page', {url:'https://example.com'}, 404)
  await owner.post(path('northstar') + '/sources/north-playbook/refresh', {}, 404)
  for (const op of ['source_edit', 'source_remove']) {
    await command(owner, 'northstar', { op, sourceId: 'north-playbook', title: 'Archived' }, 422)
  }
  const created = await builder.post(path('northstar') + '/commands', { op: 'create_agent', template: 'blank' })
  const newAgent = created.view.tenant.agentList.find(agent => agent.id === created.result)
  const config = { ...newAgent.draft, name: note, job: 'Acceptance assistant', instructions: 'Answer the question.' }
  await command(builder, 'northstar', { op: 'save_agent', agentId: newAgent.id,
    config: { ...config, sourceIds: ['north-playbook'] }, publish: true }, 400)
  const published = await command(builder, 'northstar', { op: 'save_agent', agentId: newAgent.id, config, publish: true })
  assert.equal(published.view.tenant.agentList.find(agent => agent.id === newAgent.id).currentVersion, 1)
  const next = await command(builder, 'northstar', { op: 'save_agent', agentId: newAgent.id, config: { ...config, job: 'Acceptance second version' }, publish: true })
  assert.equal(next.view.tenant.agentList.find(agent => agent.id === newAgent.id).currentVersion, 2)
  await command(builder, 'northstar', { op: 'rollback', agentId: newAgent.id, version: 1 })
  await command(builder, 'northstar', { op: 'agent_state', agentId: newAgent.id, active: false })
  const runPath = path('northstar') + '/runs'
  const payload = { agentId: newAgent.id, requestId: randomUUID(), kind: 'Chat', text: 'How long is the discovery call?' }
  await builder.post(runPath, payload, 409)
  await command(builder, 'northstar', { op: 'agent_state', agentId: newAgent.id, active: true })
  const [first, second] = await Promise.all([builder.post(runPath, payload), builder.post(runPath, payload)])
  assert.equal(first.result.run.id, second.result.run.id)
  assert.equal([first, second].filter(item => item.result.duplicate).length, 1)
  const chat = (await builder.get(path('northstar'))).tenant.chats[newAgent.id + '/dina']
  assert.equal(chat.length, 2)
  assert.deepEqual(chat[1].citations, [])
  assert.deepEqual(first.result.run.citedSourceIds, [])
  assert.equal(first.result.run.transport, 'Deterministic test')
  assert.equal(sum(first.result.run.quote), 28)
  assert.equal(sum((first.result.duplicate ? second : first).result.run.charge), 22)
  await builder.post(runPath, { ...payload, text: 'A different task' }, 409)
  assert.ok(!(await owner.get(path('northstar'))).tenant.chats[newAgent.id + '/dina'])
  assert.ok(!(await owner.get(path('northstar'))).tenant.runs.some(run => run.id === first.result.run.id))
  const reopened = await builder.post(runPath, payload)
  assert.ok(reopened.result.duplicate)
  assert.equal(reopened.result.run.id, first.result.run.id)
  console.log('PASS retired library routes, isolated permissions, versioning, private chat and duplicate requests')

  const before = await owner.get(path('northstar'))
  const gmail = before.tenant.connections.find(item => item.app === 'Gmail')
  const atlas = before.tenant.agentList.find(item => item.id === 'north-atlas')
  const eventPath = '/events/northstar/' + gmail.id + '/' + atlas.id
  const timestamp = Math.floor(Date.now() / 1000)
  const body = JSON.stringify({ eventId: randomUUID(), text: note + ' asks about onboarding', recipient: sequence + '@capture.example' })
  const { event_key } = await read('local.json')
  const signature = createHmac('sha256', Buffer.from(event_key, 'hex'))
    .update('sydekyks-capture-v1\n' + timestamp + '\nnorthstar\n' + gmail.id + '\n' + atlas.id + '\n' + body).digest('hex')
  const headers = { 'x-sydekyks-timestamp': String(timestamp), 'x-sydekyks-signature': signature }
  await request(eventPath, { raw: body + ' ', header: headers, status: 401 })
  await request(eventPath.replace('northstar', 'harbor'), { raw: body, header: headers, status: 401 })
  const [inbound, repeated] = await Promise.all([
    request(eventPath, { raw: body, header: headers }),
    request(eventPath, { raw: body, header: headers }),
  ])
  assert.equal(inbound.value.runId, repeated.value.runId)
  assert.equal([inbound, repeated].filter(item => item.value.duplicate).length, 1)
  const queued = await owner.get(path('northstar'))
  creditInvariant(queued)
  const approval = queued.tenant.approvals.find(item => item.runId === inbound.value.runId)
  assert.equal(queued.tenant.runs.find(run => run.id === inbound.value.runId).hold, 10)
  await command(member, 'northstar', { op: 'edit_approval', approvalId: approval.id, revision: approval.revision, subject: note, body: 'Edited exact capture body' })
  await command(member, 'northstar', { op: 'review_approval', approvalId: approval.id, revision: approval.revision, approve: true }, 409)
  const review = { op: 'review_approval', approvalId: approval.id, revision: approval.revision + 1, approve: true }
  const [accept, ignored] = await Promise.allSettled([member.post(path('northstar') + '/commands', review), owner.post(path('northstar') + '/commands', review)])
  assert.equal([accept, ignored].filter(result => result.status === 'fulfilled').length, 1)
  const approved = await owner.get(path('northstar'))
  const capture = approved.tenant.approvals.find(item => item.id === approval.id)
  assert.ok(capture.receipt.startsWith('CAPTURE-'))
  assert.equal(capture.body, 'Edited exact capture body')
  assert.equal(approved.creditSummary.available, queued.creditSummary.available)
  assert.equal(approved.creditSummary.committed, queued.creditSummary.committed - 10)
  assert.equal(approved.creditSummary.used, queued.creditSummary.used + 10)
  creditInvariant(approved)
  const secondEvent = await owner.post(path('northstar') + '/agents/' + atlas.id + '/capture-event', {
    eventId: randomUUID(), text: note + ' should be declined', recipient: 'decline-' + sequence + '@capture.example',
  })
  const pending = secondEvent.view.tenant.approvals.find(item => item.runId === secondEvent.result.run.id)
  const declined = await command(member, 'northstar', { op: 'review_approval', approvalId: pending.id, revision: pending.revision, approve: false })
  const afterDecline = await owner.get(path('northstar'))
  assert.equal(declined.view.tenant.approvals.find(item => item.id === pending.id).receipt, null)
  assert.equal(afterDecline.creditSummary.available, secondEvent.view.creditSummary.available + 10)
  console.log('PASS signed tenant-bound capture, duplicate delivery, stale approval rejection, exactly one capture receipt, decline and hold settlement')

  const low = await harbor.get(path('harbor'))
  const qa = low.tenant.agentList.find(item => item.id === 'harbor-moxie')
  const task = { agentId: qa.id, kind: 'Chat', text: 'Review the account access call', requestId: randomUUID() }
  let state = await harbor.post(path('harbor') + '/runs', task)
  assert.equal(state.result.run.status, 'Blocked')
  assert.equal(sum(state.result.run.charge), 0)
  assert.match(state.result.message, /balance/i)
  const requested = await command(harbor, 'harbor', { op: 'billing_request', kind: 'Funding', units: 10_000 + Date.now() % 10_000 })
  assert.equal(requested.view.tenant.funded, low.tenant.funded)
  await command(partner, 'harbor', { op: 'openai_connect', mode: 'test' })
  await command(harbor, 'harbor', { op: 'save_agent', agentId: qa.id, config: { ...qa.draft, provider: 'openai' }, publish: true })
  state = await harbor.post(path('harbor') + '/runs', { ...task, requestId: randomUUID() })
  assert.deepEqual(state.result.run.charge, { llm: 0, tools: 0, execution: 1 })
  assert.equal(state.result.run.provider, 'openai')
  creditInvariant(state.view)
  await command(partner, 'harbor', { op: 'openai_state', action: 'invalidate_test' })
  state = await harbor.post(path('harbor') + '/runs', { ...task, requestId: randomUUID() })
  assert.match(state.result.message, /fallback is disabled/i)
  assert.equal(sum(state.result.run.charge), 0)
  // Restore Harbor’s provider and published version for its low-balance walkthrough.
  await command(harbor, 'harbor', { op: 'rollback', agentId: qa.id, version: qa.currentVersion })
  await command(partner, 'harbor', { op: 'openai_state', action: 'disconnect' })
  console.log('PASS insufficient balance, request-only funding, Partner BYOK, 0.01-Credit minimum and no fallback')
})

test('spending limits and pending drafts under changing workspace conditions', {
  skip: process.env.SYDEKYKS_ISOLATED_ACCEPTANCE !== '1',
}, async () => {
  assert.equal((await request('/ready')).value.managedMode, 'test')
  const owner = await actor('camille')
  const workspace = path('northstar')
  const apply = (op, fields, status = 200) => command(owner, 'northstar', { op, ...fields }, status)
  const state = () => owner.get(workspace)
  const start = await state()
  const mailbox = start.tenant.connections.find(link => link.app === 'Gmail')
  const created = await apply('create_agent', { template: 'sales' })
  const agentId = created.result
  const original = created.view.tenant.agentList.find(agent => agent.id === agentId).draft
  const config = { ...original, connectionId: mailbox.id, name: note + ' guardrails' }
  const publish = fields => apply('save_agent', { agentId, config: { ...config, ...fields }, publish: true })
  const chat = () => owner.post(workspace + '/runs', { agentId, requestId: randomUUID(), kind: 'Chat', text: 'How long is a discovery call?' })
  await publish({ perRun: 27, monthly: 48 })
  const oversized = (await chat()).result.run
  assert.match(oversized.note, /per-run/)
  assert.deepEqual([oversized.hold, sum(oversized.charge)], [0, 0])
  await publish({ perRun: 28, monthly: 48 })
  const competing = (await Promise.all(Array.from({ length: 4 }, chat))).map(r => r.result.run)
  assert.equal(competing.filter(r => r.status === 'Completed').length, 1)
  const overLimit = competing.filter(r => r.status === 'Blocked')
  assert.equal(overLimit.length, 3)
  assert.ok(overLimit.every(r => /monthly/.test(r.note) && r.hold === 0 && sum(r.charge) === 0))

  await publish({ dailyReplies: 1 })
  await apply('trigger', { agentId, enabled: true })
  const capture = (recipient = randomUUID() + '@qa.example', status = 200) => owner.post(workspace + '/agents/' + agentId + '/capture-event', {
    eventId: randomUUID(), text: 'Discovery call scheduling inquiry', recipient,
  }, status)
  const approvalFor = result => result.view.tenant.approvals.find(a => a.runId === result.result.run.id)
  const review = (approval, approve, status = 200) => apply('review_approval', { approvalId: approval.id, revision: approval.revision, approve }, status)
  const suppressed = (await capture('opted-out@sample.example')).result.run
  assert.equal(suppressed.status, 'Blocked')
  assert.deepEqual([suppressed.hold, sum(suppressed.charge)], [0, 0])

  const draft = await capture()
  const pending = approvalFor(draft)
  await apply('capture_state', { connectionId: mailbox.id, action: 'revoke' })
  await review(pending, true, 409)
  await capture(undefined, 404)
  await apply('capture_connect', { app: 'Gmail', account: 'other-inbox@qa.example' })
  await review(pending, true, 409)
  await apply('capture_connect', { app: 'Gmail', account: mailbox.account })
  await apply('agent_state', { agentId, active: false })
  await review(pending, true, 409)
  await apply('agent_state', { agentId, active: true })
  await apply('trigger', { agentId, enabled: true })
  const cancelled = await apply('cancel_run', { runId: draft.result.run.id })
  assert.equal(cancelled.view.tenant.approvals.find(a => a.id === pending.id).status, 'Cancelled')
  assert.equal(cancelled.view.tenant.runs.find(r => r.id === pending.runId).hold, 0)
  await review(pending, true, 409)

  const usedRecipient = randomUUID() + '@qa.example'
  const batch = await Promise.all([capture(usedRecipient), capture(usedRecipient), capture()])
  const [first, duplicateRecipient, overDaily] = batch.map(approvalFor)
  await review(first, true)
  await review(overDaily, true, 409)
  await publish({ dailyReplies: 10 })
  await review(duplicateRecipient, true, 409)
  await review(duplicateRecipient, false)
  await review(overDaily, false)
  const end = await state()
  const approvals = end.tenant.approvals.filter(a => a.agentId === agentId)
  assert.equal(approvals.filter(a => a.receipt).length, 1)
  assert.equal(approvals.filter(a => a.status === 'Pending').length, 0)
  assert.equal(end.creditSummary.committed, start.creditSummary.committed)
  creditInvariant(end)
})

test('team administration and normal simultaneous workspace reads', {
  skip: process.env.SYDEKYKS_ISOLATED_ACCEPTANCE !== '1',
}, async () => {
  assert.equal((await request('/ready')).value.managedMode, 'test')
  const owner = await actor('camille')
  const member = await actor('leo')
  const harbor = await actor('jules')
  const tenant = path('northstar')
  const apply = (op, fields, status = 200) => command(owner, 'northstar', { op, ...fields }, status)
  const initial = await owner.get(tenant)
  await owner.post(tenant + '/composio/link', {}, 503)
  const invite = { name: 'New teammate', email: 'new-' + sequence + '@qa.example', role: 'Member' }
  const added = await apply('invite', invite)
  assert.ok(added.view.tenant.people.some(p => p.email === invite.email && p.invited))
  await apply('invite', { ...invite, email: invite.email.toUpperCase() }, 409)
  const settings = { name: initial.tenant.name, email: initial.tenant.workspaceEmail, timezone: 'Invalid/Timezone' }
  await apply('workspace_settings', settings, 400)
  assert.equal((await owner.get(tenant)).tenant.timezone, initial.tenant.timezone)
  const changed = await apply('workspace_settings', { ...settings, timezone: 'Asia/Manila' })
  assert.equal(changed.view.tenant.timezone, 'Asia/Manila')
  await apply('workspace_settings', { ...settings, timezone: initial.tenant.timezone })
  const requested = await apply('billing_request', { kind: 'Plan', plan: 'Scale' })
  assert.equal(requested.view.tenant.plan, initial.tenant.plan)
  assert.equal(requested.view.tenant.funded, initial.tenant.funded)
  await apply('billing_request', { kind: 'Plan', plan: 'Scale' }, 409)
  const memberBefore = await member.get(tenant)
  const preference = !memberBefore.tenant.notifications.leo?.digest
  await command(member, 'northstar', { op: 'notifications', key: 'digest', enabled: preference })
  assert.equal((await member.get(tenant)).tenant.notifications.leo.digest, preference)
  assert.deepEqual((await owner.get(tenant)).tenant.notifications, initial.tenant.notifications)
  const sessions = [[owner, 'northstar'], [member, 'northstar'], [harbor, 'harbor']]
  const timings = []
  for (let batch = 0; batch < 20; batch++) {
    await Promise.all(sessions.map(async ([session, id]) => {
      const at = performance.now()
      const view = await session.get(path(id))
      assert.equal(view.tenant.id, id)
      timings.push(performance.now() - at)
    }))
  }
  timings.sort((a, b) => a - b)
  console.log('60 local workspace reads across three sessions: median ' + timings[29].toFixed(1) + ' ms, p95 ' + timings[56].toFixed(1) + ' ms')
  await member.post('/auth/logout', {})
  await member.get('/session', 401)
  assert.equal((await owner.get(tenant)).person.role, 'Owner')
  const ordinarySeats = v => v.tenant.people.filter(p => p.role !== 'Partner').length
  const harborView = await harbor.get(path('harbor'))
  assert.equal(harborView.tenant.plan, 'Starter')
  const seat = (email, role = 'Member', status = 200) => command(harbor, 'harbor', { op: 'invite', name: 'Seat test', email, role }, status)
  for (let index = ordinarySeats(harborView); index < 9; index++) {
    await seat('seat-' + index + '@harbor-qa.example')
  }
  const two = await Promise.all([0, 1].map(i => request(path('harbor') + '/commands', {
    cookie: harbor.cookie,
    body: { op: 'invite', name: 'Final seat', email: 'last-' + i + '@harbor-qa.example', role: 'Member' },
    status: [200, 409],
  })))
  assert.equal(two.filter(r => r.value.view).length, 1)
  assert.equal(ordinarySeats(await harbor.get(path('harbor'))), 10)
  await seat('over-limit@harbor-qa.example', 'Member', 409)
  const partner = await seat('assigned-partner@harbor-qa.example', 'Partner')
  const invitedPartner = partner.view.tenant.people.find(p => p.email === 'assigned-partner@harbor-qa.example')
  await command(harbor, 'harbor', { op: 'set_role', personId: invitedPartner.id, role: 'Builder' }, 409)
})

// Opt-in supplier acceptance. Use a manually funded, synthetic QA workspace.
// Point PLAYWRIGHT_MODULE to Playwright's index.mjs if it isn't installed locally.
import assert from 'node:assert/strict'
import { createHash, randomUUID } from 'node:crypto'
import { chmod, mkdir, open, readFile, readdir, unlink, writeFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

assert.equal(process.env.SYDEKYKS_LIVE_ANALYSIS_QA, '1', 'Set SYDEKYKS_LIVE_ANALYSIS_QA=1 to run live supplier acceptance.')
process.umask(0o077)
const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || 'playwright')
const here = dirname(fileURLToPath(import.meta.url))
const privateDir = resolve(here, '../../../../output/private/platform-alpha')
const config = JSON.parse(await readFile(join(privateDir, 'live-qa-owner.json'), 'utf8'))
assert.match(config.workspace, /^managed-qa-/)
const origin = 'http://127.0.0.1:4181'
const workspace = '/api/workspaces/' + encodeURIComponent(config.workspace)
const tag = Date.now().toString(36) + '-' + randomUUID().slice(0,8)
const evidenceDir = join(privateDir, 'analysis-browser-' + Date.now() + '-' + tag)
await mkdir(evidenceDir, { mode: 0o700 })
const workbook = await readFile(join(here, 'fixtures', 'regional-refunds.xlsx'))
const workbookHash = createHash('sha256').update(workbook).digest('hex')
const inputName = 'refunds-' + tag + '.xlsx'
const firstOutput = 'all-' + tag + '.csv'
const secondOutput = 'adjusted-' + tag + '.csv'
const name = 'Analysis Browser QA'
const job = 'General workspace assistant'
const instructions = 'Answer workspace questions using the available tools. Report findings accurately and follow the requested output format.'

async function privateWrite(filename, data) {
  await writeFile(join(evidenceDir, filename), data, {mode: 0o600})
}

async function dedicatedAgent(initial, call) {
  const agents = initial.tenant.agentList
  const named = agents.filter(a => a.draft.name === name)
  assert.ok(named.length <= 1, 'Found multiple agents with the dedicated QA name.')
  function verify(agent) {
    assert.ok(agent.state === 'Active' && agent.draft.template === 'blank' && agent.draft.provider === 'managed' &&
      agent.draft.instructions === instructions && agent.draft.job === job && !agent.draft.allowDraft &&
      agent.draft.sourceIds.length === 0, 'The dedicated QA agent configuration changed. Check the fixture before running.')
  }
  if (named.length) {
    verify(named[0])
    return named[0].id
  }
  // Migrate only an agent recorded by a previous successful run in this synthetic workspace.
  const histories = (await readdir(privateDir)).filter(dir => /^analysis-browser-\d+(?:-[a-z0-9-]+)?$/.test(dir)).sort().reverse()
  let agent
  for (const history of histories) {
    let evidence
    try { evidence = JSON.parse(await readFile(join(privateDir, history, 'results.json'), 'utf8')) }
    catch (error) { if (error.code === 'ENOENT') continue; throw error }
    if (evidence.workspace !== config.workspace || evidence.receipts?.length !== 2) continue
    agent = agents.find(a => a.id === evidence.agentId && /^Analysis QA \d{2}:\d{2}:\d{2}$/.test(a.draft.name))
    if (agent) { verify(agent); break }
  }
  if (!agent) {
    const created = await call(workspace + '/commands', {op:'create_agent',template:'blank'})
    agent = created.view.tenant.agentList.find(a => a.id === created.result)
    assert.ok(agent, 'Dedicated QA agent could not be created')
  }
  await call(workspace + '/commands', {op:'save_agent',agentId:agent.id,publish:true,config:{
    ...agent.draft, name, job, instructions, provider:'managed', allowDraft:false, sourceIds:[],
  }})
  return agent.id
}

function uniqueFile(files, filename, kind) {
  const matches = files.filter(f => f.name === filename)
  assert.equal(matches.length,1,'Expected exactly one registered file named ' + filename)
  assert.equal(matches[0].kind,kind)
  return matches[0]
}

// Fixed output schema keeps this check independent from the prose in the model response.
function checkRates(contents, expected) {
  const lines = contents.trim().replace(/^\uFEFF/, '').split(/\r?\n/)
  const fields = line => line.split(',').map(x => x.trim().replace(/^"|"$/g, ''))
  const header = fields(lines.shift()).map(x => x.toLowerCase())
  const region = header.indexOf('region'), rate = header.indexOf('refundratepct')
  assert.ok(region >= 0 && rate >= 0, 'Downloaded CSV is missing a requested column')
  assert.equal(lines.length, 2, 'Expected one data row per region')
  for (const line of lines) {
    const cells = fields(line)
    assert.equal(Number(cells[rate].replace(/%$/, '')), expected[cells[region]], 'Downloaded refund percentage is incorrect')
  }
  assert.equal(new Set(lines.map(line => fields(line)[region])).size, 2)
}

// The chat, supplier session and workspace ledger are shared across test invocations.
const lockPath = join(privateDir, 'analysis-browser-' + config.workspace + '.lock')
const lock = await open(lockPath, 'wx', 0o600).catch(error => {
  if (error.code !== 'EEXIST') throw error
  throw new Error('Another browser acceptance run holds ' + lockPath + '. If the recorded process has exited, clear its stale lock.')
})
let browser, page
const transferEvents = []
try {
  await lock.writeFile(String(process.pid))
  browser = await chromium.launch({
    headless: true,
    ...(process.env.CHROME_EXECUTABLE ? {executablePath: process.env.CHROME_EXECUTABLE} : {}),
    args: ['--no-first-run'],
  })
  const context = await browser.newContext({viewport:{width:1440,height:900}, acceptDownloads:true})
  const call = async (path, data) => {
    const reply = data === undefined ? await context.request.get(origin + path)
      : await context.request.post(origin + path, { data })
    assert.ok(reply.ok(), (data === undefined ? 'GET ' : 'POST ') + path + ' returned HTTP ' + reply.status())
    return reply.json()
  }
  await call('/api/auth/login', {email:config.owner_email, password:config.owner_password})
  const initial = await call(workspace)
  assert.ok(initial.creditSummary.available >= 20, 'Fund the QA workspace with at least 0.20 available Credits before the test.')
  const agentId = await dedicatedAgent(initial, call)
  const knownRuns = new Set(initial.tenant.runs.map(run => run.id))
  const analysis = workspace + '/agents/' + agentId + '/analysis'
  const startFiles = await call(analysis + '/files')
  assert.ok(startFiles.enabled, 'Remote analysis is unavailable')
  assert.ok(!startFiles.files.some(f => [inputName,firstOutput,secondOutput].includes(f.name)), 'Current filenames already exist')
  const knownFiles = new Set(startFiles.files.map(f => f.id))
  page = await context.newPage()
  const clientErrors = []
  const transferModes = new Set()
  page.on('pageerror', e => clientErrors.push(e.name))
  page.on('response', response => {
    const url = new URL(response.url())
    const method = response.request().method()
    if (url.pathname.includes('/analysis/') || url.origin !== origin) {
      // Signed storage URLs contain credentials. Retain only operation, status and time.
      transferEvents.push({at:new Date().toISOString(), method, target:url.origin === origin ? url.pathname.split('/').pop() : 'storage', status:response.status()})
    }
    if (!response.ok()) return
    if (url.origin !== origin && response.request().method() === 'PUT') transferModes.add('direct upload')
    if (url.origin === origin && url.pathname.endsWith('/content')) transferModes.add(response.request().method() + ' relay')
    if (url.origin !== origin && response.request().method() === 'GET') transferModes.add('direct download')
  })
  async function clickDownload(button) {
    const timeout = 55000
    const alert = page.locator('.chat-surface [role="alert"]')
    const [download] = await Promise.all([
      Promise.race([
        page.waitForEvent('download',{timeout}),
        alert.waitFor({timeout}).then(async () => { throw new Error('File download: ' + (await alert.textContent()).trim()) }),
      ]),
      button.click(),
    ])
    return download
  }
  const chat = origin + '/#/' + config.workspace + '/chat/' + agentId
  await page.goto(chat)
  const composer = page.locator('form.composer')
  const stream = page.getByRole('log',{name:'Chat messages'})
  const article = text => stream.locator('article.message').filter({has:page.getByText(text,{exact:true})})
  const textbox = composer.getByRole('textbox',{name:'Message ' + name})
  const clip = composer.getByRole('button',{name:'Attach file',exact:true})
  await clip.waitFor()
  const [clipBox, textBox] = await Promise.all([clip.boundingBox(), textbox.boundingBox()])
  assert.ok(Math.min(clipBox.y + clipBox.height,textBox.y + textBox.height) > Math.max(clipBox.y,textBox.y),'Paperclip must share the message input row')
  await page.getByLabel('Choose a file for this chat').setInputFiles({
    name:inputName, mimeType:'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet', buffer:workbook,
  })
  const uploaded = composer.getByRole('button', {name:'Download ' + inputName,exact:true})
  await uploaded.waitFor({timeout:100000})
  const entry = uniqueFile((await call(analysis + '/files')).files,inputName,'input')
  assert.ok(!knownFiles.has(entry.id))
  knownFiles.add(entry.id)
  assert.equal(entry.sha256, workbookHash)
  assert.equal(entry.size, workbook.length)
  const originalFile = await clickDownload(uploaded)
  assert.equal(originalFile.suggestedFilename(),inputName)
  const originalBytes = await readFile(await originalFile.path())
  assert.equal(createHash('sha256').update(originalBytes).digest('hex'), workbookHash)
  const receipts = []
  async function turn(prompt, filename, expected, winner, pct, withUpload = false) {
    await textbox.fill(prompt)
    const response = page.waitForResponse(r => r.url() === origin + workspace + '/runs' && r.request().method() === 'POST', {timeout:280000})
    await page.getByRole('button',{name:'Send',exact:true}).click()
    await article(prompt).waitFor()
    await stream.getByRole('status').filter({hasText:name+' is thinking'}).waitFor()
    if (withUpload) await article(prompt).getByRole('button',{name:'Download ' + inputName,exact:true}).waitFor()
    const http = await response
    assert.ok(http.ok(), 'Chat request returned HTTP ' + http.status())
    const {result,view} = await http.json()
    const requestId = http.request().postDataJSON().requestId
    const run = result.run
    assert.equal(run.agentId,agentId)
    assert.ok(!knownRuns.has(run.id),'Expected a new run for this chat turn')
    knownRuns.add(run.id)
    console.log('Live turn', run.id, run.status, 'steps', (run.analysisSteps || []).map(s=>s.tool+' '+s.status).join(', '))
    const steps = (run.analysisSteps || []).map(({tool,status,elapsedMs,logId,files}) => ({tool,status,elapsedMs,logId,files}))
    await privateWrite('receipt-' + run.id + '.json', JSON.stringify({runId:run.id,status:run.status,note:run.note,charge:run.charge,quote:run.quote,hold:run.hold,steps},null,2))
    assert.equal(run.status,'Completed', run.note)
    assert.equal(run.hold,0)
    assert.ok(steps.some(s => /python|workbench/i.test(s.tool) && s.status === 'Completed' && s.logId), 'Missing successful remote Python receipt')
    const completedFiles = steps.filter(s => s.status === 'Completed' && s.logId).flatMap(s => s.files ?? [])
    assert.deepEqual([...new Set(completedFiles.filter(file => /\.xlsx$/i.test(file)))],[inputName], 'The tool receipts must show only the current workbook was read')
    assert.ok(completedFiles.includes(filename), 'Missing tool receipt for the current output ' + filename)
    assert.ok(steps.filter(s => s.tool === 'Model' && s.status === 'Completed').length >= 2, 'Expected multi-step model/tool/model execution')
    const note = run.note.toLowerCase()
    assert.ok(note.includes(winner.toLowerCase()) && new RegExp('\\b' + pct + '(?:\\.0+)?\\s*%').test(note), 'Winner or percentage missing from the assistant reply')
    const files = await call(analysis + '/files')
    const output = uniqueFile(files.files,filename,'result')
    assert.ok(!knownFiles.has(output.id), 'Expected a newly registered output file')
    knownFiles.add(output.id)
    const messages = view.tenant.chats[agentId + '/' + view.person.id]
    const inbound = messages.filter(m => m.author === 'person' && m.requestId === requestId)
    const outbound = messages.filter(m => m.author === 'agent' && m.runId === run.id)
    assert.equal(inbound.length,1)
    assert.equal(outbound.length,1)
    assert.deepEqual((inbound[0].attachments || []).map(f => f.id),withUpload ? [entry.id] : [])
    assert.ok(outbound[0].attachments?.some(f => f.id === output.id && f.name === filename && f.kind === 'result'))
    const reply = article(prompt).locator('xpath=following-sibling::article[1]')
    const link = reply.getByRole('button',{name:'Download ' + filename,exact:true})
    await link.waitFor({timeout:30000})
    const download = await clickDownload(link)
    assert.equal(download.suggestedFilename(), filename)
    const localCopy=join(evidenceDir, filename)
    await download.saveAs(localCopy)
    await chmod(localCopy,0o600)
    checkRates(await readFile(localCopy,'utf8'), expected)
    receipts.push({runId:run.id,charge:run.charge})
  }
  const initialPrompt = 'Use only the uploaded workbook ' + inputName + '. Using every row on the Orders sheet, calculate each Region’s refund percentage as 100 times sum(Refund) divided by sum(Sales). Report the winning region and its percentage. Write ' + firstOutput + ' with exactly two columns Region and RefundRatePct (numeric percentage from 0 to 100).'
  await turn(initialPrompt, firstOutput, {West:50,East:30}, 'West', 50, true)
  await page.reload()
  const sent = article(initialPrompt)
  await sent.getByRole('button',{name:'Download ' + inputName,exact:true}).waitFor()
  await sent.locator('xpath=following-sibling::article[1]').getByRole('button',{name:'Download ' + firstOutput,exact:true}).waitFor()
  const followup = 'Repeat the analysis by reading the same Excel workbook again, this time excluding rows where Status is Cancelled. Name the new winning region and its percentage. Write ' + secondOutput + ' with the same two columns and one row per region.'
  await turn(followup, secondOutput,{West:20,East:30},'East',30)
  await page.screenshot({path:join(evidenceDir,'chat.png')})
  const answer = page.locator('article.message').filter({has:page.getByText(followup,{exact:true})}).locator('xpath=following-sibling::article[1]')
  await answer.getByRole('button',{name:'Run receipt'}).click()
  await page.getByText(receipts[1].runId,{exact:true}).waitFor()
  await page.getByRole('heading',{name:'Analysis steps'}).waitFor()
  await page.getByRole('heading',{name:'Credit charges'}).waitFor()
  await page.screenshot({path:join(evidenceDir,'receipt.png')})
  for (const file of ['chat.png','receipt.png']) await chmod(join(evidenceDir,file),0o600)
  const final = await call(workspace)
  const spent=receipts.reduce((n,r)=>n+r.charge.llm+r.charge.tools+r.charge.execution,0)
  assert.ok(spent>0)
  assert.equal(final.creditSummary.used-initial.creditSummary.used,spent)
  assert.equal(final.creditSummary.available,initial.creditSummary.available-spent)
  assert.equal(final.creditSummary.committed,initial.creditSummary.committed)
  assert.deepEqual(clientErrors,[])
  await privateWrite('results.json',JSON.stringify({workspace:config.workspace,agentId,inputName,firstOutput,secondOutput,receipts,spentUnits:spent,transferModes:[...transferModes]},null,2))
  console.log('PASS real XLSX upload, verified two CSVs and both numeric answers across a reload, Activity receipts and ledger. Charged', (spent/100).toFixed(2), 'QA Credits.', [...transferModes].join(', '))
  console.log('Private QA evidence',evidenceDir)
} catch (error) {
  if (page) {
    await privateWrite('transfer-status.json', JSON.stringify(transferEvents,null,2))
    await page.screenshot({path:join(evidenceDir,'failure.png')})
    console.error('Private QA failure evidence', evidenceDir)
  }
  throw error
} finally {
  try { await browser?.close() }
  finally { await lock.close(); await unlink(lockPath) }
}

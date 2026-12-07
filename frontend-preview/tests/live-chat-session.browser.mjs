// Live browser acceptance against an isolated synthetic account in the installed alpha.
import assert from 'node:assert/strict'
import { randomUUID } from 'node:crypto'
import { mkdir, readFile } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
if (process.env.SYDEKYKS_LIVE_ANALYSIS_QA !== '1') throw Error('Enable live synthetic QA explicitly.')
const {chromium} = await import(process.env.PLAYWRIGHT_MODULE || 'playwright')
const base = 'http://127.0.0.1:4181'
const workspace = 'generic-analysis-qa'
const root = fileURLToPath(new URL('../../../../output/private/platform-alpha/', import.meta.url))
const member = JSON.parse(await readFile(root + 'generic-analysis-qa-member.json'))
const owner = JSON.parse(await readFile(root + 'generic-analysis-qa-owner.json'))
assert.equal(member.workspace, workspace)
assert.equal(owner.workspace, workspace)
assert.ok(member.email.endsWith('@generic-analysis-qa.example'))
const evidence = root + 'qa-chat-reset-pricing/'
process.umask(0o077)
await mkdir(evidence, {recursive:true, mode:0o700})
const browser = await chromium.launch({headless:true,...(process.env.CHROME_EXECUTABLE ? {executablePath:process.env.CHROME_EXECUTABLE} : {})})
try {
  const admin = await browser.newContext()
  const api = '/api/workspaces/' + workspace
  const fetchJson = async (context, url, data) => {
    const r = data === undefined ? await context.request.get(base + url) : await context.request.post(base + url, {data})
    assert.ok(r.ok(), url + ' ' + r.status())
    return r.json()
  }
  await fetchJson(admin,'/api/auth/login',{email:owner.owner_email,password:owner.owner_password})
  const ws = await fetchJson(admin,api)
  const person = ws.tenant.people.find(p => p.email === member.email)
  const name = 'Chat session QA'
  let agent = ws.tenant.agentList.find(a => a.draft.name === name)
  if (!agent) {
    const draft = await fetchJson(admin, api+'/commands',{op:'create_agent',template:'blank'})
    const created = draft.view.tenant.agentList.find(a => a.id === draft.result)
    const config = {...created.draft,name,job:'Answer user questions.',instructions:'Help the user complete the requested work.',provider:'managed',chatIds:[person.id,ws.person.id],perRun:100,monthly:600}
    const result = await fetchJson(admin,api+'/commands',{op:'save_agent',agentId:created.id,config,publish:true})
    agent = result.view.tenant.agentList.find(a => a.id === created.id)
  }
  const context = await browser.newContext({viewport:{width:1280,height:850},acceptDownloads:true})
  const page = await context.newPage()
  const errors = []
  page.on('pageerror', e => errors.push(e.name))
  await page.goto(base)
  await page.getByLabel('Email address').fill(member.email)
  await page.getByLabel('Password').fill(member.password)
  await page.getByRole('button',{name:'Sign in',exact:true}).click()
  await page.getByLabel('Password').waitFor({state:'hidden'})
  const chat = base + '/#/' + workspace + '/chat/' + agent.id
  await page.goto(chat)
  const composer = page.locator('form.composer')
  const log = page.getByRole('log',{name:'Chat messages'})
  const clear = page.getByRole('button',{name:'Clear chat',exact:true})
  const dialog = page.getByRole('dialog',{name:'Clear this chat?'})
  const filesApi = api + '/agents/' + agent.id + '/analysis/files'
  const turn = async (text) => {
    await composer.getByRole('textbox').fill(text)
    const response = page.waitForResponse(r=>r.url()===base+api+'/runs' && r.request().method()==='POST',{timeout:180000})
    await composer.getByRole('button',{name:'Send',exact:true}).click()
    const reply = await response
    assert.equal(reply.status(),200)
    const {result:{run}} = await reply.json()
    console.log('Run',run.status,run.analysisSteps.map(s=>[s.tool,s.status]))
    assert.equal(run.status,'Completed')
    await log.locator('.message-receipt').last().waitFor()
    return run
  }
  const getScript = async (name) => {
    const link = log.getByRole('button',{name:'Download '+name,exact:true}).last()
    const [download] = await Promise.all([page.waitForEvent('download',{timeout:45000}),link.click({timeout:15000})])
    assert.equal(download.suggestedFilename(),name)
    const bytes = []
    for await (const b of await download.createReadStream()) bytes.push(b)
    return Buffer.concat(bytes)
  }
  const tag = randomUUID().slice(0,8)
  const source = Buffer.from('# Independent readback '+tag+'\r\ndef total(n):\r\n    return sum(range(1, n+1))\r\n\r\nif __name__ == "__main__":\r\n    print(total(15))\r\n')
  const inputName='count-'+tag+'.txt', outputName='count-'+tag+'.py'
  const [picker] = await Promise.all([page.waitForEvent('filechooser'), composer.getByRole('button',{name:'Attach file'}).click()])
  await picker.setFiles({name:inputName,mimeType:'text/plain',buffer:source})
  await Promise.race([composer.getByRole('button',{name:'Remove '+inputName+' from message'}).waitFor({timeout:75000}),composer.getByRole('alert').waitFor({timeout:80000}).then(async()=>{throw Error(await composer.getByRole('alert').innerText())})])
  const initial = await fetchJson(context,api)
  const epoch = initial.tenant.chatSessions?.[agent.id+'/'+person.id] || ''
  const first = await turn('Run the attached script, tell me what it printed, and give me the same script as '+outputName+'.')
  assert.ok(first.analysisSteps.some(s=>s.tool==='Remote Python' && s.sandboxPrice?.executed && s.files?.includes(inputName)))
  assert.match(first.note,/\b120\b/)
  assert.deepEqual(await getScript(outputName),source)
  const generated='sum-'+tag+'.py'
  const second=await turn('Create a new Python file called '+generated+' that prints the sum of the numbers from 1 through 10. Run it and tell me its output.')
  assert.match(second.note,/\b55\b/)
  const generatedSource=(await getScript(generated)).toString('utf8')
  assert.match(generatedSource,/print\s*\(/)
  const ids = (await fetchJson(context,filesApi)).files.map(f=>f.id)
  const oldInput = (await fetchJson(context,filesApi)).files.find(f=>f.name===inputName)
  for (const [device,width,height] of [['desktop',1280,850],['mobile',390,844]]) {
    await page.setViewportSize({width,height})
    await page.screenshot({path:evidence+'chat-'+device+'.png'})
    await clear.click()
    assert.ok(await dialog.getByRole('button',{name:'Cancel'}).evaluate(e=>document.activeElement===e))
    await dialog.screenshot({path:evidence+'confirm-'+device+'.png'})
    await dialog.getByRole('button',{name:'Cancel'}).click()
    assert.ok(await log.getByRole('button',{name:'Download '+generated,exact:true}).isVisible())
  }
  await clear.click()
  await dialog.getByRole('button',{name:'Clear chat',exact:true}).click()
  await log.getByRole('heading',{name:'Start a chat with '+name}).waitFor()
  await page.reload()
  await log.getByRole('heading',{name:'Start a chat with '+name}).waitFor()
  await page.screenshot({path:evidence+'cleared-mobile.png'})
  assert.equal((await fetchJson(context,filesApi)).files.length,0)
  const after=await fetchJson(context,api)
  assert.ok(after.tenant.chatSessions[agent.id+'/'+person.id])
  assert.ok(after.tenant.runs.some(r=>r.id===first.id) && after.tenant.runs.some(r=>r.id===second.id))
  assert.equal((await context.request.post(base+api+'/runs',{data:{kind:'Chat',agentId:agent.id,requestId:randomUUID(),text:'stale tab',chatSession:epoch}})).status(),409)
  assert.equal((await context.request.post(base+api+'/runs',{data:{kind:'Chat',agentId:agent.id,requestId:randomUUID(),text:'old attachment',attachmentIds:[oldInput.id]}})).status(),400)
  assert.ok(ids.length>=3)
  assert.deepEqual(errors,[])
  console.log('PASS uploaded text script, actual Python execution, byte-identical .py download, new script, cancel, clear, receipt retention, stale request handling and mobile layout.')
} finally {await browser.close()}

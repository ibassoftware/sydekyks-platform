// Run after npm run build. Playwright intercepts every request, including static assets.
// No account, running server, supplier connection or Credit balance is required.
import assert from 'node:assert/strict'
import { createHash, randomUUID } from 'node:crypto'
import { mkdir, readFile } from 'node:fs/promises'
import { extname, join, resolve, sep } from 'node:path'
import { fileURLToPath } from 'node:url'

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || 'playwright')
const dist = fileURLToPath(new URL('../dist/', import.meta.url))
const origin = 'http://127.0.0.1:4181'
const mime = { '.html':'text/html', '.js':'text/javascript', '.css':'text/css', '.woff2':'font/woff2', '.woff':'font/woff', '.webp':'image/webp', '.png':'image/png', '.svg':'image/svg+xml' }
const person = {id:'operator',role:'Owner',name:'Avery Chen',email:'avery@example.test',color:'blue'}
const config = {name:'Rivet',job:'Workspace analyst',instructions:'Answer questions.',template:'blank',art:'rivet',sourceIds:[],connectionId:'',allowDraft:false,chatIds:[],reviewerIds:[],perRun:100,monthly:1000,dailyReplies:0,provider:'managed'}
const agent = {id:'rivet',state:'Active',draft:config,currentVersion:1,versions:[{number:1,at:'2026-10-01T12:00:00Z',config}],trigger:{enabled:false}}
const ws = '/api/workspaces/chat-qa'
const analysis = ws + '/agents/' + agent.id + '/analysis'
const thread = agent.id + '/' + person.id
const emptyCharge = {llm:0,tools:0,execution:0}
const hash = (b) => createHash('sha256').update(b).digest('hex')
const downloadButton = (scope,file) => scope.getByRole('button',{name:'Download ' + file.name,exact:true})
const prompt = 'Calculate a five-minute summary from these notes.'
const answer = 'The two topics took five minutes. I attached the summary.'

function fixture() {
  const tenant = {
    id:'chat-qa',name:'Test workspace',plan:'Starter',timezone:'UTC',workspaceEmail:'qa@example.test',
    people:[person],agentList:[agent],sources:[],connections:[],approvals:[],runs:[],chats:{[thread]:[]},
    providerDefault:'managed',providerLinks:{},notifications:{},funded:3000,openingCharges:emptyCharge,
    billingRequests:[],suppression:[],periodStart:'2026-01-01',periodEnd:'2027-01-01',managedMode:'live',
  }
  const view = {tenant,person,revision:1,creditSummary:{charged:emptyCharge,used:0,committed:0,available:3000,agentSpend:[]}}
  const files = []
  const bytes = new Map()
  function file(name,kind,body,ready = true) {
    const f = {id:randomUUID(),name,size:body.length,kind,saved:false,expiresAt:'2099-01-01T12:00:00Z',sha256:hash(body)}
    if (ready) files.push(f)
    bytes.set(f.id,body)
    return f
  }
  const legacy = file('earlier-notes.txt','input',Buffer.from('Older turn'))
  // Result filenames may repeat across runs. Its message must download the new object by ID.
  file('summary.csv','result',Buffer.from('An earlier result with the same filename.'))
  const outputBody = Buffer.from('topic,minutes\nSetup,3\nDiscussion,2\n')
  const output = file('summary.csv','result',outputBody,false)
  let upload, decision = Promise.withResolvers()
  const requests = [], completed = new Map(), unexpected = []
  function serial(f) { return {id:f.id,name:f.name,size:f.size,kind:f.kind} }
  function admitted(payload) {
    const messages = tenant.chats[thread]
    let sent = messages.find(m => m.author === 'person' && m.requestId === payload.requestId)
    if (!sent) {
      sent = {id:randomUUID(),requestId:payload.requestId,author:'person',text:payload.text,personId:person.id,
        citations:[],attachments:(payload.attachmentIds || []).map(id=>serial(files.find(f=>f.id===id)))}
      messages.push(sent)
      view.revision++
    }
  }
  function settle(payload) {
    if (completed.has(payload.requestId)) return completed.get(payload.requestId)
    admitted(payload)
    const isFileTurn = payload.text === prompt
    const run = {id:randomUUID(),agentId:agent.id,version:1,kind:'Chat',status:'Completed',title:payload.text,
      at:new Date().toISOString(),by:person.id,provider:'managed',note:isFileTurn?answer:'Recovered your message.',transport:'Managed AI',
      quote:emptyCharge,charge:emptyCharge,hold:0}
    if (isFileTurn) files.push(output)
    tenant.runs.push(run)
    tenant.chats[thread].push({id:randomUUID(),requestId:payload.requestId,author:'agent',text:run.note,
      runId:run.id,citations:[],attachments:isFileTurn?[serial(output)]:[]})
    view.revision++
    const result={run,message:run.note}
    completed.set(payload.requestId,result)
    return result
  }
  async function route(r) {
    const url=new URL(r.request().url()), p=url.pathname
    const json = (value,status=200) => r.fulfill({status,json:value})
    if (url.origin !== origin) { unexpected.push(url.origin); return r.abort() }
    if (p === '/api/session') return json({workspaces:[{id:tenant.id,name:tenant.name,personId:person.id}]})
    if (p === ws) return json(view)
    if (p === analysis + '/files') return json({enabled:true,canSave:false,files})
    if (p === analysis + '/upload') {
      const data = r.request().postDataJSON()
      upload = {id:randomUUID(),name:data.name,size:data.size,kind:'input',sha256:data.sha256,expiresAt:'2099-01-01T12:00:00Z'}
      return json({id:upload.id,uploadUrl:origin + '/storage/' + upload.id})
    }
    if (p.startsWith('/storage/')) {
      const id=p.slice('/storage/'.length)
      if (r.request().method()==='PUT') { bytes.set(id,r.request().postDataBuffer()); return r.fulfill({status:200,body:''}) }
      return r.fulfill({status:200,contentType:'application/octet-stream',body:bytes.get(id)})
    }
    if (p === analysis + '/files/' + upload?.id + '/confirm') {
      assert.equal(hash(bytes.get(upload.id)),upload.sha256)
      files.push(upload)
      return json({id:upload.id})
    }
    if (p.startsWith(analysis+'/files/') && p.endsWith('/download')) {
      const id=p.slice(0,-9).split('/').at(-1)
      return json({url:origin+'/storage/'+id,sha256:hash(bytes.get(id))})
    }
    if (p === ws + '/runs') {
      const payload=r.request().postDataJSON()
      requests.push(payload)
      const mode=await decision.promise
      if (mode==='interrupt') { admitted(payload); return r.abort('connectionreset') }
      if (mode==='reject') return json({error:'The attachment could not be used.'},422)
      return json({result:settle(payload),view})
    }
    if (p.startsWith('/api/')) { unexpected.push(p); return json({error:'Unexpected fixture API'},404) }
    const path=resolve(dist,'.'+(p==='/'?'/index.html':p))
    if (!path.startsWith(resolve(dist)+sep)) return r.abort()
    const body=await readFile(path).catch(()=>undefined)
    if (!body) return r.fulfill({status:404,body:''})
    return r.fulfill({status:200,contentType:mime[extname(path)] || 'application/octet-stream',body})
  }
  return {route,file,legacy,output,outputBody,requests,unexpected,view,admitted,get upload(){return upload},
    resolve(mode){decision.resolve(mode)},next(){decision=Promise.withResolvers()}}
}

async function verifyLayout(page, attach, input, send) {
  const [a,b,c] = await Promise.all([attach.boundingBox(),input.boundingBox(),send.boundingBox()])
  assert.ok(a && b && c,'Missing composer control')
  for (const other of [a,c]) {
    assert.ok(Math.min(other.y+other.height,b.y+b.height) > Math.max(other.y,b.y),'Composer control is on a separate row')
  }
  assert.ok(a.x+a.width <= b.x+1 && b.x+b.width <= c.x+1,'Expected attach, message, send in that order')
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),'Chat has horizontal page overflow')
}

async function verifyFormattedReply(page, mock, capture) {
  const question = 'Show the Python for **multiples of 77** and attach the source.'
  const source = [
    'def multiples(limit):',
    '    # Keep the literal [source:brief] and a long comment explaining that zero is excluded and that the upper limit is inclusive.',
    '    return [n for n in range(1, limit + 1) if n % 77 == 0]',
    '',
    'values = multiples(1000)',
    'print(len(values), sum(values))',
    '',
  ].join('\n')
  const result = [
    '## Multiples of 77', '', 'The script found **12 numbers**. It uses `range` to check the interval. [source:brief]',
    '', '```python', source, '```', '',
    '| Measure | Result |', '| --- | ---: |', '| Count | 12 |', '| Sum | 6,006 |', '',
    '- Both 7 and 11 divide 77.', '- The upper limit is *inclusive*.', '',
    'A literal formatting sample: <mark data-qa-format="example">highlight</mark>.',
  ].join('\n')
  const attachment = mock.file('multiples.py.txt','result',Buffer.from(source))
  const tenant = mock.view.tenant
  const run = {...tenant.runs[0],id:randomUUID(),title:question,note:result}
  tenant.runs.push(run)
  tenant.chats[thread] = [
    {id:randomUUID(),author:'person',personId:person.id,text:question},
    {id:randomUUID(),author:'agent',runId:run.id,text:result,citations:[{sourceId:'brief',excerpt:'Check the interval.'}],attachments:[attachment]},
  ]
  mock.view.revision++
  await page.reload()
  const stream = page.getByRole('log',{name:'Chat messages'})
  const sent = stream.locator('article').first()
  const reply = stream.locator('article').last()
  await reply.getByRole('heading',{name:'Multiples of 77'}).waitFor()
  assert.equal(await sent.getByText(question,{exact:true}).count(),1,'User input must stay literal')
  assert.equal(await reply.locator('strong').filter({hasText:/^12 numbers$/}).count(),1)
  assert.equal(await reply.locator('p code').filter({hasText:/^range$/}).count(),1)
  assert.equal(await reply.locator('li em').filter({hasText:/^inclusive$/}).count(),1)
  assert.equal(await reply.getByRole('cell',{name:'6,006',exact:true}).count(),1)
  assert.equal(await reply.getByRole('columnheader',{name:'Measure'}).count(),1)
  assert.equal(await reply.locator('mark[data-qa-format]').count(),0,'Raw HTML must remain inert')
  assert.ok((await reply.locator('p').allTextContents()).every(t => !t.includes('[source:brief]')),
    'Citation marker must be omitted in prose while preserved inside code')
  await reply.getByText('Archived excerpt', {exact:true}).click()
  assert.ok(await reply.getByText('Check the interval.', {exact:true}).isVisible())
  const block = reply.locator('pre > code')
  const rendered = await block.textContent()
  assert.ok(rendered === source || rendered === source + '\n','Rendered code must preserve its source, indentation, and blank lines')
  assert.ok(await block.evaluate(el => ['pre','pre-wrap','break-spaces'].includes(getComputedStyle(el).whiteSpace)))
  await block.locator('.hljs-keyword').first().waitFor()
  assert.ok(await block.evaluate(el => [...el.querySelectorAll('span')].some(token =>
    getComputedStyle(token).color !== getComputedStyle(el).color)), 'Python keywords and values should be visually distinguishable')
  await page.context().grantPermissions(['clipboard-read','clipboard-write'],{origin})
  await reply.getByRole('button',{name:/copy code/i}).click()
  await reply.getByText(/^(copied|code copied)[!.]?$/i).first().waitFor()
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()),rendered,'Clipboard should match the displayed source')
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),'Long code widened the entire page')
  await downloadButton(reply,attachment).waitFor()
  await reply.evaluate(el => el.scrollIntoView({block:'start'}))
  await capture('formatted-reply')
  await page.reload()
  await block.waitFor()
  assert.equal(await block.textContent(),rendered)
  const downloading = page.waitForEvent('download')
  await downloadButton(reply,attachment).click()
  assert.deepEqual(await readFile(await (await downloading).path()),Buffer.from(source))
  await reply.getByRole('button',{name:'Run receipt'}).click()
  await page.getByRole('heading',{name:'Run receipt'}).waitFor()
  const receiptCode = page.locator('main pre > code')
  await receiptCode.waitFor()
  assert.equal(await receiptCode.textContent(),rendered)
  assert.equal(await page.locator('main p code').filter({hasText:/^range$/}).count(),1)
  assert.equal(await page.getByRole('cell',{name:'6,006',exact:true}).count(),1)
  await receiptCode.scrollIntoViewIfNeeded()
  await capture('formatted-receipt')
}

async function run(browser, label, viewport) {
  const context=await browser.newContext({viewport,reducedMotion:label==='mobile'?'reduce':'no-preference',acceptDownloads:true})
  const mock=fixture()
  await context.route('**/*',r=>mock.route(r))
  const page=await context.newPage()
  const clientErrors=[]
  page.on('pageerror',e=>clientErrors.push(e.message))
  page.setDefaultTimeout(4800)
  const evidence=process.env.SYDEKYKS_CHAT_QA_EVIDENCE
  const capture=async name=>{
    if (evidence) { await mkdir(evidence,{recursive:true,mode:0o700}); await page.screenshot({path:join(evidence,label+'-'+name+'.png')}) }
  }
  const stream=page.getByRole('log',{name:'Chat messages'})
  const input=page.getByRole('textbox',{name:'Message Rivet'})
  const send=page.getByRole('button',{name:'Send',exact:true})
  const thinking=stream.getByRole('status').filter({hasText:/thinking/i})
  const userTurn=(text)=>stream.locator('article').filter({has:page.getByText(text,{exact:true})})
  try {
    await page.goto(origin+'/#/chat-qa/chat/rivet')
    const attach=page.getByRole('button',{name:'Attach file',exact:true})
    await attach.waitFor()
    await verifyLayout(page,attach,input,send)
    const oldFiles=page.locator('details.chat-file-library > summary')
    if (!await downloadButton(page,mock.legacy).isVisible()) await oldFiles.click()
    await downloadButton(page,mock.legacy).waitFor()
    if (await page.locator('details.chat-file-library[open]').count()) await oldFiles.click()

    const inputName='meeting-notes.txt'
    await page.getByLabel('Choose a file for this chat').setInputFiles({name:inputName,mimeType:'text/plain',buffer:Buffer.from('Setup 3 minutes. Discussion 2 minutes.')})
    await page.locator('form.composer').getByText(inputName,{exact:true}).waitFor()
    await input.fill(prompt)
    await send.click()
    await thinking.waitFor({timeout:1500})
    assert.match(await stream.ariaSnapshot(),/Rivet.*thinking|thinking.*Rivet/is,'Pending state is missing agent name or accessible progress text')
    await userTurn(prompt).getByText(inputName,{exact:true}).waitFor({timeout:1500})
    assert.equal(await userTurn(prompt).count(),1)
    assert.equal(await input.inputValue(),'')
    assert.equal(await page.locator('form.composer button[type="submit"]').isDisabled(),true)
    if (label==='mobile') {
      assert.ok(await thinking.evaluate(el => el.getAnimations({subtree:true}).every(animation => animation.playState!=='running')),
        'The thinking indicator must respect reduced motion')
    }
    await capture('thinking')
    assert.equal(mock.requests.length,1)
    assert.deepEqual(mock.requests[0].attachmentIds,[mock.upload.id])
    mock.resolve('success')
    const finished=userTurn(answer)
    const resultDownload=downloadButton(finished,mock.output)
    await resultDownload.waitFor()
    assert.equal(await thinking.count(),0)
    assert.equal(await userTurn(prompt).count(),1)
    const pendingDownload=page.waitForEvent('download')
    await resultDownload.click()
    const d=await pendingDownload
    assert.equal(d.suggestedFilename(),mock.output.name)
    assert.deepEqual(await readFile(await d.path()),mock.outputBody)
    await capture('completed')
    await page.reload()
    await resultDownload.waitFor()
    await downloadButton(userTurn(prompt),mock.upload).waitFor()
    assert.equal(await userTurn(prompt).count(),1)
    assert.equal(await finished.count(),1)

    mock.next()
    const interrupted='Recover the current request.'
    await input.fill(interrupted)
    await input.press('Enter')
    await thinking.waitFor()
    mock.resolve('interrupt')
    const retry=page.getByRole('button',{name:/retry (send|message)|recover (message|response)/i})
    await retry.waitFor()
    assert.equal(await thinking.count(),0,'A failed connection must stop the active thinking state')
    mock.next()
    await page.reload()
    await retry.waitFor()
    await retry.click()
    await thinking.waitFor()
    assert.equal(await userTurn(interrupted).count(),1)
    mock.resolve('success')
    await userTurn('Recovered your message.').waitFor()
    assert.equal(await userTurn(interrupted).count(),1)
    assert.equal(mock.requests.length,3)
    assert.deepEqual(mock.requests[1],mock.requests[2],'Retry changed the request payload or id')

    mock.next()
    const rejected='A send that fails validation.'
    await input.fill(rejected)
    await input.press('Enter')
    await thinking.waitFor()
    mock.resolve('reject')
    await page.getByText('The attachment could not be used.',{exact:true}).waitFor()
    assert.equal(await thinking.count(),0)
    assert.equal(await input.inputValue(),rejected)
    assert.equal(await userTurn(rejected).count(),0)
    await verifyLayout(page,attach,input,send)
    assert.equal(mock.requests.length,4)
    await verifyFormattedReply(page,mock,capture)
    assert.deepEqual(clientErrors,[])
    assert.deepEqual(mock.unexpected,[])
    console.log('PASS',label,'inline composer, file associations, pending state, recovery, formatted replies and copied Python')
  } catch (e) { await capture('failure'); throw e }
  finally { await context.close() }
}

process.umask(0o077)
const browser=await chromium.launch({headless:true,...(process.env.CHROME_EXECUTABLE?{executablePath:process.env.CHROME_EXECUTABLE}:{}),args:['--no-first-run']})
try {
  await run(browser,'desktop',{width:1440,height:900})
  await run(browser,'mobile',{width:390,height:844})
} finally { await browser.close() }

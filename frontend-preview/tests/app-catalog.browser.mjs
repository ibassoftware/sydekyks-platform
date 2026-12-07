// Uses only a dedicated QA workspace. OAuth and API-key checks stop at the hosted link.
import assert from 'node:assert/strict'
import {mkdir,readFile} from 'node:fs/promises'
import {fileURLToPath} from 'node:url'
if (process.env.SYDEKYKS_CATALOG_QA !== '1') throw Error('Enable catalog QA explicitly.')
const {chromium} = await import(process.env.PLAYWRIGHT_MODULE || 'playwright')
const base = 'http://127.0.0.1:4181'
const ws = 'generic-analysis-qa'
const root = fileURLToPath(new URL('../../../../output/private/platform-alpha/', import.meta.url))
const owner = JSON.parse(await readFile(root+'generic-analysis-qa-owner.json'))
const member = JSON.parse(await readFile(root+'generic-analysis-qa-member.json'))
assert.equal(owner.workspace,ws)
assert.equal(member.workspace,ws)
process.umask(0o077)
await mkdir(root+'catalog-qa',{recursive:true,mode:0o700})
const browser=await chromium.launch({headless:true,...(process.env.CHROME_EXECUTABLE ? {executablePath:process.env.CHROME_EXECUTABLE} : {})})
const prefix=base+'/api/workspaces/'+ws
const errors=[]
try {
 const admin=await browser.newContext({viewport:{width:1280,height:850},extraHTTPHeaders:{Origin:base}})
 const login=async(context,email,password)=>assert.ok((await context.request.post(base+'/api/auth/login',{data:{email,password}})).ok())
 await login(admin,owner.owner_email,owner.owner_password)
 const page=await admin.newPage()
 page.on('pageerror',e=>errors.push(e.name))
 const resp=await admin.request.get(prefix)
 assert.ok(resp.ok())
 const {tenant}=await resp.json()
 const agent=tenant.agentList.find(a=>a.state==='Active')
 assert.ok(agent)
 const url=base+'/#/'+ws+'/'
 await page.goto(url+'connections')
 const search=page.getByRole('searchbox')
 await search.fill('github')
 await page.getByRole('button',{name:/^GitHub \d+ tools/i}).click()
 await page.getByRole('button',{name:'Triggers',exact:true}).click()
 await page.locator('.catalog-operation').first().waitFor()
 await page.screenshot({path:root+'catalog-qa/connections-desktop.png'})
 const capabilities=async(kind,app)=>{
  const r=await admin.request.get(prefix+'/app-catalog?kind='+kind+'&app='+app)
  assert.equal(r.status(),200)
  return r.json()
 }
 for (const slug of ['github','outlook']) {
  const tools=await capabilities('tools',slug),triggers=await capabilities('triggers',slug)
  assert.ok(tools.items.length && triggers.items.length)
  assert.ok(tools.items.every(r=>r.slug.startsWith(slug.toUpperCase()+'_')))
 }
 await page.goto(url+'agents/'+agent.id+'/tools')
 await search.fill('outlook')
 await page.getByRole('button',{name:/^Outlook \d+ tools/i}).click()
 await page.getByRole('button',{name:'Triggers',exact:true}).click()
 const button=page.locator('.catalog-operation button[aria-pressed="false"]').first()
 const label=await button.getAttribute('aria-label')
 await button.click()
 await page.getByRole('button',{name:'Save draft',exact:true}).click()
 const picked=label.replace(/^Select /,'')
 const remove=page.getByRole('button',{name:'Remove selection '+picked,exact:true})
 await page.reload()
 await remove.waitFor()
 await remove.click()
 await page.getByRole('button',{name:'Save draft',exact:true}).click()
 await page.goto(url+'chat/'+agent.id)
 await page.getByRole('button',{name:'Browse apps',exact:true}).click()
 await search.fill('tavily')
 await page.getByRole('button',{name:/^Tavily \d+ tools/i}).click()
 await page.getByRole('button',{name:'Connect app',exact:true}).waitFor()
 await page.locator('.catalog-operation').first().waitFor()
 await page.setViewportSize({width:390,height:844})
 await page.screenshot({path:root+'catalog-qa/chat-mobile.png'})
 assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1))
 const user=await browser.newContext({extraHTTPHeaders:{Origin:base}})
 await login(user,member.email,member.password)
 assert.equal((await user.request.get(prefix+'/app-catalog?kind=apps&search=tavily')).status(),200)
 assert.equal((await user.request.post(prefix+'/app-connections/tavily/link',{data:{}})).status(),403)
 assert.deepEqual((await (await user.request.get(prefix+'/app-connections')).json()).items,[])
 assert.equal((await user.request.get(base+'/api/workspaces/no-such-tenant/app-catalog?kind=apps')).status(),404)
 console.log('PASS live dynamic tool and trigger discovery, persisted agent selection, chat catalog, desktop/mobile layout and workspace permissions')
 if(process.env.SYDEKYKS_CATALOG_LINK_QA==='1'){
  const existing=(await (await admin.request.get(prefix+'/app-connections')).json()).items
  for(const app of ['hackernews','tavily','github']){
   assert.ok(!existing.some(i=>i.slug===app),'QA will only create new workspace bindings')
   const path=prefix+'/app-connections/'+app+'/'
   const post=action=>admin.request.post(path+action,{data:{}})
   const link=await post('link')
   const payload=await link.json()
   assert.equal(link.status(),200,app+': '+(payload.error??'could not create connection'))
   try {
    if(app==='hackernews') assert.equal(payload.status,'ACTIVE')
    else {
     assert.equal(new URL(payload.redirectUrl).hostname,'connect.composio.dev')
     assert.equal(payload.status,'INITIATED')
    }
    assert.equal((await post('link')).status(),409)
    assert.ok((await post('status')).ok())
   } finally {assert.equal((await post('revoke')).status(),200,'Failed to remove QA binding for '+app)}
   console.log('PASS connection lifecycle:',app)
  }
 }
 assert.deepEqual(errors,[])
} finally {await browser.close()}

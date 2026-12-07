/* Run against a fresh isolated database and capture mailbox. Never targets a public host. */
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const crypto = require('node:crypto')
const path = require('node:path')
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright')
const origin = 'https://onboarding.test'
const mailFile = process.env.ONBOARDING_QA_MAIL_FILE
const output = process.env.ONBOARDING_QA_OUTPUT
const port = Number(process.env.ONBOARDING_QA_PORT)
assert(mailFile && output && Number.isInteger(port) && port > 0)

async function main() {
  const browser = await chromium.launch({executablePath:process.env.CHROME_EXECUTABLE})
  async function fresh(width) {
    const context = await browser.newContext({viewport:{width,height:900},reducedMotion:'reduce'})
    await context.route('**/*',async route=>{
      const url = new URL(route.request().url())
      if (url.origin !== origin) return route.abort()
      const headers = await route.request().allHeaders()
      const response = await route.fetch({url:'http://127.0.0.1:'+port+url.pathname+url.search,headers,maxRedirects:0})
      return route.fulfill({response})
    })
    return context.newPage()
  }
  async function api(page,endpoint,body) {
    return page.evaluate(async ({endpoint,body})=>{
      const res = await fetch('/api'+endpoint,body===undefined?{}:{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(body)})
      return {code:res.status,data:await res.json()}
    },{endpoint,body})
  }
  async function capturedLink() {
    for(let i=0;i<80;i++) {
      try {const s=(await fs.readFile(mailFile,'utf8')).trim(); if(s.startsWith(origin+'/activate#')) return s} catch {}
      await new Promise(r=>setTimeout(r,250))
    }
    throw new Error('Verification email was not captured')
  }
  try {
    const founder=await fresh(1365)
    await founder.goto(origin+'/sign-in')
    await founder.getByRole('link',{name:'Create the first administrator account'}).click()
    await founder.screenshot({path:path.join(output,'01-founder-signup.png')})
    await founder.getByLabel('Work email').fill('founder@onboarding.example')
    await founder.getByRole('button',{name:'Email me a setup link'}).click()
    await founder.getByRole('heading',{name:'Check your email'}).waitFor()
    const firstLink=await capturedLink()
    await founder.goto(firstLink)
    await founder.getByLabel('Your name').fill('Founder QA')
    await founder.getByLabel('Your workspace').fill('Founder Studio')
    const pw=crypto.randomBytes(24).toString('hex')
    await founder.getByLabel('Password').fill(pw)
    await founder.getByRole('button',{name:'Create account and workspace'}).click()
    await founder.waitForURL(/\/home$/)
    const founderSession=(await api(founder,'/session')).data
    assert.equal(founderSession.platformAdmin,true)
    assert.equal(founderSession.workspaces.length,1)
    assert.equal((await api(founder,'/onboarding/status')).data.setupAvailable,false)
    assert.equal((await api(founder,'/onboarding/activate',{token:new URL(firstLink).hash.slice(1),password:pw})).code,400)
    await founder.getByRole('link',{name:'Platform admin'}).click()
    await founder.getByRole('link',{name:'My Sydekyks'}).click()
    await founder.getByRole('button',{name:'Create agent'}).waitFor()
    await founder.getByRole('link',{name:'Platform admin'}).click()
    await founder.getByRole('button',{name:'Add tenant'}).click()
    await founder.getByLabel('Workspace name').fill('Client Studio')
    await founder.getByLabel('Owner name').fill('Client owner')
    await founder.getByLabel('Owner email').fill('owner@onboarding.example')
    await founder.getByLabel('Opening Credits').fill('12.34')
    const created=founder.waitForRequest(r=>r.method()==='POST'&&r.url().endsWith('/api/platform/workspaces'))
    await founder.getByRole('button',{name:'Create tenant'}).click()
    const creation=(await created).postDataJSON()
    const invite=await founder.getByLabel('Private owner invitation').inputValue()
    assert.equal((await api(founder,'/platform/workspaces',creation)).code,200)
    const listing=(await api(founder,'/platform/workspaces')).data.items
    assert.equal(listing.length,2)
    const client=listing.find(w=>w.name==='Client Studio')
    assert.equal(client.funded,1234)
    assert.equal((await api(founder,'/platform/workspaces',{...creation,units:999})).code,409)
    const founderRow=founder.locator('.platform-row').filter({hasText:'Founder Studio'})
    await founderRow.getByRole('button',{name:'Add Credits'}).click()
    await founder.getByLabel('Credits to add').fill('1.50')
    await founder.getByLabel('Reason').fill('Internal QA')
    const funded=founder.waitForRequest(r=>r.url().endsWith('/api/platform/funding'))
    await founder.getByRole('button',{name:'Confirm grant'}).click()
    await founder.getByText('Credits added to Founder Studio.').waitFor()
    assert.equal((await api(founder,'/platform/funding',(await funded).postDataJSON())).code,200)
    assert.equal((await api(founder,'/platform/workspaces')).data.items.find(w=>w.home).funded,150)
    await founder.screenshot({path:path.join(output,'02-platform-admin.png')})
    const owner=await fresh(390)
    await owner.goto(invite)
    await owner.getByRole('heading',{name:'Join Client Studio'}).waitFor()
    await owner.screenshot({path:path.join(output,'03-client-mobile.png')})
    await owner.getByLabel('Password').fill(crypto.randomBytes(24).toString('hex'))
    await owner.getByRole('button',{name:'Activate workspace'}).click()
    await owner.waitForURL(/\/home$/)
    const ownerSession=(await api(owner,'/session')).data
    assert.equal(ownerSession.platformAdmin,false)
    assert.deepEqual(ownerSession.workspaces.map(x=>x.id),[client.id])
    assert.equal((await api(owner,'/platform/workspaces')).code,403)
    assert.equal((await api(owner,'/platform/workspaces',creation)).code,403)
    assert.equal((await api(owner,'/platform/funding',{workspace:client.id,requestId:crypto.randomUUID(),units:50,reason:'Unauthorized QA'})).code,403)
    assert([403,404].includes((await api(owner,'/workspaces/'+founderSession.workspaces[0].id)).code))
    assert([403,404].includes((await api(founder,'/workspaces/'+client.id)).code))
    assert.equal((await api(owner,'/onboarding/link',{token:new URL(invite).hash.slice(1)})).code,400)
    assert.equal((await api(founder,'/platform/workspaces')).data.items.find(w=>w.id===client.id).pending,false)
    await founder.setViewportSize({width:390,height:844})
    await founder.screenshot({path:path.join(output,'04-platform-admin-mobile.png')})
    assert(await founder.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1))
    await api(founder,'/auth/logout',{})
    await founder.goto(origin+'/sign-in')
    assert.equal(await founder.getByRole('link',{name:'Create the first administrator account'}).count(),0)
    await founder.getByLabel('Email address').fill('founder@onboarding.example')
    await founder.getByLabel('Password').fill(pw)
    await founder.getByRole('button',{name:'Sign in',exact:true}).click()
    await founder.waitForURL(/\/home$/)
    assert.equal((await api(founder,'/session')).data.platformAdmin,true)
    console.log('PASS captured TLS email, first signup, personal workspace, separate tenant invitation, mobile activation, grants, retries, role and membership boundaries, returning sign-in.')
  } finally {await browser.close()}
}
main().catch(e=>{ console.error(String(e.message).replace(/\/activate#[\w.-]+/g,'/activate#[private]'));process.exitCode=1 })

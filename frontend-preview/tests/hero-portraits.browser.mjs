import assert from 'node:assert/strict'
import { mkdir, readFile } from 'node:fs/promises'

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || 'playwright')
const base = 'http://127.0.0.1:4181'
const workspace = 'generic-analysis-qa'
const privateFiles = new URL('../../../../output/private/platform-alpha/', import.meta.url)
const owner = JSON.parse(await readFile(new URL('generic-analysis-qa-owner.json', privateFiles)))
assert.equal(owner.workspace, workspace)
const portraits = JSON.parse(await readFile(new URL('../../alpha-server/hero-portraits.json', import.meta.url)))
assert.equal(Object.keys(portraits).length, 50)
process.umask(0o077)
const captures = new URL('portrait-qa/', privateFiles)
await mkdir(captures, { recursive: true, mode: 0o700 })
const browser = await chromium.launch({ executablePath: process.env.CHROME_EXECUTABLE })
try {
  for (const [device, width, height] of [['desktop', 1280, 850], ['phone', 390, 844]]) {
    const context = await browser.newContext({ viewport: { width, height } })
    const login = await context.request.post(base + '/api/auth/login', {
      data: { email: owner.owner_email, password: owner.owner_password },
    })
    assert.ok(login.ok())
    const view = await context.request.get(base + '/api/workspaces/' + workspace)
    assert.ok(view.ok())
    const { tenant } = await view.json()
    const agent = tenant.agentList.find(item => item.state === 'Active')
    assert.ok(agent)
    const page = await context.newPage()
    const errors = []
    page.on('pageerror', err => errors.push(err.name))
    await page.goto(base + '/#/' + workspace + '/agents/' + agent.id + '/instructions')
    const choose = page.getByRole('button', { name: 'Choose portrait' })
    await choose.click()
    const dialog = page.getByRole('dialog', { name: 'Choose a hero portrait' })
    const radios = dialog.getByRole('radio')
    assert.equal(await radios.count(), 50)
    assert.deepEqual(await radios.evaluateAll(inputs => inputs.map(input => input.value)), Object.keys(portraits))
    assert.ok(await dialog.locator('input:checked').evaluate(input => input === document.activeElement))
    assert.ok(await dialog.locator('.portrait-option img').evaluateAll(async images => {
      await Promise.all(images.map(image => { image.loading = 'eager'; return image.decode() }))
      return images.every(image => image.naturalWidth > 0)
    }))
    const bounds = await dialog.boundingBox()
    assert.ok(bounds && bounds.x >= 0 && bounds.y >= 0 && bounds.x + bounds.width <= width && bounds.y + bounds.height <= height)
    await dialog.screenshot({ path: new URL(device + '.png', captures).pathname })
    const initial = await dialog.locator('input:checked').inputValue()
    await page.keyboard.press('ArrowDown')
    assert.notEqual(await dialog.locator('input:checked').inputValue(), initial)
    await page.keyboard.press('Escape')
    assert.equal(await dialog.count(), 0)
    assert.equal(await page.locator('.portrait-current strong').textContent(), portraits[initial])
    await choose.click()
    const next = initial === 'marlin' ? 'ember' : 'marlin'
    await dialog.locator('label').filter({ hasText: portraits[next] }).click()
    await dialog.getByRole('button', { name: 'Use portrait' }).click()
    assert.equal(await page.locator('.portrait-current strong').textContent(), portraits[next])
    assert.ok((await page.locator('.detail-hero .agent-avatar img').getAttribute('src')).endsWith(next + '-portrait.webp'))
    assert.deepEqual(errors, [])
    await context.close()
    console.log('PASS', device, 'all 50 portraits, keyboard selection, cancel and apply')
  }
} finally {
  await browser.close()
}

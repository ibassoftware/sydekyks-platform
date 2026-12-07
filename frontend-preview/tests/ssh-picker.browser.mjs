import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || 'playwright')
const { base, workspace, agent, login } = JSON.parse(await readFile(process.argv[2]))
assert.match(base, /^http:\/\/127\.0\.0\.1:\d+$/)
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROME_EXECUTABLE ? { executablePath: process.env.CHROME_EXECUTABLE } : {}),
})
try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  const response = await context.request.post(base + '/api/auth/login', {
    headers: { Origin: base }, data: { email: login.email, password: login.password },
  })
  assert.ok(response.ok())
  const page = await context.newPage()
  page.setDefaultTimeout(10_000)
  const errors = []
  page.on('pageerror', error => errors.push(error.name))
  await page.route('**/app-catalog?*', route => {
    const params = new URL(route.request().url()).searchParams
    const search = params.get('search')?.toLowerCase() || ''
    const apps = params.get('kind') === 'apps' && 'github'.includes(search)
    return route.fulfill({ json: { items: apps ? [{ slug: 'github', name: 'GitHub', tools: 1 }] : [], next: null } })
  })
  const url = base + '/#/' + workspace + '/agents/' + agent + '/tools'
  await page.goto(url)
  const picker = page.getByRole('region', { name: 'Tool picker' })
  await picker.getByRole('button', { name: /GitHub/ }).waitFor()
  await picker.getByRole('button', { name: /SSH Built in/ }).waitFor()
  await picker.getByRole('searchbox').fill('odoo backup')
  const ssh = picker.getByRole('button', { name: /SSH Built in/ })
  await ssh.click()
  await picker.getByRole('button', { name: 'Selected', exact: true }).waitFor()
  assert.equal(await picker.getByRole('combobox', { name: /^Odoo server/ }).evaluate(select => select.selectedOptions[0].textContent), 'QA Odoo')
  assert.equal(await picker.getByRole('combobox', { name: /^Backup storage/ }).evaluate(select => select.selectedOptions[0].textContent), 'QA Storage')
  await picker.getByRole('button', { name: 'Add SSH connection' }).click()
  await picker.getByLabel('SSH password', { exact: true }).waitFor()
  await picker.getByLabel('Authentication').selectOption('key')
  await picker.getByLabel('Private key', { exact: true }).waitFor()
  await picker.getByLabel('Key passphrase (optional)').waitFor()
  await picker.getByLabel('Use this connection for').selectOption('storage')
  await picker.getByLabel('Backup storage directory').waitFor()
  assert.equal(await picker.getByLabel('Odoo database', { exact: true }).count(), 0)
  if (process.env.SYDEKYKS_SSH_QA_SCREENSHOTS) {
    await page.screenshot({ path: process.env.SYDEKYKS_SSH_QA_SCREENSHOTS + '/ssh-desktop.png', fullPage: true })
  }
  await page.setViewportSize({ width: 390, height: 850 })
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1))
  if (process.env.SYDEKYKS_SSH_QA_SCREENSHOTS) {
    await page.screenshot({ path: process.env.SYDEKYKS_SSH_QA_SCREENSHOTS + '/ssh-mobile.png', fullPage: true })
  }
  await picker.getByRole('button', { name: 'Cancel', exact: true }).click()
  await picker.getByRole('button', { name: 'All tools' }).click()
  await picker.getByRole('button', { name: /SSH Built in/ }).waitFor()
  assert.deepEqual(errors, [])
  console.log('PASS shared tool picker, published SSH selection and both auth forms in desktop/mobile Chrome')
} finally {
  await browser.close()
}

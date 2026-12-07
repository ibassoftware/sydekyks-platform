import assert from 'node:assert/strict'
import { test } from 'node:test'
import { balance, noCharge, runCharge, sandboxCredits, total, usageCredits } from '../src/domain.ts'

test('the receipt shows fractional rated usage only for confirmed sandbox executions', () => {
  const price = { retailMicrousd: 200, retailMicrousdPerCredit: 300000, executed: true }
  assert.equal(sandboxCredits(), 0)
  assert.equal(sandboxCredits([{}, { sandboxPrice: { ...price, executed: false } }]), 0)
  assert.equal(sandboxCredits([{ sandboxPrice: price }, { sandboxPrice: price }]), 400 / 300000)
})

test('the execution minimum applies once to the entire run', () => {
  for (const [llm, tools, expected] of [[0, 0, 1], [24, 0, 24], [0, 16, 16], [24, 16, 40]]) {
    const charge = runCharge(llm, tools)
    assert.equal(total(charge), expected)
    assert.equal(charge.execution, llm + tools === 0 ? 1 : 0)
  }
})

test('settling a reserved send moves units from committed to used without spending them twice', () => {
  const run = { charge: runCharge(24, 6), hold: 10 }
  const workspace = { funded: 100, openingCharges: noCharge, runs: [run] }
  const before = balance(workspace)
  assert.equal(before.available, 60)
  assert.equal(before.used, 30)
  assert.equal(before.committed, 10)

  run.charge = runCharge(24, 16)
  run.hold = 0
  const after = balance(workspace)
  assert.equal(after.available, before.available)
  assert.equal(after.used, 40)
  assert.equal(after.committed, 0)
})

test('three decimals distinguish small positive usage from zero', () => {
  assert.equal(usageCredits(0), '0.000')
  assert.equal(usageCredits(1 / 1500), '<0.001')
  assert.equal(usageCredits(6 / 1500), '0.004')
})

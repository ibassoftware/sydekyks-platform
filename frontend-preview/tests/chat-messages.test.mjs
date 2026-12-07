import assert from 'node:assert/strict'
import { test } from 'node:test'
import { messageFiles } from '../src/chatMessages.ts'

test('legacy downloads require a unique generation window and exact message IDs take precedence', () => {
  const at = seconds => new Date(1700000000000 + seconds * 1000).toISOString()
  const makeRun = (start, end) => ({ analysisSteps: [
    {tool:'Remote Python', status:'Completed', startedAt:at(start), elapsedMs:1000, files:['report.csv']},
    {tool:'Model', status:'Completed', startedAt:at(end), elapsedMs:1000},
  ] })
  const file = (id, time) => ({id, name:'report.csv', kind:'result', size:12, createdAt:at(time)})
  const runs = new Map([['r1',makeRun(0,5)],['r2',makeRun(3,8)]])
  const first = file('a',2), second = file('b',7), ambiguous = file('c',4), explicit = file('d',2)
  const messages = [
    {id:'1',author:'agent',runId:'r1'},
    {id:'2',author:'agent',runId:'r2'},
    {id:'3',author:'agent',requestId:'req',attachments:[explicit]},
  ]
  const byMessage = messageFiles(messages,runs,[first,second,ambiguous,explicit])
  assert.deepEqual([...byMessage.values()],[[first],[second],[explicit]])
})

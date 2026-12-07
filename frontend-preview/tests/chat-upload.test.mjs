import assert from 'node:assert/strict'
import { test } from 'node:test'
import { prepareChatUpload } from '../src/chatUpload.ts'

test('a transcript with an unfamiliar extension keeps its bytes and downloads as plain text', async () => {
  const body = '\uFEFFWEBVTT\r\n\r\n00:00.000 --> 00:01.750\r\nHéllo\t世界'
  const original = new File([body], 'transcript.vtt', {type:'text/vtt'})
  const file = await prepareChatUpload(original)
  assert.equal(file.name,'transcript.vtt.txt')
  assert.equal(file.type,'text/plain')
  assert.deepEqual(await file.arrayBuffer(),await original.arrayBuffer())
  assert.equal((await prepareChatUpload(new File(['meeting note'],'minutes'))).name,'minutes.txt')
})

test('recognized file names and bytes are preserved', async () => {
  const file = new File([new Uint8Array([0x50,0x4b,0x03,0x04])],'Quarterly.XLSX')
  assert.equal(await prepareChatUpload(file),file)
})

test('unsupported binary data is rejected before an upload grant can be requested', async () => {
  for (const bytes of [[0xc3,0x28], [0,0x3f], [0x50,0x4b,0x03,0x04], [0x7f], [0xc2,0x85]]) {
    await assert.rejects(prepareChatUpload(new File([new Uint8Array(bytes)], 'sample.bin')), /UTF-8 text file/)
  }
})

test('unsafe and oversized names and empty files are rejected', async () => {
  for (const name of ['.hidden', '../report.txt','report\\file.vtt','report\u202evtt','meeting\u2068.pdf','😀'.repeat(34)+'.vtt',' ']) {
    await assert.rejects(prepareChatUpload(new File(['hello'], name)), /plain filename/)
  }
  await assert.rejects(prepareChatUpload(new File([], 'empty')), /between 1 byte and 8 MB/)
})

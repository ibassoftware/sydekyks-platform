import type { ChatFile } from './ChatFiles'
import type { ChatAttachment, Message, Run } from './domain'

// Older receipts captured the output name before registering the file. Only a unique
// match between that step and the following step can establish which reply produced it.
export function messageFiles(messages: Message[], runs: Map<string, Run>, files: ChatFile[]) {
  const byMessage = new Map<string, ChatAttachment[]>()
  const linked = new Set<string>()
  const legacy: { messageId: string; name: string; from: number; until: number }[] = []
  for (const message of messages) {
    const attached = message.attachments ?? []
    byMessage.set(message.id, [...attached])
    for (const file of attached) linked.add(file.id)
    if (message.author !== 'agent' || !message.runId || message.requestId || attached.length) continue
    const steps = runs.get(message.runId)?.analysisSteps ?? []
    for (const [index, step] of steps.entries()) {
      if (step.tool !== 'Remote Python' || step.status !== 'Completed' || !step.files?.length ||
          step.resultFile || step.files.length <= (step.fileIds?.length ?? 0)) continue
      const from = Date.parse(step.startedAt ?? '') + step.elapsedMs
      const until = Date.parse(steps[index + 1]?.startedAt ?? '')
      if (Number.isFinite(from) && Number.isFinite(until)) {
        legacy.push({ messageId: message.id, name: step.files[0], from, until })
      }
    }
  }
  for (const file of files) {
    if (linked.has(file.id) || file.kind !== 'result' || !file.createdAt) continue
    const created = Date.parse(file.createdAt)
    const matches = legacy.filter(s => s.name === file.name && created >= s.from && created <= s.until)
    if (matches.length === 1) byMessage.get(matches[0].messageId)?.push(file)
  }
  return byMessage
}

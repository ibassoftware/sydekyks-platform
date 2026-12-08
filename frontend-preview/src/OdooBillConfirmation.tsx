import { useEffect, useState } from 'react'
import { api } from './api'
import { useSingleFlight } from './interactions'
import { Button, Notice } from './ui'

type Action = {
  status: 'pending' | 'processing' | 'completed' | 'incomplete'
  draft: {
    supplier: string
    reference: string
    date: string
    description: string
    amountMinor: number
    glCode: string
    glName: string
    purchase?: { number: string; received: number; invoiced: number; url: string } | null
  }
  receipt?: { recordId: number; url: string }
}

const php = new Intl.NumberFormat('en-PH', { style: 'currency', currency: 'PHP' })

export function OdooBillConfirmation({ workspace, runId }: { workspace: string; runId: string }) {
  const endpoint = '/workspaces/' + encodeURIComponent(workspace) + '/odoo-bills/' + encodeURIComponent(runId)
  const [action, setAction] = useState<Action>()
  const [error, setError] = useState('')
  const [reload, setReload] = useState(0)
  const flight = useSingleFlight()

  useEffect(() => {
    const controller = new AbortController()
    api<Action>(endpoint, undefined, controller.signal).then(result => {
      if (!controller.signal.aborted) setAction(result)
    }).catch(reason => {
      if (!controller.signal.aborted) setError(reason instanceof Error ? reason.message : 'Could not load the iBAS bill.')
    })
    return () => controller.abort()
  }, [endpoint, reload])

  const refresh = () => {
    setError('')
    setReload(value => value + 1)
  }

  const confirm = () => void flight.run(async () => {
    setError('')
    try {
      setAction(await api<Action>(endpoint + '/confirm', {}))
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : 'Could not check the iBAS bill.')
    }
  })

  return <section className="catalog-operation" aria-label="iBAS draft vendor bill">
    <h4>Draft vendor bill</h4>
    {!action && !error && <p role="status">Loading bill details…</p>}
    {error && <Notice tone="red">{error} <Button disabled={flight.busy} onClick={refresh}>Check status</Button></Notice>}
    {action && <div className="setting-row">
      <div>
        <strong>{action.draft.supplier}</strong>
        <p>{action.draft.reference} · {action.draft.date}</p>
        <p>{action.draft.description} · {php.format(action.draft.amountMinor / 100)}</p>
        {action.draft.purchase ? <p>
          Matched <a href={action.draft.purchase.url} target="_blank" rel="noopener noreferrer">{action.draft.purchase.number}</a>
          {' · '}{action.draft.purchase.received} received · {action.draft.purchase.invoiced} billed before this draft
        </p> : <p>Non-PO bill</p>}
        <small>GL {action.draft.glCode} · {action.draft.glName} · No tax</small>
      </div>
    </div>}
    {action?.status === 'pending' &&
      <Button variant="primary" disabled={flight.busy || Boolean(error)} onClick={confirm}>{flight.busy ? 'Saving…' : 'Confirm and save draft'}</Button>}
    {action?.status === 'processing' && <p role="status">iBAS is saving this draft. <Button disabled={flight.busy} onClick={refresh}>Check status</Button></p>}
    {action?.status === 'incomplete' && <Notice tone="red">Check iBAS for this invoice reference before resubmitting.</Notice>}
    {action?.status === 'completed' && action.receipt && <p role="status">Draft saved. <a href={action.receipt.url} target="_blank" rel="noopener noreferrer">Open in iBAS</a></p>}
  </section>
}

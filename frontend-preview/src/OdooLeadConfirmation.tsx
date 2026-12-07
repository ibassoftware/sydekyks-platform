import { useEffect, useState } from 'react'
import { api } from './api'
import { useSingleFlight } from './interactions'
import { Button, Notice } from './ui'

type Lead = { company: string; title: string; fit: string; contact?: string; email?: string }
type Receipt = { company: string; recordId: number; url: string; existing: boolean }
type Action = { status: 'pending' | 'processing' | 'completed' | 'incomplete'; leads: Lead[]; receipts: Receipt[] }

export function OdooLeadConfirmation({ workspace, runId }: { workspace: string; runId: string }) {
  const endpoint = '/workspaces/' + encodeURIComponent(workspace) + '/odoo-leads/' + encodeURIComponent(runId)
  const [action, setAction] = useState<Action>()
  const [error, setError] = useState('')
  const [reload, setReload] = useState(0)
  const flight = useSingleFlight()
  useEffect(() => {
    const controller = new AbortController()
    api<Action>(endpoint, undefined, controller.signal).then(result => {
      if (!controller.signal.aborted) setAction(result)
    }).catch(reason => {
      if (!controller.signal.aborted) setError(reason instanceof Error ? reason.message : 'Could not load the iBAS leads.')
    })
    return () => controller.abort()
  }, [endpoint, reload])

  const confirm = () => void flight.run(async () => {
    setError('')
    try {
      const result = await api<Action>(endpoint + '/confirm', {})
      setAction(result)
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : 'Could not check the iBAS lead save.')
      setReload(value => value + 1)
    }
  })

  return <section className="catalog-operation" aria-label="iBAS lead confirmation">
    <h4>Save selected leads to iBAS</h4>
    {!action && !error && <p role="status">Loading the selected leads…</p>}
    {error && <Notice tone="red">{error} <Button disabled={flight.busy} onClick={() => {setError(''); setReload(value => value + 1)}}>Check status</Button></Notice>}
    {action?.status === 'pending' && <>
      {action.leads.map(lead => <div className="setting-row" key={lead.company}>
        <div><strong>{lead.company}</strong><p>{lead.title} · {lead.fit}</p>
        {(lead.contact || lead.email) && <small>{[lead.contact, lead.email].filter(Boolean).join(' · ')}</small>}</div>
      </div>)}
      <Button variant="primary" disabled={flight.busy || Boolean(error)} onClick={confirm}>{flight.busy ? 'Saving…' : 'Confirm and save ' + action.leads.length + (action.leads.length === 1 ? ' lead' : ' leads')}</Button>
    </>}
    {action?.status === 'processing' && <p role="status">iBAS is processing this batch. <Button disabled={flight.busy} onClick={() => {setError(''); setReload(value => value + 1)}}>Check status</Button></p>}
    {action?.status === 'incomplete' && <Notice tone="red">The batch needs verification. Open the confirmed records below and check iBAS for the remaining leads before resubmitting.</Notice>}
    {action?.status === 'completed' && <p role="status">All selected leads are available in iBAS.</p>}
    {action?.receipts.map(receipt => <div className="setting-row" key={receipt.company}>
      <div><strong>{receipt.company}</strong><p>{receipt.existing ? 'Existing CRM record' : 'Created lead'} {receipt.recordId}</p></div>
      <a href={receipt.url} target="_blank" rel="noopener noreferrer">Open in iBAS</a>
    </div>)}
  </section>
}

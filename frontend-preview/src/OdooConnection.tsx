import { useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import { api } from './api'
import { useSingleFlight } from './interactions'
import { Button, Field, Notice } from './ui'

type Connection = { connected: boolean; origin?: string; revision?: string }
type Props = { base: string; connected: boolean; canManage: boolean; onChange: () => void }

export function OdooConnection({ base, connected, canManage, onChange }: Props) {
  const endpoint = base + '/odoo-connection'
  const [current, setCurrent] = useState<Connection>()
  const [feedback, setFeedback] = useState('')
  const [error, setError] = useState('')
  const [edit, setEdit] = useState(false)
  const [confirm, setConfirm] = useState(false)
  const [reload, setReload] = useState(0)
  const flight = useSingleFlight()
  useEffect(() => {
    if (!canManage) return
    const controller = new AbortController()
    api<Connection>(endpoint, undefined, controller.signal).then(result => {
      if (!controller.signal.aborted) setCurrent(result)
    }).catch(reason => {
      if (!controller.signal.aborted) setError(reason instanceof Error ? reason.message : 'Could not load the iBAS connection.')
    })
    return () => controller.abort()
  }, [canManage, endpoint, reload])

  if (!canManage) return <div className="catalog-account"><div><strong>Workspace connection</strong>
    <p>{connected ? 'Connected. The workspace owner grants access to individual tools.' : 'Ask a workspace owner to connect iBAS.'}</p>
  </div></div>

  const save = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    const form = event.currentTarget
    const data = new FormData(form)
    void flight.run(async () => {
      setError('')
      setFeedback('')
      try {
        const result = await api<Connection>(endpoint, {
          origin: String(data.get('origin') ?? '').trim(),
          credentials: {
            database: String(data.get('database') ?? '').trim(),
            username: String(data.get('username') ?? '').trim(),
            password: String(data.get('password') ?? ''),
          },
          revision: current?.revision,
        })
        form.reset()
        setCurrent(result)
        setEdit(false)
        setFeedback('iBAS 11 connected and verified.')
        onChange()
      } catch (reason) {
        setError(reason instanceof Error ? reason.message : 'Could not connect to iBAS.')
      } finally {
        const password = form.elements.namedItem('password')
        if (password instanceof HTMLInputElement) password.value = ''
      }
    })
  }
  const manage = (action: 'test' | 'disconnect') => void flight.run(async () => {
    if (!current?.revision) return
    setError('')
    setFeedback('')
    try {
      const result = await api<Connection>(endpoint + '/' + action, { revision: current.revision })
      setCurrent(result)
      setConfirm(false)
      setFeedback(action === 'test' ? 'iBAS connection verified.' : 'iBAS disconnected.')
      onChange()
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : 'Could not update the iBAS connection.')
    }
  })

  return <div className="form-stack">
    {error && <Notice tone="red">{error}{!current && <Button onClick={() => {setError(''); setReload(value => value + 1)}}>Retry</Button>}</Notice>}
    {feedback && <p role="status">{feedback}</p>}
    {!current && !error && <p role="status" className="muted">Loading iBAS connection…</p>}
    {current && <>
      <div className="catalog-account">
        <div><strong>Workspace connection</strong><p>{current.connected ? current.origin : 'iBAS is disconnected.'}</p></div>
        {!edit && !confirm && <div className="actions">
          <Button variant={current.connected ? 'ghost' : 'primary'} disabled={flight.busy} onClick={() => {setEdit(true); setFeedback(''); setError('')}}>{current.revision ? 'Replace credentials' : 'Connect iBAS'}</Button>
          {current.connected && <Button disabled={flight.busy} onClick={() => manage('test')}>Test connection</Button>}
          {current.revision && <Button variant="ghost" disabled={flight.busy} onClick={() => setConfirm(true)}>Disconnect</Button>}
        </div>}
      </div>
      {confirm && <Notice>Disconnect iBAS from this workspace?
        <div className="actions"><Button disabled={flight.busy} onClick={() => manage('disconnect')}>Confirm disconnect</Button>
          <Button variant="ghost" disabled={flight.busy} onClick={() => setConfirm(false)}>Cancel</Button></div>
      </Notice>}
      {edit && <form className="form-stack" onSubmit={save}>
        <div className="form-grid">
          <Field label="Approved iBAS server URL"><input name="origin" type="url" required maxLength={260} defaultValue={current.origin} placeholder="https://ibas.example.com"/></Field>
          <Field label="Database"><input name="database" required maxLength={63} spellCheck={false}/></Field>
          <Field label="Integration login"><input name="username" required maxLength={254} autoComplete="off" spellCheck={false}/></Field>
          <Field label="Integration password"><input name="password" type="password" required maxLength={1024} autoComplete="new-password"/></Field>
        </div>
        <div className="actions"><Button type="submit" variant="primary" disabled={flight.busy}>{flight.busy ? 'Verifying…' : 'Verify and connect'}</Button>
          <Button variant="ghost" disabled={flight.busy} onClick={() => setEdit(false)}>Cancel</Button></div>
      </form>}
    </>}
  </div>
}

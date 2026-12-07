import { useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import { ArrowLeft, Plus, Terminal } from 'lucide-react'
import { api } from './api'
import type { SshGrant } from './domain'
import { useSingleFlight } from './interactions'
import { Button, Field, Notice } from './ui'

type Purpose = 'odoo' | 'storage'
type Method = 'password' | 'key'
type SshConnection = { id: string; name: string; purpose: Purpose }

function ConnectionForm({endpoint, saved, close}: {
  endpoint: string; saved: (item: SshConnection) => void; close: () => void
}) {
  const [purpose, setPurpose] = useState<Purpose>('odoo')
  const [method, setMethod] = useState<Method>('password')
  const [error, setError] = useState('')
  const flight = useSingleFlight()
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const form = new FormData(event.currentTarget)
    const value = (key: string) => String(form.get(key) ?? '')
    void flight.run(async () => {
      setError('')
      try {
        const credentials = method === 'password'
          ? { method, password: value('password') }
          : { method, privateKey: value('privateKey').replace(/\r\n/g, '\n'), passphrase: value('passphrase') }
        const target = purpose === 'odoo'
          ? { purpose, database: value('database').trim(), filestorePath: value('filestorePath').trim() }
          : { purpose, directory: value('directory').trim() }
        saved(await api<SshConnection>(endpoint, { name: value('name').trim(), connection: {
          host: value('host').trim(), port: Number(value('port')), username: value('username').trim(),
          fingerprint: value('fingerprint').trim(), credentials, target,
        }}))
      } catch (reason) {
        setError(reason instanceof Error ? reason.message : 'Could not save this SSH connection.')
      }
    })
  }
  return <form className="form-stack" onSubmit={submit} autoComplete="off">
    <h3>Add SSH connection</h3>
    <div className="form-grid">
      <Field label="Connection name"><input name="name" required maxLength={100} /></Field>
      <Field label="Use this connection for"><select value={purpose} onChange={event => setPurpose(event.target.value as Purpose)}>
        <option value="odoo">Odoo server</option><option value="storage">Backup storage</option>
      </select></Field>
      <Field label="Host"><input name="host" required maxLength={253} spellCheck={false} /></Field>
      <Field label="Port"><input name="port" type="number" defaultValue={22} required min={1} max={65535} /></Field>
      <Field label="SSH username"><input name="username" required maxLength={64} autoComplete="off" /></Field>
      <Field label="Authentication"><select value={method} onChange={event => setMethod(event.target.value as Method)}>
        <option value="password">Password</option><option value="key">Private key</option>
      </select></Field>
    </div>
    <Field label="Trusted host fingerprint" hint="Use the SHA256 fingerprint supplied by the server administrator.">
      <input name="fingerprint" placeholder="SHA256:…" required maxLength={50} spellCheck={false} autoCapitalize="off" />
    </Field>
    {method === 'password' ? <Field label="SSH password"><input name="password" type="password" autoComplete="new-password" required maxLength={1024}/></Field> :
      <>
        <Field label="Private key"><textarea name="privateKey" rows={4} required maxLength={32768} spellCheck={false} autoComplete="off" /></Field>
        <Field label="Key passphrase (optional)"><input name="passphrase" type="password" autoComplete="new-password" maxLength={1024}/></Field>
      </>}
    {purpose === 'odoo' ?
      <div className="form-grid">
        <Field label="Odoo database"><input name="database" required maxLength={63} spellCheck={false} /></Field>
        <Field label="Odoo filestore path" hint="Enter the absolute path for this database’s filestore."><input name="filestorePath" required maxLength={1024} /></Field>
      </div> :
      <Field label="Backup storage directory" hint="Enter an existing absolute path writable by this SFTP account."><input name="directory" required maxLength={1024} /></Field>}
    {error && <Notice tone="red">{error}</Notice>}
    <div className="actions">
      <Button type="submit" variant="primary" disabled={flight.busy}>{flight.busy ? 'Verifying SSH…' : 'Verify and save'}</Button>
      <Button disabled={flight.busy} onClick={close}>Cancel</Button>
    </div>
  </form>
}

export function SshCatalog({base, grant, onGrant, close}: {
  base: string; grant?: SshGrant; onGrant?: (value?: SshGrant) => void; close: () => void
}) {
  const endpoint = base + '/ssh-connections'
  const [items, setItems] = useState<SshConnection[]>()
  const [error, setError] = useState('')
  const [retry, setRetry] = useState(0)
  const [adding, setAdding] = useState(false)
  const [remove, setRemove] = useState<SshConnection>()
  const [sourceId, setSourceId] = useState(grant?.sourceId ?? '')
  const [storageId, setStorageId] = useState(grant?.storageId ?? '')
  const flight = useSingleFlight()
  useEffect(() => {
    const controller = new AbortController()
    setError('')
    api<{items: SshConnection[]}>(endpoint, undefined, controller.signal)
      .then(result => { if (!controller.signal.aborted) setItems(result.items) })
      .catch(reason => { if (!controller.signal.aborted) setError(reason.message) })
    return () => controller.abort()
  }, [endpoint, retry])
  const sources = items?.filter(item => item.purpose === 'odoo') ?? []
  const storage = items?.filter(item => item.purpose === 'storage') ?? []
  const availableSource = sources.some(item => item.id === sourceId)
  const availableStorage = storage.some(item => item.id === storageId)
  const needsReplacement = grant && (!sources.some(item => item.id === grant.sourceId) || !storage.some(item => item.id === grant.storageId))
  const selected = availableSource && availableStorage && sourceId === grant?.sourceId && storageId === grant?.storageId
  const confirmRemove = (item: SshConnection) => void flight.run(async () => {
    setError('')
    try {
      await api(endpoint + '/' + encodeURIComponent(item.id) + '/remove', {})
      setItems(previous => previous?.filter(connection => connection.id !== item.id))
      if (item.id === sourceId) setSourceId('')
      if (item.id === storageId) setStorageId('')
      setRemove(undefined)
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : 'Could not remove this connection.')
    }
  })
  return <>
    <div><Button variant="ghost" disabled={adding || flight.busy} onClick={close}><ArrowLeft size={15}/>{onGrant ? 'All tools' : 'All connections'}</Button></div>
    <div className="panel-heading"><div className="catalog-app-heading">
      <span className="catalog-logo"><Terminal size={19} aria-hidden="true"/></span><h3>SSH</h3>
    </div><p>Back up an Odoo database and its filestore to approved SFTP storage.</p></div>
    {error && <Notice tone="red">{error} {!items && <Button onClick={() => setRetry(value => value + 1)}>Retry connections</Button>}</Notice>}
    {!items && !error && <p role="status" className="muted">Loading SSH connections…</p>}
    {items && <>
      {onGrant && <div className="catalog-operation">
        <h4>Odoo backup</h4>
        <p>Workspace owners can use this tool in chat, manual runs, and schedules after publishing the agent.</p>
        <div className="form-grid ssh-grant-fields">
          <Field label="Odoo server"><select value={availableSource ? sourceId : ''} onChange={event => setSourceId(event.target.value)}>
            <option value="">Choose an Odoo server</option>{sources.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
          </select></Field>
          <Field label="Backup storage"><select value={availableStorage ? storageId : ''} onChange={event => setStorageId(event.target.value)}>
            <option value="">Choose backup storage</option>{storage.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
          </select></Field>
        </div>
        {needsReplacement && <Notice tone="red">A selected connection was removed. Select a replacement and publish the agent.</Notice>}
        <div className="actions">
          <Button variant="primary" disabled={!availableSource || !availableStorage || selected} onClick={() => onGrant({sourceId, storageId})}>{selected ? 'Selected' : 'Select SSH tool'}</Button>
          {grant && <Button onClick={() => onGrant(undefined)}>Remove SSH tool</Button>}
        </div>
      </div>}
      <div>
        <h3>SSH connections</h3>
        {!items.length && <p className="muted">Add an Odoo server and a backup storage connection to get started.</p>}
        {items.map(item => <div className="setting-row" key={item.id}><div>
          <strong>{item.name}</strong><p>{item.purpose === 'odoo' ? 'Odoo server' : 'Backup storage'}</p>
        </div><Button variant="ghost" disabled={flight.busy || Boolean(remove)} onClick={() => setRemove(item)} aria-label={'Remove ' + item.name}>Remove</Button></div>)}
      </div>
      {remove && <Notice tone="blue">Remove {remove.name}? Agents using it will need a replacement.
        <div className="actions">
          <Button variant="danger" disabled={flight.busy} onClick={() => confirmRemove(remove)}>{flight.busy ? 'Removing…' : 'Remove connection'}</Button>
          <Button disabled={flight.busy} onClick={() => setRemove(undefined)}>Cancel</Button>
        </div>
      </Notice>}
      {adding ? <ConnectionForm endpoint={endpoint} close={() => setAdding(false)} saved={item => {
        setItems(previous => [...(previous ?? []), item])
        if (item.purpose === 'odoo' && !availableSource) setSourceId(item.id)
        if (item.purpose === 'storage' && !availableStorage) setStorageId(item.id)
        setAdding(false)
      }}/> : <div><Button onClick={() => setAdding(true)}><Plus size={16} aria-hidden="true"/>Add SSH connection</Button></div>}
    </>}
  </>
}

import { useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import { Building2, CheckCircle2, Copy, Mail, Plus } from 'lucide-react'
import { api } from './api'
import { Brand, Button, Field, Modal, Notice, PageTitle } from './ui'
import { useSingleFlight } from './interactions'
import './platform.css'

const zone = () => Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC'
const message = (e: unknown) => e instanceof Error ? e.message : 'Please try again.'
type Invite = { kind: 'founder' | 'owner'; email: string; workspace: string | null }

export function AccountSetup({ activation }: { activation: boolean }) {
  const [token] = useState(() => activation ? window.location.hash.slice(1) : '')
  const [invite, setInvite] = useState<Invite>()
  const [available, setAvailable] = useState<boolean>()
  const [sent, setSent] = useState(false)
  const [error, setError] = useState('')
  const [reload, setReload] = useState(0)
  const [email, setEmail] = useState('')
  const flight = useSingleFlight()
  useEffect(() => {
    const abort = new AbortController()
    setError('')
    if (activation) {
      api<Invite>('/onboarding/link', { token }, abort.signal).then(setInvite).catch(e => { if (!abort.signal.aborted) setError(message(e)) })
    } else {
      api<{ setupAvailable: boolean }>('/onboarding/status', undefined, abort.signal).then(r => setAvailable(r.setupAvailable)).catch(e => { if (!abort.signal.aborted) setError(message(e)) })
    }
    return () => abort.abort()
  }, [activation, token, reload])

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const fields = new FormData(event.currentTarget)
    await flight.run(async () => {
      setError('')
      try {
        if (activation) {
          const result = await api<{ workspace: string }>('/onboarding/activate', {token, name: fields.get('name') || '', workspaceName: fields.get('workspace') || '', timezone: zone(), password: fields.get('password')})
          window.location.replace('/#/' + encodeURIComponent(result.workspace) + '/home')
        } else {
          await api('/onboarding/email', { email })
          setSent(true)
        }
      } catch (e) { setError(message(e)) }
    })
  }
  const founder = invite?.kind === 'founder'
  return <main className="signin-layout"><div className="signin-card">
    <div className="signin-brand"><Brand/></div>
    <div className="surface panel form-stack account-setup">
      {error && <Notice tone="red">{error}</Notice>}
      {activation && invite ? <form onSubmit={submit} className="form-stack">
        <div className="panel-heading"><h1>{founder ? 'Create your administrator account' : 'Join ' + invite.workspace}</h1>
          <p>{founder ? 'This will be your workspace for building Sydekyks. You can also create workspaces for your clients.' : 'Choose a password to open your workspace as its owner.'}</p></div>
        <Field label="Email address"><input type="email" value={invite.email} readOnly autoComplete="username"/></Field>
        {founder && <><Field label="Your name"><input required name="name" autoComplete="name" maxLength={100}/></Field>
        <Field label="Your workspace"><input required name="workspace" autoComplete="organization" placeholder="e.g. iBAS" maxLength={100}/></Field></>}
        <Field label="Password" hint="Use at least 16 characters."><input required name="password" type="password" autoComplete="new-password" minLength={16} maxLength={256}/></Field>
        <Button type="submit" variant="primary" disabled={flight.busy}>{flight.busy ? 'Opening workspace…' : founder ? 'Create account and workspace' : 'Activate workspace'}</Button>
      </form> : !activation && sent ? <>
        <Mail size={24}/><div className="panel-heading"><h1>Check your email</h1><p>If {email} is the designated administrator, you’ll receive a private link to choose your password and open your workspace.</p></div>
        <Button onClick={() => setSent(false)}>Use a different email or resend</Button>
      </> : !activation && available ? <form className="form-stack" onSubmit={submit}>
        <div className="panel-heading"><h1>Create the first account</h1><p>Verify your email to become the platform administrator and open your own Sydekyks workspace.</p></div>
        <Field label="Work email"><input type="email" required autoComplete="email" value={email} onChange={e => setEmail(e.target.value)}/></Field>
        <Button type="submit" variant="primary" disabled={flight.busy}>{flight.busy ? 'Sending link…' : 'Email me a setup link'}</Button>
      </form> : !activation && available === false ? <div className="panel-heading"><h1>Sign in to your workspace</h1><p>Your platform administrator can invite you to a workspace.</p></div>
        : !error ? <p role="status">Checking your invitation…</p> : <Button onClick={() => setReload(x=>x+1)}>Check again</Button>}
      <a href="/sign-in">Back to sign in</a>
    </div>
  </div></main>
}

type Workspace = { id: string; name: string; plan: string; owner: string; funded: number; home: boolean; pending: boolean; periodEnd?: string; icypeasRate?: number | null }
type Action = { type: 'create' } | { type: 'fund' | 'icypeas' | 'disconnect'; item: Workspace }
type Saved = { text: string; link?: string }
function units(value: FormDataEntryValue | null) {
  const text = String(value ?? '0')
  if (!/^\d{1,7}(\.\d{1,2})?$/.test(text)) throw new Error('Enter Credits with up to two decimal places.')
  const [whole, cents = ''] = text.split('.')
  const result = Number(whole) * 100 + Number(cents.padEnd(2, '0'))
  if (result > 100000000) throw new Error('Enter up to 1,000,000 Credits.')
  return result
}

export function PlatformAdmin() {
  const [items, setItems] = useState<Workspace[]>()
  const [action, setAction] = useState<Action>()
  const [requestId, setRequestId] = useState('')
  const [saved, setSaved] = useState<Saved>()
  const [copied, setCopied] = useState(false)
  const [error, setError] = useState('')
  const [listError, setListError] = useState('')
  const [reload, setReload] = useState(0)
  const flight = useSingleFlight()
  useEffect(() => {
    const abort = new AbortController()
    setListError('')
    api<{items: Workspace[]}>('/platform/workspaces', undefined, abort.signal).then(r => setItems(r.items)).catch(e => { if (!abort.signal.aborted) setListError(message(e)) })
    return () => abort.abort()
  }, [reload])
  useEffect(() => {
    const refresh = () => setReload(x=>x+1)
    window.addEventListener('focus', refresh)
    return () => window.removeEventListener('focus', refresh)
  }, [])
  function open(next: Action) {
    setAction(next); setRequestId(crypto.randomUUID()); setSaved(undefined); setCopied(false); setError('')
  }
  async function save(e: FormEvent<HTMLFormElement>) {
    e.preventDefault()
    const form = new FormData(e.currentTarget)
    await flight.run(async () => {
      setError('')
      try {
        if (action?.type === 'create') {
          const result = await api<{invitation: string | null}>('/platform/workspaces', {requestId, name: form.get('name'), ownerName: form.get('ownerName'), ownerEmail: form.get('ownerEmail'), plan: form.get('plan'), timezone: form.get('timezone'), units: units(form.get('credits'))})
          setSaved({text: String(form.get('name')) + ' is ready. ' + (result.invitation ? 'Share this private invitation with ' + form.get('ownerEmail') + ' so they can choose their password.' : 'The owner can sign in with their existing account.'), link: result.invitation || undefined})
        } else if (action?.type === 'icypeas' || action?.type === 'disconnect') {
          const disconnect = action.type === 'disconnect'
          await api('/platform/icypeas', {workspace: action.item.id, disconnect,
            apiKey: disconnect ? undefined : String(form.get('apiKey') || '').trim() || undefined,
            unitMicrousd: disconnect ? undefined : Math.round(Number(form.get('rate')) * 1000)})
          setSaved({text: 'Icypeas ' + (disconnect ? 'disconnected from ' : 'configured for ') + action.item.name + '.'})
        } else if (action?.type === 'fund') {
          await api('/platform/funding', {requestId, workspace: action.item.id, units: units(form.get('credits')), reason: form.get('reason'), startNewPeriod: form.get('renew') === 'on'})
          setSaved({text:'Credits added to ' + action.item.name + '.'})
        }
        setAction(undefined); setReload(x=>x+1)
      } catch (ex) { setError(message(ex)) }
    })
  }
  async function invitation(item: Workspace) {
    await flight.run(async () => {
      setError(''); setCopied(false)
      try {
        const r = await api<{invitation:string}>('/platform/invitation',{workspace:item.id})
        setSaved({text:'Share this private invitation with ' + item.owner + '.',link:r.invitation})
      } catch (e) { setError(message(e)) }
    })
  }
  return <div className="platform-admin">
    <PageTitle title="Platform admin" description="Create client workspaces, invite their owners, and manage Credit grants." actions={<Button variant="primary" onClick={()=>open({type:'create'})}><Plus size={16}/>Add tenant</Button>}/>
    {!action && error && <Notice tone="red">{error}</Notice>}
    {saved && <section className="surface panel form-stack" aria-label="Confirmation"><strong role="status"><CheckCircle2 size={17}/> {saved.text}</strong>
      {saved.link && <div className="platform-share"><Field label="Private owner invitation"><input readOnly value={saved.link} onFocus={e=>e.target.select()}/></Field>
        <Button onClick={async()=>{try{await navigator.clipboard.writeText(saved.link!);setCopied(true)}catch{setError('Select the invitation link to copy it.')}}}><Copy size={15}/>{copied?'Copied':'Copy link'}</Button></div>}
    </section>}
    <section className="surface panel"><div className="panel-heading"><h2>Workspaces</h2></div>
      {listError && <><Notice tone="red">{listError}</Notice><Button onClick={()=>setReload(x=>x+1)}>Retry</Button></>}
      {!items && !listError && <p role="status">Loading workspaces…</p>}
      {items?.map(item=><div className="platform-row" key={item.id}><Building2 size={20}/><div className="platform-identity"><strong>{item.name}</strong><small>{item.home?'Your workspace · ':''}{item.plan} · {item.owner}</small></div>
        <div className="platform-amount"><strong>{(item.funded/100).toLocaleString(undefined,{maximumFractionDigits:2})}</strong><small>Credits granted</small></div>
        <div className="actions">{item.home && <a className="button button-secondary" href={'#/'+item.id+'/agents'}>My Sydekyks</a>}
        {item.pending && <Button disabled={flight.busy} onClick={()=>invitation(item)}>Owner invitation</Button>}
        <Button onClick={()=>open({type:'icypeas',item})}>{item.icypeasRate ? 'Manage Icypeas' : 'Connect Icypeas'}</Button>
        <Button onClick={()=>open({type:'fund',item})}>Add Credits</Button></div></div>)}
    </section>
    {action && <Modal title={action.type==='create'?'Add tenant':action.type==='fund'?'Add Credits to '+action.item.name:(action.type==='disconnect'?'Disconnect Icypeas from ':'Icypeas for ')+action.item.name} close={()=>{if(!flight.busy)setAction(undefined)}}>
      <form className="modal-body form-stack" onSubmit={save}>
        {error && <Notice tone="red">{error}</Notice>}
        {action.type==='create'?<>
          <Field label="Workspace name"><input data-initial-focus name="name" required maxLength={100} placeholder="Client or team name"/></Field>
          <div className="platform-pair"><Field label="Owner name"><input name="ownerName" required maxLength={100}/></Field><Field label="Owner email"><input name="ownerEmail" type="email" required maxLength={254}/></Field></div>
          <div className="platform-pair"><Field label="Plan"><select name="plan"><option>Starter</option><option>Growth</option><option>Scale</option></select></Field>
          <Field label="Timezone"><input name="timezone" defaultValue={zone()} required/></Field></div>
          <Field label="Opening Credits" hint="Choose the amount approved for this tenant."><input name="credits" type="number" step=".01" min="0" max="1000000" defaultValue="0" required/></Field>
        </>:action.type==='icypeas'?<>
          <Field label={action.item.icypeasRate ? 'Replacement API key (optional)' : 'Icypeas API key'} hint={action.item.icypeasRate ? 'Leave blank to keep the current key.' : 'The key is encrypted for this workspace. Saving checks it with a free company count.'}>
            <input data-initial-focus type="password" autoComplete="new-password" name="apiKey" maxLength={4096} required={!action.item.icypeasRate}/>
          </Field>
          <Field label="USD per 1,000 Icypeas credits" hint="Use this account’s plan price divided by its included credits, multiplied by 1,000. Workspace usage is billed at 3× this cost.">
            <input type="number" name="rate" min=".001" max="1000" step=".001" placeholder="e.g. 19.00" defaultValue={action.item.icypeasRate ? action.item.icypeasRate/1000 : ''} required/>
          </Field>
          {action.item.icypeasRate && <div><Button variant="ghost" disabled={flight.busy} onClick={()=>open({type:'disconnect',item:action.item})}>Disconnect Icypeas</Button></div>}
        </>:action.type==='disconnect'? <p>Agents in this workspace will lose access to Icypeas. Existing run receipts and Credit charges are kept.</p> :<>
          <Field label="Credits to add"><input name="credits" data-initial-focus type="number" step=".01" min=".01" max="1000000" required/></Field>
          <Field label="Reason"><input name="reason" placeholder="e.g. December pilot" required maxLength={500}/></Field>
          {action.item.periodEnd && Date.parse(action.item.periodEnd)<=Date.now() && <label><input type="checkbox" name="renew" required/> Start a new funded period</label>}
        </>}
        <div className="actions"><Button type="submit" variant="primary" disabled={flight.busy}>{flight.busy?'Saving…':action.type==='create'?'Create tenant':action.type==='icypeas'?'Save connection':action.type==='disconnect'?'Confirm disconnect':'Confirm grant'}</Button><Button disabled={flight.busy} onClick={()=>setAction(undefined)}>Cancel</Button></div>
      </form>
    </Modal>}
  </div>
}

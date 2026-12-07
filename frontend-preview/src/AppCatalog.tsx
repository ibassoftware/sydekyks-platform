import { useEffect, useRef, useState } from 'react'
import type { ReactNode } from 'react'
import { ArrowLeft, ArrowRight, Check, CircleCheck, CircleX, Clock3, LoaderCircle, Plug, Search, Terminal } from 'lucide-react'
import { api } from './api'
import { useWorkspace } from './context'
import type { CatalogSelection, SshGrant } from './domain'
import { useSingleFlight } from './interactions'
import { Button, Field, Notice } from './ui'
import { SshCatalog } from './SshCatalog'
import { OdooConnection } from './OdooConnection'
import './app-catalog.css'

type Kind = CatalogSelection['kind']
type AppRow = { slug: string; name: string; description: string; logo?: string; tools?: number; triggers?: number; auth?: string[]; delivery?: string; readOnly?: boolean; requiresConfirmation?: boolean }
type Page = {items: AppRow[]; next: string | null}
type Connections = {canManage: boolean; enabled: boolean; sshEnabled?: boolean; icypeasConnected?: boolean; odooAvailable?: boolean; odooConnected?: boolean; canManageOdoo?: boolean; items: {slug: string; status: string}[]}
type SelectionProps = {selected?: CatalogSelection[]; onChange?: (items: CatalogSelection[]) => void}

const pendingStatuses = ['INITIATED','INITIALIZING','INITIATING','PENDING']
const accountLabel: Record<string,string> = {
  ACTIVE:'Connected', INITIATED:'Awaiting authorization', INITIALIZING:'Awaiting authorization',
  INITIATING:'Awaiting authorization', PENDING:'Awaiting authorization', EXPIRED:'Authorization expired',
  FAILED:'Connection failed', INACTIVE:'Disconnected', DISABLED:'Disabled', REVOKED:'Disconnected',
}

function AppLogo({app}: {app: AppRow}) {
  const [failed, setFailed] = useState(false)
  return <span className="catalog-logo" aria-hidden="true">
    {app.logo && !failed ? <img alt="" src={app.logo} loading="lazy" referrerPolicy="no-referrer" onError={() => setFailed(true)}/> : (app.name || app.slug).slice(0,1).toUpperCase()}
  </span>
}

function ConnectionState({status}: {status?: string}) {
  const pending = pendingStatuses.includes(status ?? '')
  const tone = status === 'ACTIVE' ? 'connected' : pending ? 'pending' : 'disconnected'
  const Icon = status === 'ACTIVE' ? CircleCheck : pending ? Clock3 : CircleX
  return <span className={'catalog-state '+tone}><Icon size={15} aria-hidden="true"/>{accountLabel[status ?? ''] ?? (status ? 'Status unknown' : 'Not connected')}</span>
}

function CatalogRows({base, query, app, kind, choose, connections, builtin, selected = [], onChange}: SelectionProps & {
  base: string; query: string; app?: AppRow; kind: Kind; choose: (row: AppRow) => void; connections?: Connections; builtin?: ReactNode
}) {
  const params = new URLSearchParams(app ? {kind, app: app.slug} : {kind: 'apps', search: query})
  const endpoint = base + '/app-catalog?' + params.toString()
  const [cursor, setCursor] = useState('')
  const [next, setNext] = useState<string | null>(null)
  const [rows, setRows] = useState<AppRow[]>([])
  const [error, setError] = useState('')
  const [loading, setLoading] = useState(true)
  const [retry, setRetry] = useState(0)
  const seenCursors = useRef(new Set<string>())
  const sentinel = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const controller = new AbortController()
    setLoading(true)
    setError('')
    api<Page>(endpoint + '&cursor=' + encodeURIComponent(cursor), undefined, controller.signal).then(page => {
      if (controller.signal.aborted) return
      seenCursors.current.add(cursor)
      setRows(previous => Array.from(new Map([...previous, ...page.items].map(row => [row.slug, row])).values()))
      setNext(page.next && !seenCursors.current.has(page.next) ? page.next : null)
      setLoading(false)
    }).catch(reason => {
      if (!controller.signal.aborted) {setError(reason.message); setLoading(false)}
    })
    return () => controller.abort()
  }, [endpoint,cursor,retry])
  useEffect(() => {
    if (!next || error || loading || !sentinel.current || typeof IntersectionObserver === 'undefined') return
    const observer = new IntersectionObserver(entries => {
      if (entries.some(item => item.isIntersecting)) setCursor(next)
    }, {rootMargin:'100px'})
    observer.observe(sentinel.current)
    return () => observer.disconnect()
  }, [next,error,loading])
  const noun = app ? kind : 'apps'
  return <>
    {!builtin && !rows.length && !loading && !error && <p className="muted" role="status">{app ? 'No ' + kind + ' listed for this app.' : 'No matching apps. Try another name.'}</p>}
    <div className={app ? 'catalog-grid' : 'catalog-rows'}>{builtin}{rows.map(row => {
      if (!app && (row.slug === 'icypeas' || row.slug === 'odoo11')) return null
      const selection = app && selected.find(s => s.toolkit === app.slug && s.kind === kind && s.slug === row.slug)
      if (!app) return <button className="list-row" key={row.slug} onClick={() => choose(row)}>
        <AppLogo app={row}/><span className="row-text"><strong>{row.name || row.slug}</strong><small>{[row.tools != null && row.tools + ' tools', row.triggers != null && row.triggers + ' triggers'].filter(Boolean).join(' · ')}</small></span>
        {connections?.canManage && <ConnectionState status={connections.items.find(i => i.slug === row.slug)?.status}/>}
        <ArrowRight size={16} aria-hidden="true"/>
      </button>
      return <article className={'catalog-operation' + (selection ? ' is-selected' : '')} key={row.slug}>
        <h4>{row.name || row.slug}</h4><p>{row.description || row.slug}</p>
        {onChange && kind === 'tools' && <small>{row.requiresConfirmation ? 'Requires confirmation in chat' : row.readOnly ? 'Eligible for live read access' : 'Agent execution unavailable'}</small>}
        {onChange && <Button aria-pressed={Boolean(selection)} aria-label={(selection ? 'Remove ' : 'Select ') + row.name}
          disabled={!selection && selected.length >= 50}
          onClick={() => onChange(selection ? selected.filter(item => item !== selection) : [...selected, {toolkit: app.slug, kind, slug:row.slug, name:row.name || row.slug}])}>
          {selection && <Check size={14}/>} {selection ? 'Selected' : 'Select'}
        </Button>}
      </article>
    })}</div>
    {error && <Notice tone="red">{error} <Button onClick={() => setRetry(value => value + 1)}>Retry catalog</Button></Notice>}
    {loading && <p className="muted" role="status">Loading {noun}…</p>}
    <div ref={sentinel} className="catalog-pages">{next && !loading && !error && <Button onClick={() => setCursor(next)}>Load more {noun}</Button>}</div>
  </>
}

export function AppCatalog({selected = [], onChange, sshGrant, onSshChange}: SelectionProps & {
  sshGrant?: SshGrant; onSshChange?: (grant?: SshGrant) => void
}) {
  const { tenant } = useWorkspace()
  const base = '/workspaces/' + encodeURIComponent(tenant.id)
  const [query, setQuery] = useState('')
  const [search, setSearch] = useState('')
  const [app, setApp] = useState<AppRow>()
  const [sshOpen, setSshOpen] = useState(false)
  const [kind, setKind] = useState<Kind>('tools')
  const [connections, setConnections] = useState<Connections>()
  const [connectionError, setConnectionError] = useState('')
  const [refresh, setRefresh] = useState(0)
  const [link, setLink] = useState('')
  const [confirm, setConfirm] = useState(false)
  const [feedback, setFeedback] = useState('')
  const [actionInFlight, setActionInFlight] = useState('')
  const [issue, setIssue] = useState('')
  const flight = useSingleFlight()
  useEffect(() => {
    const controller = new AbortController()
    api<Connections>(base + '/app-connections', undefined, controller.signal).then(value => {setConnections(value); setConnectionError('')}).catch(error => {
      if (!controller.signal.aborted) setConnectionError(error.message)
    })
    return () => controller.abort()
  }, [base, refresh])
  useEffect(() => {
    const timer = setTimeout(() => setSearch(query.trim()), 250)
    return () => clearTimeout(timer)
  }, [query])
  const choose = (row?: AppRow) => {setApp(row); setKind('tools'); setFeedback(''); setIssue(''); setLink(''); setConfirm(false)}
  const status = connections?.items.find(item => item.slug === app?.slug)?.status
  const manage = (action: 'link' | 'status' | 'revoke') => void flight.run(async () => {
    if (!app) return
    setIssue(''); setFeedback(''); setActionInFlight(action)
    try {
      const result = await api<{status: string; redirectUrl?: string}>(base + '/app-connections/' + encodeURIComponent(app.slug) + '/' + action, {})
      const pending = pendingStatuses.includes(result.status)
      if (result.redirectUrl || !pending) setLink(result.redirectUrl ?? '')
      if (action === 'status') {
        const message = pending ? (result.redirectUrl || link ? 'Still waiting. Open Continue authorization to finish signing in, then check again.' : 'Authorization is unfinished. Resume the original sign-in tab, or disconnect and create a fresh link.') :
          result.status === 'ACTIVE' ? 'Connection confirmed. This account is ready.' : (accountLabel[result.status] ?? 'Status unknown') + '.'
        setFeedback(message)
      } else if (pending) setFeedback('Continue authorization to sign in with the provider.')
      else if (action === 'revoke') setFeedback('This app is disconnected.')

      setConnections(previous => previous && ({...previous, items:[...previous.items.filter(item => item.slug !== app.slug), ...(result.status === 'REVOKED' ? [] : [{slug:app.slug,status:result.status}])]}))
      setConfirm(false)
    } catch (error) { setIssue(error instanceof Error ? error.message : 'Unable to update this connection.') } finally {setActionInFlight('')}
  })
  const icy = {slug:'icypeas', name:'Icypeas', description:'Find people and companies, verify emails, and look up professional profiles.'}
  const icyMatch = 'icypeas leads email linkedin people companies enrichment'.includes(search.toLowerCase())
  const icyRow = icyMatch && <button className="list-row" onClick={() => choose(icy)}>
    <AppLogo app={icy}/><span className="row-text"><strong>Icypeas</strong><small>Prospecting and email enrichment</small></span>
    {connections && <ConnectionState status={connections.icypeasConnected ? 'ACTIVE' : undefined}/>}<ArrowRight size={16} aria-hidden="true"/>
  </button>
  const odoo = {slug:'odoo11', name:'iBAS 11', description:'Connect your iBAS or Odoo 11 database with a dedicated integration account.'}
  const odooMatch = connections?.odooAvailable && search.toLowerCase().split(/\s+/)
    .every(term => 'ibas odoo 11 crm contacts leads quotes sales opportunities'.includes(term))
  const odooRow = odooMatch && <button className="list-row" onClick={() => choose(odoo)}>
    <AppLogo app={odoo}/><span className="row-text"><strong>iBAS 11</strong><small>CRM and sales records</small></span>
    <ConnectionState status={connections?.odooConnected ? 'ACTIVE' : undefined}/><ArrowRight size={16} aria-hidden="true"/>
  </button>
  const sshMatch = connections?.sshEnabled && search.toLowerCase().split(/\s+/)
    .every(term => 'ssh server secure shell odoo database offsite backup storage built-in'.includes(term))
  const sshRow = sshMatch ? <button className="list-row" onClick={() => setSshOpen(true)}>
    <span className="catalog-logo"><Terminal size={19} aria-hidden="true"/></span>
    <span className="row-text"><strong>SSH</strong><small>Built in · Odoo backups</small></span>
    <ArrowRight size={16} aria-hidden="true"/>
  </button> : undefined
  return <section className="app-catalog form-stack" aria-label={onChange ? 'Tool picker' : 'App catalog'}>
    {connectionError && <Notice tone="red">{connectionError} <Button onClick={() => setRefresh(i => i + 1)}>Retry connections</Button></Notice>}
    {sshOpen ? <SshCatalog base={base} grant={sshGrant} onGrant={onSshChange} close={() => setSshOpen(false)}/> : app ? <>
      <div><Button variant="ghost" disabled={flight.busy} onClick={() => choose()}><ArrowLeft size={15}/>All apps</Button></div>
      <div className="panel-heading"><div className="catalog-app-heading"><AppLogo key={app.slug} app={app}/><h3>{app.name || app.slug}</h3></div>{app.description && <p>{app.description}</p>}</div>
      {app.slug === 'odoo11' ? <OdooConnection key={base} base={base} connected={Boolean(connections?.odooConnected)} canManage={Boolean(connections?.canManageOdoo)} onChange={() => setRefresh(value => value + 1)}/> :
      app.slug === 'icypeas' ? <div className="catalog-account"><div><strong>Workspace connection</strong>
        <p>{connections?.icypeasConnected ? 'Connected by your platform administrator. Select the tools your agent needs.' : 'Ask your platform administrator to connect Icypeas for this workspace.'}</p></div></div> : <>
      <div className="catalog-account">
        <div><strong>Workspace connection</strong><p className="muted">{connections?.canManage ? <ConnectionState status={status}/> : 'Managed by your workspace administrator'}</p></div>
        {connections?.canManage && <div className="actions">
          {(!status || ['EXPIRED','FAILED','INACTIVE'].includes(status)) && connections.enabled && <Button variant="primary" disabled={flight.busy} onClick={() => manage('link')}><Plug size={15}/>{actionInFlight === 'link' ? 'Preparing…' : app.auth?.includes('NO_AUTH') ? 'Enable app' : 'Connect app'}</Button>}
          {link && <a className="button button-primary" href={link} referrerPolicy="no-referrer">Continue authorization</a>}
          {status && <><Button disabled={flight.busy} onClick={() => manage('status')}>{actionInFlight === 'status' && <LoaderCircle size={14} aria-hidden="true"/>}{actionInFlight === 'status' ? 'Checking…' : 'Check status'}</Button>
            <Button variant="ghost" disabled={flight.busy} onClick={() => setConfirm(true)}>Disconnect</Button></>}
        </div>}
      </div>
      <div role="status" aria-live="polite" className="catalog-feedback">{actionInFlight === 'status' ? 'Checking the provider for an update…' : feedback || (pendingStatuses.includes(status ?? '') ? 'Finish the provider sign-in. Check status to verify or recover your authorization link.' : '')}</div>
      {confirm && <Notice tone="blue">Disconnect {app.name} from this workspace? <Button disabled={flight.busy} onClick={() => manage('revoke')}>Confirm disconnect</Button> <Button disabled={flight.busy} onClick={() => setConfirm(false)}>Cancel</Button></Notice>}
      {connections?.canManage && !connections.enabled && !status && <Notice tone="blue">New app connections are paused by the operator.</Notice>}
      {issue && <Notice tone="red">{issue}</Notice>}
      <div className="tabs" aria-label="App capabilities">{(['tools','triggers'] as const).map(k => <button type="button" key={k} aria-current={kind === k ? 'page' : undefined} onClick={() => setKind(k)}>{k === 'tools' ? 'Tools' : 'Triggers'}</button>)}</div>
      </>}
      <CatalogRows key={app.slug + kind} {...{base, app, kind, selected, onChange, choose, connections}} query=""/>
    </> : <>
      {Boolean(connections?.items.length) && <div><h3>Workspace apps</h3><div className="actions">{connections!.items.map(item => <Button key={item.slug} onClick={() => choose({slug:item.slug,name:item.slug,description:'',logo:'https://logos.composio.dev/api/'+encodeURIComponent(item.slug)})}>{item.slug} <ConnectionState status={item.status}/></Button>)}</div></div>}
      <Field label={connections?.sshEnabled ? "Search apps and tools" : "Search apps"}><div className="catalog-search"><Search size={16}/><input type="search" placeholder={connections?.sshEnabled ? "e.g. SSH or Gmail" : "e.g. Icypeas or Gmail"} value={query} maxLength={100} onChange={e => setQuery(e.target.value)}/></div></Field>
      <CatalogRows key={search} base={base} query={search} kind={kind} choose={choose} connections={connections} builtin={(icyRow || sshRow || odooRow) ? <>{icyRow}{odooRow}{sshRow}</> : undefined}/>
    </>}
    {!sshOpen && sshGrant && <div className="setting-row"><div><strong>SSH · Odoo backup</strong><p>Uses the chosen Odoo server and backup storage after publishing.</p></div>
      {onSshChange && <Button onClick={() => onSshChange(undefined)}>Remove SSH tool</Button>}
    </div>}
    {onChange && selected.length > 0 && <div className="catalog-selections"><h3>Selected for this agent</h3><p className="muted">An owner can publish selected reads and preparations. Pending iBAS lead writes require the requester's confirmation in chat.</p>
      {selected.map(item => <div className="setting-row" key={[item.toolkit,item.kind,item.slug].join('/')}><div><strong>{item.name}</strong><p>{item.toolkit} · {item.kind === 'tools' ? 'Tool' : 'Trigger'}</p></div><Button onClick={() => onChange(selected.filter(s => s !== item))} aria-label={'Remove selection ' + item.name}>Remove</Button></div>)}
    </div>}
  </section>
}

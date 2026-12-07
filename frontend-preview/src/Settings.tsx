import { useState } from 'react'
import { ArrowRight, Bell, Building2, CalendarRange, Coins, CreditCard, KeyRound, Plus, Search, ShieldCheck } from 'lucide-react'
import { AccessDenied } from './Agents'
import { useWorkspace } from './context'
import { amountToUnits, balance, canConnect, credits, current, date, managedChatEstimate, now, plans, providerNames, time, total, uid } from './domain'
import type { PlanId, Provider, Tenant } from './domain'
import { Button, Empty, Field, Modal, Notice, PageTitle, Status, Switch } from './ui'

const settingsLinks = [
  { id: 'workspace', title: 'Workspace', icon: Building2 },
  { id: 'notifications', title: 'Notifications', icon: Bell },
  { id: 'providers', title: 'AI providers', icon: KeyRound },
  { id: 'subscription', title: 'Subscription', icon: CreditCard },
  { id: 'credits', title: 'Credits & usage', icon: Coins },
] as const

export function SettingsPage() {
  const { person, route, move } = useWorkspace()
  const owner = person.role === 'Owner'
  const links = settingsLinks.filter(item => owner || item.id === 'workspace' || item.id === 'notifications' || (item.id === 'providers' && canConnect(person)))
  const tab = route.id ?? 'workspace'
  if (!links.some(item => item.id === tab)) return <AccessDenied to={() => move('settings')}/>
  return <>
    <PageTitle title="Settings" description="Manage your workspace, preferences, and access."/>
    <div className="settings-layout">
      <nav className="settings-nav" aria-label="Settings">{links.map(item => <button key={item.id} aria-current={tab === item.id ? 'page' : undefined} onClick={() => move('settings', item.id)}><item.icon size={17}/>{item.title}</button>)}</nav>
      <div className="settings-content">
        {tab === 'workspace' && <WorkspaceSettings/>}
        {tab === 'notifications' && <NotificationSettings/>}
        {tab === 'providers' && <ProviderSettings/>}
        {tab === 'subscription' && <Subscription/>}
        {tab === 'credits' && <CreditSettings/>}
      </div>
    </div>
  </>
}

function SettingsHeading({ title, description }: { title: string; description: string }) {
  return <header className="settings-heading"><h2>{title}</h2><p>{description}</p></header>
}

function WorkspaceSettings() {
  const { tenant, person, change, move } = useWorkspace()
  const [name, setName] = useState(tenant.name)
  const [email, setEmail] = useState(tenant.workspaceEmail)
  const [zone, setZone] = useState(tenant.timezone)
  const editable = person.role === 'Owner'
  return <>
    <SettingsHeading title="Workspace details" description="Identity and regional settings for this workspace."/>
    <form className="surface panel form-stack" onSubmit={event => {
      event.preventDefault()
      void change({ op: 'workspace_settings', name, email, timezone: zone }, 'Workspace settings saved.')

    }}>
      <Field label="Workspace name"><input value={name} onChange={event => setName(event.target.value)} maxLength={60} required readOnly={!editable}/></Field>
      <Field label="Workspace contact"><input value={email} type="email" onChange={event => setEmail(event.target.value)} required readOnly={!editable}/></Field>
      <Field label="Time zone" hint="Used in run receipts, trigger history and daily reply limits."><select value={zone} onChange={event => setZone(event.target.value)} disabled={!editable}>
        <option value="Europe/Paris">Europe / Paris</option><option value="Europe/London">Europe / London</option><option value="America/New_York">America / New York</option><option value="Asia/Manila">Asia / Manila</option><option value="UTC">UTC</option>
      </select></Field>
      <div className="setting-row"><div><strong>Your account</strong><p>{person.name} · {person.role}</p></div><Button onClick={() => move('people')}>View team<ArrowRight size={15}/></Button></div>
      {editable && <div className="actions"><Button type="submit" variant="primary">Save workspace settings</Button></div>}
    </form>
  </>
}

export const notificationDefaults = { approvals: true, blocked: true, digest: false }
function NotificationSettings() {
  const { tenant, person, change } = useWorkspace()
  const values = tenant.notifications[person.id] ?? notificationDefaults
  const items = [
    { key: 'approvals', title: 'Approval reminders', description: 'See drafts waiting for your review in the notification menu.' },
    { key: 'blocked', title: 'Run issues', description: 'See blocked, failed, and uncertain runs available to your role.' },
    { key: 'digest', title: 'Activity summary', description: 'Include a completed-run count in your notification menu.' },
  ] as const
  return <>
    <SettingsHeading title="Notification preferences" description="These settings apply to your account in this workspace."/>
    <section className="surface panel form-stack">
      {items.map(item => <div className="setting-row" key={item.key}><div><strong>{item.title}</strong><p>{item.description}</p></div><Switch label={item.title} checked={values[item.key]} onChange={enabled => change({ op: 'notifications', key: item.key, enabled }, 'Notification preference saved.')}/></div>)}
    </section>
  </>
}

function ProviderSettings() {
  const { tenant, person, change } = useWorkspace()
  const [connection, setConnection] = useState<'test' | 'live'>()
  const [key, setKey] = useState('')
  const [busy, setBusy] = useState(false)
  const status = tenant.providerLinks.openai
  if (!canConnect(person)) return null
  return <>
    <SettingsHeading title="AI providers" description="Use Sydekyks Managed AI or connect a workspace-owned OpenAI key (BYOK)."/>
    <div className="surface panel form-stack">
      <div className="setting-row provider-default"><div><strong>Default for new agents</strong><p>Published agents keep the provider saved in their version.</p></div>
        <select value={tenant.providerDefault} aria-label="Default for new agents" onChange={event =>
          void change({ op: 'provider_default', provider: event.target.value }, 'Workspace provider default saved.')}>
          <option value="managed">Sydekyks Managed AI</option><option value="openai" disabled={status !== 'Connected'}>OpenAI</option>
        </select></div>
      <div className="setting-row"><div><strong>Sydekyks Managed AI</strong><p>Operator-managed model access. Usage draws from funded workspace Credits.</p></div>
        <Status value={tenant.managedMode === 'test' ? 'Deterministic test' : tenant.managedMode === 'live' ? 'Configured' : 'Unconfigured'}/></div>
      <div className="provider-row"><div><strong>OpenAI</strong><p>{tenant.openAiMode === 'test' ? 'Deterministic test transport' : 'Workspace-owned key · Model usage billed by OpenAI'}</p></div>
        <Status value={status ?? 'Not connected'}/>
        <div className="actions">
          <Button onClick={() => { setKey(''); setConnection('live') }}><KeyRound size={15}/>{status ? 'Replace OpenAI key' : 'Connect OpenAI key'}</Button>
          <Button onClick={() => setConnection('test')}>Connect test transport</Button>
          {status === 'Connected' && <Button onClick={() => change({ op: 'openai_state', action: 'test' }, tenant.openAiMode === 'test' ? 'Deterministic transport check passed.' : 'OpenAI model access verified.')}>Test connection</Button>}
          {status === 'Connected' && tenant.openAiMode === 'test' && <Button variant="ghost" onClick={() => change({ op: 'openai_state', action: 'invalidate_test' }, 'Test connection expired.')}>Expire test connection</Button>}
          {status && <Button variant="ghost" onClick={() => change({ op: 'openai_state', action: 'disconnect' }, 'OpenAI disconnected.')}>Disconnect</Button>}
        </div>
      </div>
    </div>
    <Notice tone="blue">With a live key, OpenAI bills your account for model usage. Runs use the greater of 0.01 Credit or their managed tool and trigger usage. Unavailable connections block new runs.</Notice>
    {connection && <Modal title={connection === 'test' ? 'Connect the OpenAI test transport' : 'Connect an OpenAI key'}
      description={connection === 'test' ? 'This mode produces deterministic responses. It makes no OpenAI requests.' : 'The server verifies the key and encrypts it for this workspace.'}
      close={() => { setConnection(undefined); setKey('') }}>
      <form className="modal-body form-stack" onSubmit={async event => {
        event.preventDefault()
        setBusy(true)
        const connected = await change({ op: 'openai_connect', mode: connection, key: connection === 'live' ? key : undefined },
          connection === 'test' ? 'Deterministic OpenAI test transport connected.' : 'Encrypted workspace OpenAI key connected.')
        setKey('')
        setBusy(false)
        if (connected) setConnection(undefined)
      }}>
        {connection === 'live' && <Field label="OpenAI API key"><input required type="password" autoComplete="off" value={key} onChange={event => setKey(event.target.value)}/></Field>}
        <div className="actions"><Button type="submit" variant="primary" disabled={busy}>{busy ? 'Checking…' : connection === 'test' ? 'Connect test transport' : 'Verify and save key'}</Button><Button onClick={() => { setConnection(undefined); setKey('') }}>Cancel</Button></div>
      </form>
    </Modal>}
  </>
}

function Period({ tenant }: { tenant: Tenant }) {
  return <span className="period-line"><CalendarRange size={16}/>{date(tenant.periodStart)} – {date(tenant.periodEnd)}</span>
}

function BillingRequests({ tenant, kind }: { tenant: Tenant; kind: 'Funding' | 'Plan' }) {
  const requests = tenant.billingRequests.filter(item => item.kind === kind)
  return <div className="surface panel form-stack"><div className="panel-heading"><h3>{kind === 'Funding' ? 'Funding requests' : 'Plan requests'}</h3><p>Requests await manual review.</p></div>
    {requests.length ? requests.map(request => <div key={request.id} className="setting-row billing-request"><div><strong>{request.detail}</strong><p>{time(request.at, tenant.timezone)}</p></div><Status value="Pending"/></div>) : <p className="muted">No requests yet.</p>}
  </div>
}

function Subscription() {
  const { tenant, change } = useWorkspace()
  const [request, setRequest] = useState<PlanId>()
  const active = plans.find(plan => plan.id === tenant.plan)!
  return <>
    <SettingsHeading title="Subscription" description="Review the current plan and request a change for manual processing."/>
    <section className="surface panel subscription-current"><div><h3>Client {active.id}</h3><p>${active.price.toLocaleString('en-US')} USD / month · {active.credits.toLocaleString('en-US')} Credits per funded period</p><Period tenant={tenant}/><p><strong>One-time setup</strong> · Quoted separately for onboarding and configuration. The monthly plan funds your Credits.</p></div><Status value="Active"/></section>
    <div className="plan-grid">{plans.map(plan => <article className={`surface panel plan-card ${plan.id === tenant.plan ? 'plan-current' : ''}`} key={plan.id}>
      <h3>Client {plan.id}</h3><p className="plan-price"><strong>${plan.price.toLocaleString('en-US')}</strong><span> USD / month</span></p>
      <p>{plan.description}</p><ul><li>{plan.credits.toLocaleString('en-US')} Credits / month</li><li>{plan.users} ordinary users</li></ul>
      <Button onClick={() => setRequest(plan.id)} disabled={plan.id === tenant.plan}>{plan.id === tenant.plan ? 'Current plan' : 'Request ' + plan.id}</Button>
    </article>)}</div>
    <Notice tone="blue">Illustrative USD pricing. Plan changes and additional funding take effect after manual confirmation.</Notice>
    <BillingRequests tenant={tenant} kind="Plan"/>
    {request && <Modal title={'Request Client ' + request} description="The workspace stays on its current funded terms until a plan change is confirmed manually." close={() => setRequest(undefined)}>
      <div className="modal-body actions"><Button variant="primary" onClick={async () => {
        const ok = await change({ op: 'billing_request', kind: 'Plan', plan: request }, 'Plan request saved for manual review.')
        if (ok) setRequest(undefined)
      }}>Submit plan request</Button><Button onClick={() => setRequest(undefined)}>Cancel</Button></div>
    </Modal>}
  </>
}

function CreditSettings() {
  const { tenant, change, move, usage: summary } = useWorkspace()
  const usage = summary ?? balance(tenant)
  const [request, setRequest] = useState(false)
  const [amount, setAmount] = useState('')
  const available = Math.max(usage.available, 0)
  const segments = [{ amount: available, name: 'Available' }, { amount: usage.committed, name: 'Committed' }, { amount: usage.used, name: 'Used' }]
  const spend = (summary?.agentSpend ?? []).filter(item => item.total)

  return <>
    <SettingsHeading title="Credits & usage" description="Managed AI, tools, triggers, and execution use one funded workspace balance."/>
    <div className="surface panel form-stack">
      <div className="credit-heading"><div><h3>Funded period</h3><Period tenant={tenant}/></div><Button variant="primary" onClick={() => { setAmount(''); setRequest(true) }}><Plus size={16}/>Request funding</Button></div>
      <div className="credit-amounts">{segments.map(segment => <div key={segment.name}><span>{segment.name}</span><strong>{credits(segment.amount)}</strong><small>Credits</small></div>)}</div>
      <div className="credit-bar" role="img" aria-label={segments.map(segment => segment.name + ' ' + credits(segment.amount)).join(', ')}>{segments.map(segment =>
        <span key={segment.name} className={'credit-' + segment.name.toLowerCase()} style={{ flexGrow: segment.amount }}/>)}</div>
      <p className="muted">{credits(tenant.funded)} Credits funded · Period resets {date(tenant.periodEnd)}. A new funded allowance requires manual confirmation.</p>
      {usage.available < managedChatEstimate && <Notice tone="red"><strong>Insufficient balance for higher-cost runs.</strong> The workspace has {credits(usage.available)} Credits available. A run is blocked when its estimate exceeds the remaining balance.</Notice>}
    </div>
    <div className="usage-grid">
      <div className="surface panel form-stack"><div className="panel-heading"><h3>Applied usage</h3><p>Current period · in Credits</p></div><dl className="receipt-details">
        <div><dt>Managed LLM</dt><dd>{credits(usage.charged.llm)}</dd></div><div><dt>Tools & triggers</dt><dd>{credits(usage.charged.tools)}</dd></div><div><dt>Execution minimums</dt><dd>{credits(usage.charged.execution)}</dd></div>
      </dl><p className="muted">One Credit contains 100 ledger units. The minimum increment is 0.01 Credit.</p></div>
      <div className="surface panel form-stack"><div className="panel-heading"><h3>Spend by agent</h3><p>Recorded runs in this workspace</p></div>{spend.length ? <dl className="receipt-details">{spend.map((item, index) => <div key={item.name + index}><dt>{item.name}</dt><dd>{credits(item.total)}</dd></div>)}
        <div><dt>Earlier runs this period</dt><dd>{credits(total(tenant.openingCharges))}</dd></div></dl> : <Empty icon={<Search size={19}/>} title="No recorded agent spend">Agent charges will appear after the first billable run.</Empty>}
        <Button variant="ghost" onClick={() => move('activity')}>Open run history<ArrowRight size={15}/></Button></div>
    </div>
    <Notice tone="blue">With BYOK, the customer pays the model provider directly. Workspace Credits cover managed tools and triggers, with a 0.01-Credit minimum per run. A hold stays committed until the outcome is verified or the unspent reservation is released.</Notice>
    <BillingRequests tenant={tenant} kind="Funding"/>
    {request && <Modal title="Request more Credits" description="This creates a local request for manual review. Your funded balance changes only after manual provisioning." close={() => setRequest(false)}>
      <form className="modal-body form-stack" onSubmit={async event => {
        event.preventDefault()
        const ok = await change({ op: 'billing_request', kind: 'Funding', units: amountToUnits(amount) }, 'Funding request saved for manual review.')
        if (ok) setRequest(false)
      }}>
        <Field label="Requested Credits" hint="USD terms will be agreed separately."><input required inputMode="decimal" value={amount} onChange={event => setAmount(event.target.value)} placeholder="e.g. 300"/></Field>
        <div className="actions"><Button variant="primary" type="submit">Submit funding request</Button><Button onClick={() => setRequest(false)}>Cancel</Button></div>
      </form>
    </Modal>}
  </>
}

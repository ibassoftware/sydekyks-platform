import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { ArrowLeft, ArrowRight, Boxes, ChevronRight, CirclePlay, Eraser, FileText, GitBranch, Mail, MessageSquare, Pause, Play, Plus, Radio, Send, Settings2, SlidersHorizontal, UserRound, Users, X, Zap } from 'lucide-react'
import { AgentSchedule } from './AgentSchedule'
import { AppCatalog } from './AppCatalog'
import { OdooLeadConfirmation } from './OdooLeadConfirmation'
import { OdooBillConfirmation } from './OdooBillConfirmation'
import { HeroPortraitPicker } from './HeroPortraitPicker'
import { useWorkspace } from './context'
import { useChatFiles } from './ChatFiles'
import { AgentReply } from './AgentReply'
import { ApproveButton } from './ApproveButton'
import { messageFiles } from './chatMessages'
import { readTabData, useSingleFlight, writeTabData } from './interactions'
import { amountToUnits, canChat, canConnect, canEdit, chatKey, credits, current, date, providerNames, providerNeedsReconnect, templates, time, visibleAgents, visibleRuns } from './domain'
import type { Agent, AgentConfig, ChatAttachment, Citation, Message, Provider, Run, TemplateId, Tenant } from './domain'
const defaultSample = (agent: Agent) => templates[current(agent).template].sample
interface RunResult { run: Run; message: string; duplicate: boolean }
import { AgentAvatar, Button, Empty, Field, Modal, Notice, PageTitle, PersonAvatar, PortraitImage, Status, Switch } from './ui'

function providerMode(tenant: Tenant, provider: Provider) {
  const mode = provider === 'managed' ? tenant.managedMode :
    tenant.providerLinks.openai === 'Connected' ? tenant.openAiMode : undefined
  if (mode === 'live') return 'Live provider'
  if (mode === 'test') return 'Deterministic test responses'
  return provider === 'openai' ? 'Connection required' : 'Awaiting configuration'
}

function responseLabel(run?: Run) {
  if (run?.status === 'Blocked' || run?.status === 'Uncertain' || run?.status === 'Failed') return 'Run notice'
  if (run?.transport === 'Seed fixture') return 'Seed example'
  if (run?.transport === 'Deterministic test') return 'Test response'
  if (run?.transport) return 'AI-generated · Live'
  return 'AI-generated'
}

export function Back({ label, onClick }: { label: string; onClick: () => void }) {
  return <button type="button" className="back-link" onClick={onClick}><ArrowLeft size={16}/>{label}</button>
}

export function withoutCitationMarkers(text: string, sourceIds: string[] = []) {
  const sources = new Set(sourceIds)
  return text.replace(/ ?\[source:([^\]]+)\]/g, (marker, source: string) => sources.has(source) ? '' : marker)
}

export function CitationList({ citations }: { citations?: Citation[] }) {
  return citations?.length ? <div className="citations" aria-label="Archived references">{citations.map(citation =>
    citation.excerpt
      ? <details key={citation.sourceId}><summary className="citation">Archived excerpt</summary><blockquote>{citation.excerpt}</blockquote></details>
      : <span className="citation revoked-citation" key={citation.sourceId}>Source unavailable</span>
  )}</div> : null
}

function AgentDirectory() {
  const { tenant, person, move } = useWorkspace()
  const [filter, setFilter] = useState('All')
  const [query, setQuery] = useState('')
  const agents = visibleAgents(tenant, person)
  const shown = agents.filter(agent => (filter === 'All' || agent.state === filter) &&
    `${current(agent).name} ${current(agent).job} ${templates[current(agent).template].title}`.toLowerCase().includes(query.trim().toLowerCase()))
  return <>
    <PageTitle title="Agents" description="Give each AI teammate a job, a set of tools, and clear limits." actions={canEdit(person) && <Button variant="primary" onClick={() => move('agents', 'new')}><Plus size={17}/>Create agent</Button>}/>
    <div className="filter-bar"><div className="segmented" aria-label="Filter agents">{['All', 'Active', 'Draft', 'Paused'].map(state => <button key={state} aria-pressed={state === filter} onClick={() => setFilter(state)}>{state}</button>)}</div><input aria-label="Search agents" placeholder="Search agents…" value={query} onChange={event => setQuery(event.target.value)}/></div>
    {shown.length ? <div className="agent-grid">{shown.map(agent => {
      const config = current(agent)
      const template = templates[config.template]
      return <article key={agent.id} className="agent-card surface">
        <div className={`agent-card-art tone-${template.color}`}><span className="agent-card-template">{config.template === 'blank' ? 'Custom agent' : template.title}</span><span className="agent-card-ai">AI teammate</span><PortraitImage agent={agent} art={config.art}/></div>
        <div className="agent-card-content"><div className="agent-card-name"><h2>{config.name || 'Untitled agent'}</h2><Status value={providerNeedsReconnect(tenant, agent) ? 'Needs reconnect' : agent.state}/></div><p>{config.job || 'Job not yet set'}</p>
          <div className="agent-card-footer"><Button onClick={() => move('agents', agent.id)}>{canEdit(person, agent) ? 'Manage' : 'View'}<ChevronRight size={15}/></Button>
            {agent.state !== 'Draft' && canChat(person, agent) && <Button variant="ghost" aria-label={'Chat with ' + config.name} onClick={() => move('chat', agent.id)}><MessageSquare size={15}/>Chat</Button>}</div>
        </div>
      </article>
    })}</div> : <div className="surface"><Empty icon={<Boxes size={23}/>} title="No matching agents">Try a different filter or ask your owner for an assignment.</Empty></div>}
  </>
}

function NewAgent() {
  const { tenant, person, move, change } = useWorkspace()
  const [template, setTemplate] = useState<TemplateId>('sales')
  const creation = useSingleFlight()
  if (!canEdit(person)) return <AccessDenied to={() => move('agents')}/>
  const create = () => creation.run(async () => {
    const agentId = await change<string>({ op: 'create_agent', template })
    if (agentId) move('agents', agentId, 'instructions')
  })
  return <>
    <Back label="All agents" onClick={() => move('agents')}/>
    <PageTitle title="Create an agent" description={'Choose a starting point for ' + tenant.name + '.'}/>
    <div className="template-grid">{(Object.entries(templates) as [TemplateId, typeof templates[TemplateId]][]).map(([id, info]) =>
      <button className="template-option surface" onClick={() => setTemplate(id)} aria-pressed={id === template} key={id}>
        {id === 'blank' ? <span className="template-icon"><Plus size={25}/></span> : <img className={`tone-${info.color}`} src={`/art/${info.art}-portrait.webp`} alt=""/>}
        <span><strong>{info.title}</strong><small>{info.description}</small></span><span className="radio-mark"/></button>)}</div>
    <div className="page-actions"><Button variant="primary" disabled={creation.busy} onClick={create}>Use this {template === 'blank' ? 'starting point' : 'template'}<ArrowRight size={16}/></Button></div>
  </>
}

export function AccessDenied({ to }: { to: () => void }) {
  return <div className="surface"><Empty icon={<Boxes size={22}/>} title="This item isn’t available">Check your workspace and demo identity, or return to the list.<Button onClick={to}>Return to list</Button></Empty></div>
}

const builderTabs = [
  { id: 'instructions', label: 'Instructions', icon: FileText },
  { id: 'tools', label: 'Tools & triggers', icon: Zap },
  { id: 'access', label: 'Access & limits', icon: SlidersHorizontal },
  { id: 'versions', label: 'Versions', icon: GitBranch },
]

type BuilderForm = { config: AgentConfig; perRun: string; monthly: string }
type TabDraft = { base: string; form: BuilderForm }

function draftFingerprint({ config, perRun, monthly }: BuilderForm) {
  // A command result and a fresh workspace read can serialize object keys in a different order.
  return JSON.stringify([Object.entries(config).sort(([left], [right]) => left.localeCompare(right)), perRun, monthly])
}

function Builder({ agent }: { agent: Agent }) {
  const { tenant, person, route, move, change } = useWorkspace()
  const editable = canEdit(person, agent)
  const draftKey = `builder/${tenant.id}/${person.id}/${agent.id}`
  const storedConfig = editable ? agent.draft : current(agent)
  const saved = { config: storedConfig, perRun: String(storedConfig.perRun / 100), monthly: String(storedConfig.monthly / 100) }
  const baseline = draftFingerprint(saved)
  const [cached] = useState(() => editable ? readTabData<TabDraft>(draftKey) : undefined)
  const [staleCache] = useState(() => Boolean(cached && cached.base !== baseline))
  const [local, setLocal] = useState(() => cached?.base === baseline ? cached : undefined)
  const [dialog, setDialog] = useState<'run' | 'test' | 'trigger' | null>(null)
  const [grantReads, setGrantReads] = useState(false)
  const saving = useSingleFlight()
  const form = local?.form ?? saved
  const { config, perRun, monthly } = form
  const dirty = Boolean(local && draftFingerprint(form) !== baseline)
  const originOutdated = Boolean(local && local.base !== baseline)
  const activeTab = builderTabs.find(item => item.id === route.tab)?.id ?? 'instructions'
  const savedVersion = current(agent)

  useEffect(() => {
    writeTabData(draftKey, editable && dirty ? local : undefined)
  }, [draftKey, editable, dirty, local])

  const updateForm = (update: (form: BuilderForm) => BuilderForm) => {
    setLocal(previous => ({ base: previous?.base ?? baseline, form: update(previous?.form ?? saved) }))
  }
  const patch = <K extends keyof AgentConfig,>(key: K, value: AgentConfig[K]) => updateForm(previous => ({
    ...previous, config: { ...previous.config, [key]: value },
  }))
  const save = (publish: boolean) => saving.run(async () => {
    if (originOutdated) return false
    const submitted = local
    const saved = await change({
      op: 'save_agent', agentId: agent.id, authorizeAppReads: publish && person.role === 'Owner' && grantReads,
      config: { ...config, sourceIds: [], perRun: amountToUnits(perRun), monthly: amountToUnits(monthly) }, publish,
    }, publish ? 'Agent version published.' : 'Draft saved.')
    if (saved) { setLocal(previous => previous === submitted ? undefined : previous); if (publish) setGrantReads(false) }
    return saved
  })
  if (!editable) return <>
    <Back label="All agents" onClick={() => move('agents')}/>
    <div className="surface detail-hero"><AgentAvatar agent={agent}/><PageTitle title={savedVersion.name || 'Untitled agent'} description={savedVersion.job} actions={<Status value={agent.state}/>}/></div>
    <section className="surface panel prose"><h2>Agent overview</h2><p>{templates[savedVersion.template].description}</p>
      {canChat(person, agent) && agent.state !== 'Draft' ? <div className="actions"><Button variant="primary" onClick={() => move('chat', agent.id)}><MessageSquare size={16}/>Open chat</Button><Button onClick={() => setDialog('run')} disabled={agent.state !== 'Active'}><Play size={15}/>Run now</Button></div> :
        <Notice tone="blue">Your account has setup access. Use Connections or AI providers to configure this workspace.</Notice>}
    </section>
    {dialog && <RunDialog agent={agent} mode="run" close={() => setDialog(null)}/>}
  </>
  return <>
    <Back label="All agents" onClick={() => move('agents')}/>
    <div className="surface detail-hero"><AgentAvatar agent={agent} config={config}/><PageTitle title={config.name || 'Untitled agent'} description={config.job || 'Set this agent’s job'} actions={<><Status value={agent.state}/>{agent.currentVersion > 0 && <span className="version-label">v{agent.currentVersion}</span>}</>}/>
      <div className="actions builder-top-actions">
        {agent.state !== 'Draft' && <Button onClick={() => move('chat', agent.id)}><MessageSquare size={15}/>Chat</Button>}
        {agent.state === 'Active' && <Button onClick={() => setDialog('run')}><Play size={15}/>Run now</Button>}
        <Button variant="primary" disabled={saving.busy || originOutdated} onClick={() => save(true)}>{agent.currentVersion ? 'Publish version' : 'Publish agent'}</Button>
      </div>
    </div>
    <div className="tabs" aria-label="Agent builder sections">{builderTabs.map(item =>
      <button key={item.id} aria-current={activeTab === item.id ? 'page' : undefined} onClick={() => move('agents', agent.id, item.id)}><item.icon size={16}/>{item.label}</button>)}</div>
    <div className="builder-grid">
      <div className="surface panel builder-form">
        {originOutdated
          ? <Notice>The saved draft changed while you were editing. Load it before making another save.<div><Button onClick={() => setLocal(undefined)}>Load saved draft</Button></div></Notice>
          : dirty ? <Notice tone="blue">Unsaved changes in this tab.<div><button type="button" className="text-button" onClick={() => setLocal(undefined)}>Discard changes</button></div></Notice>
          : staleCache && <Notice tone="blue">The saved draft changed since the previous edit. You’re viewing the latest saved revision.</Notice>}
        {activeTab === 'instructions' && <>
          <div className="panel-heading"><h2>Job and instructions</h2><p>Describe what the agent should do, which tools it may use, and when it should ask a person.</p></div>
          <div className="form-grid"><Field label="Agent name"><input value={config.name} maxLength={50} placeholder="e.g. Atlas" onChange={event => patch('name', event.target.value)}/></Field><Field label="Job title"><input value={config.job} maxLength={100} placeholder="e.g. Inbound sales assistant" onChange={event => patch('job', event.target.value)}/></Field></div>
          <Field label="Job instructions"><textarea rows={7} value={config.instructions} maxLength={5000} placeholder="When a new inquiry arrives…" onChange={event => patch('instructions', event.target.value)}/></Field>
          <HeroPortraitPicker agent={agent} value={config.art} onChange={hero => patch('art', hero)}/>
        </>}
        {activeTab === 'tools' && <>
          <div className="panel-heading"><h2>Tools and triggers</h2><p>Choose the app actions and events to include in this agent’s draft.</p></div>
          <div className="setting-row"><div><strong>Create mission report</strong><p>Built in. Use the instructions to tell your Sydekyk which outcomes to share with workspace owners.</p></div></div>
          <AgentSchedule agent={agent}/>
          <AppCatalog selected={config.catalogSelections ?? []} onChange={items => patch('catalogSelections',items)}
            sshGrant={config.sshBackup} onSshChange={person.role === 'Owner' ? value => patch('sshBackup', value) : undefined}/>
          {person.role === 'Owner' && config.catalogSelections?.some(s => s.kind === 'tools' && !agent.liveAppReads?.includes(s.toolkit + '/' + s.slug)) &&
            <label><input type="checkbox" checked={grantReads} onChange={event => setGrantReads(event.target.checked)}/> {config.catalogSelections?.some(s => s.toolkit === 'odoo11' && ['prepare_leads', 'prepare_draft_vendor_bill'].includes(s.slug)) ? 'Grant selected tools when publishing' : 'Grant selected read tools when publishing'}</label>}
          {tenant.connections.length > 0 && <details><summary>Local test controls</summary>
          <Field label="Connected app"><select value={config.connectionId} onChange={event => patch('connectionId', event.target.value)}><option value="">No app</option>{tenant.connections.map(connection => <option key={connection.id} value={connection.id} disabled={connection.status !== 'Connected'}>{connection.app} · {connection.account}{connection.status !== 'Connected' ? ' (revoked)' : ''}</option>)}</select></Field>
          <div className="setting-row"><div><strong>Draft sample replies</strong><p>Every external email waits for a designated reviewer.</p></div><Switch label="Draft sample replies" checked={config.allowDraft} onChange={value => patch('allowDraft', value)}/></div>
          <div className="setting-row"><div><strong>Incoming sample email</strong><p>{agent.trigger.lastEvent ? 'Last event ' + time(agent.trigger.lastEvent, tenant.timezone) : 'Runs against the currently published version.'}</p></div><Switch label="Incoming sample email trigger" checked={agent.trigger.enabled} onChange={enabled => change({ op: 'trigger', agentId: agent.id, enabled }, enabled ? 'Trigger enabled.' : 'Trigger disabled.')}/></div>
          <div className="actions"><Button onClick={() => move('connections')}><Settings2 size={15}/>Manage connections</Button><Button onClick={() => setDialog('trigger')} disabled={!agent.trigger.enabled || agent.state !== 'Active'}><Radio size={15}/>Deliver capture email</Button></div>
          </details>}
        </>}
        {activeTab === 'access' && <>
          <div className="panel-heading"><h2>Access and spending limits</h2><p>Assign people to the agent and bound what it can spend from the workspace balance.</p></div>
          <Field label="Model provider"><select value={config.provider} onChange={event => patch('provider', event.target.value as Provider)}>
            {Object.entries(providerNames).map(([id, name]) => <option key={id} value={id}>{name}{id !== 'managed' && tenant.providerLinks[id as Exclude<Provider, 'managed'>] !== 'Connected' ? ' (connection required)' : ''}</option>)}</select></Field>
          <div className="form-grid limit-grid"><Field label="Per-run limit (Credits)"><input inputMode="decimal" value={perRun} onChange={event => updateForm(previous => ({ ...previous, perRun: event.target.value }))}/></Field>
            <Field label="Monthly limit (Credits)"><input inputMode="decimal" value={monthly} onChange={event => updateForm(previous => ({ ...previous, monthly: event.target.value }))}/></Field>
            <Field label="Approved replies per day"><input type="number" min="1" max="1000" step="1" value={config.dailyReplies || ''} onChange={event => patch('dailyReplies', Math.min(1000, Number(event.target.value)))}/></Field></div>
          <div className="people-grants"><div className="grants-heading"><strong>Workspace member</strong><small>Chat</small><small>Approve</small></div>{tenant.people.filter(item => !item.invited && item.role !== 'Partner').map(item => <div className="grants-row" key={item.id}>
            <span><PersonAvatar person={item} small/>{item.name}</span>
            <input aria-label={item.name + ' can chat'} type="checkbox" checked={item.role === 'Owner' || config.chatIds.includes(item.id)} disabled={item.role === 'Owner' || item.id === person.id || person.role !== 'Owner'} onChange={event => patch('chatIds', event.target.checked ? [...config.chatIds, item.id] : config.chatIds.filter(id => id !== item.id))}/>
            <input aria-label={item.name + ' can approve'} type="checkbox" checked={config.reviewerIds.includes(item.id)} disabled={person.role !== 'Owner'} onChange={event => patch('reviewerIds', event.target.checked ? [...config.reviewerIds, item.id] : config.reviewerIds.filter(id => id !== item.id))}/>
          </div>)}</div>
          {person.role !== 'Owner' && <Notice tone="blue">The workspace owner assigns chat and approval access.</Notice>}
        </>}
        {activeTab === 'versions' && <>
          <div className="panel-heading"><h2>Published versions</h2><p>Every run records its version. Rolling back changes the version new runs use.</p></div>
          {!agent.versions.length && <Empty icon={<GitBranch size={22}/>} title="No versions yet">Publish the agent when its job and instructions are ready.</Empty>}
          {agent.versions.map(version => <div className="setting-row" key={version.number}><div><strong>Version {version.number}{agent.currentVersion === version.number ? ' · Current' : ''}</strong><p>Published {date(version.at)}</p></div>{agent.currentVersion !== version.number && <Button onClick={() => change({ op: 'rollback', agentId: agent.id, version: version.number }, 'Published version restored.')}>Roll back</Button>}</div>)}
        </>}
        {activeTab !== 'versions' && <div className="panel-footer actions"><Button disabled={saving.busy || originOutdated} onClick={() => save(false)}>{saving.busy ? 'Saving…' : 'Save draft'}</Button><Button disabled={saving.busy || originOutdated} variant="ghost" onClick={async () => { if (await save(false)) setDialog('test') }}><CirclePlay size={16}/>Test on sample</Button></div>}
      </div>
      <aside className="surface panel builder-aside">
        <h2>Agent status</h2><Status value={providerNeedsReconnect(tenant, agent) ? 'Needs reconnect' : agent.state}/>
        <p>{agent.currentVersion ? 'Your team uses version ' + agent.currentVersion + '. Draft edits take effect when published.' : 'Publish your first version to let teammates chat and run tasks.'}</p>
        {agent.state !== 'Draft' && <Button onClick={() => change({ op: 'agent_state', agentId: agent.id, active: agent.state !== 'Active' }, agent.state === 'Active' ? 'Agent and trigger paused.' : 'Agent resumed.')}>{agent.state === 'Active' ? <><Pause size={15}/>Pause agent</> : <><Play size={15}/>Resume agent</>}</Button>}
      </aside>
    </div>
    {dialog && <RunDialog agent={agent} mode={dialog} close={() => setDialog(null)}/>}
  </>
}

export function RunDialog({ agent, mode, close }: { agent: Agent; mode: 'run' | 'test' | 'trigger'; close: () => void }) {
  const { tenant, request, move } = useWorkspace()
  const [text, setText] = useState(() => mode === 'trigger' ? 'Onboarding an account team in January' : defaultSample(agent))
  const allowExternal = mode === 'trigger' || (mode === 'run' && current(agent).allowDraft)
  const [external, setExternal] = useState(mode === 'trigger')
  const [recipient, setRecipient] = useState('alex@maple-and-main.example')
  const [event, setEvent] = useState('inbox-demo-001')
  const [shared, setShared] = useState(false)
  const [result, setResult] = useState<RunResult>()
  const [pending, setPending] = useState(false)
  const requestId = useRef(crypto.randomUUID())
  const provider = (mode === 'test' ? agent.draft : current(agent)).provider
  return <Modal title={mode === 'test' ? 'Test on a sample' : mode === 'trigger' ? 'Deliver capture email' : 'Run agent now'} description={mode === 'test' ? 'Tests use the saved draft. Tools and external actions stay disabled.' : 'This run uses the published version and the workspace’s funded Credit balance.'} close={close}>
    <form className="modal-body form-stack" onSubmit={async submit => {
      submit.preventDefault()
      if (pending) return
      setPending(true)
      const run = mode === 'trigger'
        ? await request<RunResult>('/agents/' + agent.id + '/capture-event', { text, recipient, eventId: event.trim() })
        : await request<RunResult>('/runs', {
          agentId: agent.id, requestId: requestId.current, text, kind: 'Manual',
          sample: mode === 'test', external, recipient: external ? recipient : undefined, shared,
        })
      if (run) {
        setResult(run)
        requestId.current = crypto.randomUUID()
      }
      setPending(false)
    }}>
      <p className="muted run-provider-label"><strong>{providerNames[provider]}</strong> · {providerMode(tenant, provider)}</p>
      <Field label={mode === 'trigger' ? 'Sample email subject' : 'Sample task'}><textarea rows={3} required value={text} onChange={event => setText(event.target.value)} maxLength={2000}/></Field>
      {allowExternal && mode !== 'trigger' && <label className="check-line"><input type="checkbox" checked={external} onChange={event => setExternal(event.target.checked)}/>Prepare an email draft for review</label>}
      {external && <Field label="Demo recipient" hint="Use a synthetic address ending in .example."><input value={recipient} onChange={event => setRecipient(event.target.value)} required type="email" pattern="[^@]+@[^@]+[.]example"/></Field>}
      {mode === 'trigger' && <Field label="Demo event ID" hint="Use the same ID to check deduplication."><input required value={event} onChange={update => setEvent(update.target.value)} maxLength={100}/></Field>}
      {mode === 'run' && <label className="check-line"><input type="checkbox" checked={shared} onChange={event => setShared(event.target.checked)}/>Share result with teammates assigned to this agent</label>}
      {result && <Notice tone={result.run.status === 'Blocked' ? 'red' : 'blue'}>{result.message}<div className="actions"><Button variant="ghost" onClick={() => { close(); move('activity', result.run.id) }}>Open run receipt<ArrowRight size={15}/></Button></div></Notice>}
      <div className="actions"><Button variant="primary" type="submit" disabled={pending}><Play size={15}/>{pending ? 'Running…' : mode === 'trigger' ? 'Deliver capture event' : 'Run sample'}</Button><Button onClick={close}>Close</Button></div>
    </form>
  </Modal>
}

export function Agents() {
  const { tenant, person, route, move } = useWorkspace()
  if (route.id === 'new') return <NewAgent/>
  if (!route.id) return <AgentDirectory/>
  const agent = visibleAgents(tenant, person).find(item => item.id === route.id)
  return agent ? <Builder agent={agent}/> : <AccessDenied to={() => move('agents')}/>
}

interface OutgoingMessage { chatSession?: string; requestId: string; text: string; attachments?: ChatAttachment[] }

function forgetSend(key: string, requestId: string) {
  // Another visit to this chat may already have recovered the run and sent a newer message.
  if (readTabData<OutgoingMessage>(key)?.requestId === requestId) writeTabData(key)
}

export function Chat() {
  const { tenant, person, route } = useWorkspace()
  const session = tenant.chatSessions?.[chatKey(route.id ?? '', person.id)] ?? ''
  return <ChatSession key={[tenant.id, person.id, route.id, session].join('/')} session={session}/>
}

function ChatReview({ message, run }: { message: Message; run: Run }) {
  const {tenant, change, move} = useWorkspace()
  const submit = useSingleFlight()
  const detailLink = useRef<HTMLButtonElement>(null)
  const item = run.approvalId && tenant.approvals.find(approval => approval.id === run.approvalId)
  if (item) return <div role="group" className="chat-review-card" aria-label="Review request">
    <div><strong>{item.subject}</strong><Status value={item.status === 'Pending' ? 'Needs review' : item.status}/></div>
    <div className="chat-review-actions">
      <ApproveButton approval={item} onApproved={() => window.requestAnimationFrame(() => detailLink.current?.focus({ preventScroll: true }))}/>
      <button ref={detailLink} className="text-button" onClick={() => move('approvals',item.id)}>Open approval<ArrowRight size={14}/></button>
    </div>
  </div>
  if (run.approvalId || run.status !== 'Completed') return null
  return <button className="text-button message-receipt" disabled={submit.busy}
    title="Share this reply with the agent’s assigned reviewers"
    onClick={() => void submit.run(() => change({op:'request_message_review',agentId:run.agentId,messageId:message.id},'Added to the review inbox.'))}>
    {submit.busy ? 'Requesting review…' : 'Request review'}
  </button>
}

function ChatSession({session}: {session: string}) {
  const { tenant, person, route, move, request, refresh, change, reports } = useWorkspace()
  const draftKey = `chat/${tenant.id}/${person.id}/${route.id ?? ''}${session ? '/' + session : ''}`
  const [confirmClear, setConfirmClear] = useState(false)
  const [clearError, setClearError] = useState('')
  const clearing = useSingleFlight()
  const [outgoing, setOutgoing] = useState(() => readTabData<OutgoingMessage>(draftKey))
  const [text, setText] = useState('')
  const [failure, setFailure] = useState('')
  const [catalogOpen, setCatalogOpen] = useState(false)
  const [staged, setStaged] = useState<ChatAttachment[]>(() => outgoing ? [] : readTabData<ChatAttachment[]>(draftKey + '/files') ?? [])
  const [fileRevision, setFileRevision] = useState(0)
  const [recovery, setRecovery] = useState<'interrupted' | 'running' | undefined>(outgoing ? 'interrupted' : undefined)
  const submission = useSingleFlight()
  const [run, setRun] = useState(false)
  const transcript = useRef<HTMLDivElement>(null)
  const messageInput = useRef<HTMLTextAreaElement>(null)
  const followLatest = useRef(true)
  const agent = visibleAgents(tenant, person).find(item => item.id === route.id)
  const canOpenChat = Boolean(agent && canChat(person, agent) && agent.state !== 'Draft')
  const messages = agent ? tenant.chats[chatKey(agent.id, person.id)] ?? [] : []
  const files = useChatFiles({
    workspace: tenant.id, agent: canOpenChat && agent ? agent.id : '', timezone: tenant.timezone,
    disabled: agent?.state !== 'Active' || !!outgoing || submission.busy, refreshKey: fileRevision,
    onUpload: file => setStaged(current => current.some(f => f.id === file.id) ? current : [...current, file]),
  })
  const admitted = !!outgoing && messages.some(m => m.requestId === outgoing.requestId && m.author === 'person')
  const answered = !!outgoing && messages.some(m => m.requestId === outgoing.requestId && m.author === 'agent')
  const optimistic: Message | undefined = outgoing && !admitted && !answered
    ? { id: outgoing.requestId, requestId: outgoing.requestId, author: 'person', text: outgoing.text, attachments: outgoing.attachments } : undefined
  const turns = optimistic ? [...messages, optimistic] : messages
  const thinking = !!outgoing && !answered && (submission.busy || recovery === 'running' || admitted)
  const runs = new Map(visibleRuns(tenant, person).map(item => [item.id, item]))
  const byMessage = messageFiles(turns, runs, files.files)
  const linkedIds = new Set([...Array.from(byMessage.values()).flat(), ...staged].map(f => f.id))
  const olderFiles = files.files.filter(f => !linkedIds.has(f.id))
  const lastTurn = turns.at(-1)?.id
  const awaitingReview = tenant.approvals.some(item => item.status === 'Pending' && messages.some(message => message.runId === item.runId))

  useEffect(() => {
    writeTabData(draftKey + '/files', staged.length ? staged : undefined)
  }, [draftKey, staged])

  useEffect(() => {
    if (!answered || !outgoing) return
    forgetSend(draftKey, outgoing.requestId)
    setOutgoing(undefined)
    setRecovery(undefined)
    setFileRevision(n => n + 1)
  }, [answered, outgoing, draftKey])

  // If a tab reopens after admission, retrieve the already-funded run without dispatching again.
  const reload = useRef(refresh)
  useEffect(() => { reload.current = refresh }, [refresh])
  useEffect(() => {
    if (!awaitingReview) return
    let fetching = false
    const refreshReviews = async () => {
      if (document.hidden || fetching) return
      fetching = true
      try { await reload.current() } finally { fetching = false }
    }
    const timer = window.setInterval(refreshReviews, 15000)
    document.addEventListener('visibilitychange', refreshReviews)
    return () => {
      window.clearInterval(timer)
      document.removeEventListener('visibilitychange', refreshReviews)
    }
  }, [awaitingReview])
  useEffect(() => {
    if (!outgoing || answered || submission.busy || !(recovery === 'running' || admitted && recovery)) return
    let cancelled = false
    let timer: number
    const check = async () => {
      if (await reload.current() && !cancelled) timer = window.setTimeout(check, 3000)
    }
    timer = window.setTimeout(check, 2000)
    return () => { cancelled = true; window.clearTimeout(timer) }
  }, [outgoing, answered, admitted, recovery, submission.busy])

  useLayoutEffect(() => {
    const panel = transcript.current
    if (!panel || !lastTurn || !followLatest.current) return
    panel.scrollTop = panel.scrollHeight
    if (document.fonts.status === 'loaded') return

    const initialPosition = panel.scrollTop
    // Re-align after the local fonts finish laying out the transcript.
    void document.fonts.ready.then(() => {
      if (transcript.current === panel && panel.scrollTop >= initialPosition - 1) {
        panel.scrollTop = panel.scrollHeight
      }
    })
  }, [canOpenChat, lastTurn, thinking])

  if (!agent || !canOpenChat) return <AccessDenied to={() => move('agents')}/>
  const config = current(agent)
  const sample = defaultSample(agent)
  const submit = () => submission.run(async () => {
    if (files.uploading || (!outgoing && (!text.trim() || agent.state !== 'Active'))) return
    setFailure('')
    const send = outgoing ?? { chatSession: session, requestId: crypto.randomUUID(), text, attachments: staged }
    followLatest.current = true
    writeTabData(draftKey, send)
    setOutgoing(send)
    setStaged([])
    setText('')
    setRecovery(undefined)
    const result = await request<RunResult>('/runs', {
      agentId: agent.id, kind: 'Chat', requestId: send.requestId, text: send.text,
      ...(send.chatSession !== undefined ? {chatSession:send.chatSession} : {}),
      ...(send.attachments?.length ? {attachmentIds: send.attachments.map(f => f.id)} : {}),
    },
      undefined, error => {
        if (error.status === 0 || error.status === 408 || error.status >= 500) {
          setRecovery('interrupted')
        } else {
          setOutgoing(undefined)
          forgetSend(draftKey, send.requestId)
          setText(send.text)
          setStaged(send.attachments ?? [])
          setRecovery(undefined)
          setFailure(error.message)
        }
      })
    if (result?.run.status === 'Running') {
      setRecovery('running')
    } else if (result) {
      setFileRevision(value => value + 1)
      setOutgoing(undefined)
      forgetSend(draftKey, send.requestId)
      setRecovery(undefined)
      if (result.run.status === 'Blocked' || result.run.status === 'Uncertain') setFailure(result.run.note)
    }
    if (document.activeElement === document.body || document.activeElement?.closest('.composer')) {
      messageInput.current?.focus({ preventScroll: true })
    }
  })
  return <>
    <div className="chat-surface">
      <header className="chat-header">
        <AgentAvatar agent={agent}/>
        <div className="chat-identity"><div><h1>{config.name}</h1><Status value={agent.state}/></div><p>{config.job} · Private chat</p></div>
        <div className="actions">
          <Button aria-label="Browse apps" title="Browse apps" onClick={() => setCatalogOpen(true)}><Zap size={16}/><span>Apps</span></Button>
          <Button aria-label="Clear chat" title="Clear chat" disabled={Boolean(outgoing || submission.busy || files.busy) || !(messages.length || files.files.length || staged.length || text)} onClick={() => { setClearError(''); setConfirmClear(true) }}><Eraser size={16}/><span>Clear chat</span></Button>
          <Button aria-label="Agent profile" title="Agent profile" onClick={() => move('agents', agent.id)}><UserRound size={16}/><span>Agent profile</span></Button>
          <Button aria-label="Run now" title="Run now" onClick={() => setRun(true)} disabled={agent.state !== 'Active'}><Play size={16}/><span>Run now</span></Button>
        </div>
      </header>
      <div ref={transcript} className="message-list" role="log" aria-label="Chat messages" tabIndex={turns.length ? 0 : undefined}
        onScroll={event => { const panel = event.currentTarget; followLatest.current = panel.scrollHeight - panel.clientHeight - panel.scrollTop < 48 }}>
        {turns.length ? turns.map(message => <article key={message.requestId ? message.author + '/' + message.requestId : message.id} className="message">
        {message.author === 'person' ? <PersonAvatar person={person}/> : <AgentAvatar agent={agent}/>}
        <div><strong>{message.author === 'person' ? person.name : config.name}{message.author === 'agent' && <small className="message-ai">{responseLabel(message.runId ? runs.get(message.runId) : undefined)}</small>}</strong>
          {message.author === 'agent' ? <AgentReply text={message.text} citations={message.citations}/> : <p>{message.text}</p>}
          {files.cards(byMessage.get(message.id) ?? [])}<CitationList citations={message.citations}/>
          {message.author === 'agent' && message.runId && runs.has(message.runId) && <ChatReview message={message} run={runs.get(message.runId)!}/>}
          {message.author === 'agent' && message.runId && runs.get(message.runId)?.status === 'Completed' &&
            runs.get(message.runId)?.analysisSteps?.some(step => step.tool === 'App tool · iBAS · Prepare iBAS leads for confirmation' && step.status === 'Completed') &&
            <OdooLeadConfirmation workspace={tenant.id} runId={message.runId}/>}
          {message.author === 'agent' && message.runId && runs.get(message.runId)?.status === 'Completed' &&
            runs.get(message.runId)?.analysisSteps?.some(step => step.tool === 'App tool · iBAS · Prepare iBAS draft vendor bill for confirmation' && step.status === 'Completed') &&
            <OdooBillConfirmation workspace={tenant.id} runId={message.runId}/>}
          {message.author === 'agent' && reports.some(report => report.runId === message.runId) && <button className="text-button message-receipt" onClick={() => move('reports', message.runId)}>Mission report<ArrowRight size={14}/></button>}
          {message.runId && runs.has(message.runId) && <button className="text-button message-receipt" onClick={() => move('activity', message.runId)}>Run receipt<ArrowRight size={14}/></button>}</div>
      </article>) : <div className="chat-empty">
        <AgentAvatar agent={agent}/>
        <h2>Start a chat with {config.name}</h2>
        <p>{sample}</p>
        <Button disabled={agent.state !== 'Active'} onClick={() => {
          setText(sample)
          messageInput.current?.focus()
        }}>Use example prompt<ArrowRight size={15}/></Button>
      </div>}
        {thinking && <article className="message thinking-message"><AgentAvatar agent={agent}/>
          <div role="status" className="thinking-status">{config.name} is thinking<span className="thinking-dots" aria-hidden="true"><i/><i/><i/></span></div>
        </article>}
      </div>
      <form ref={files.formRef} className={'composer' + (files.dragging ? ' is-dragging' : '')} onSubmit={event => { event.preventDefault(); submit() }}>
        {recovery && <Notice tone={recovery === 'interrupted' ? 'red' : 'blue'}>{recovery === 'interrupted'
          ? 'The connection was interrupted. Retry to recover this same run.'
          : 'This run is still in progress. Its reply will appear here.'}</Notice>}
        {failure && <Notice tone="red">{failure}{person.role === 'Owner' && /balance/i.test(failure) && <div><button type="button" className="text-button" onClick={() => move('settings', 'credits')}>Review Credit balance<ArrowRight size={14}/></button></div>}</Notice>}
        {providerNeedsReconnect(tenant, agent) && !failure && <Notice>The agent’s model provider needs to be reconnected before it can complete another run.{canConnect(person) && <div><button type="button" className="text-button" onClick={() => move('settings', 'providers')}>Open AI providers<ArrowRight size={14}/></button></div>}</Notice>}
        {agent.state === 'Paused' && <Notice>Agent paused. Its chat history is still available.</Notice>}
        {files.library(olderFiles)}
        {files.feedback}
        {staged.length > 0 && <div className="staged-files" aria-label="Attachments for this message">{staged.map(file =>
          <div className="staged-file" key={file.id}>{files.cards([file])}
            <button type="button" className="remove-attachment" aria-label={'Remove ' + file.name + ' from message'} title="Remove from message" onClick={() => setStaged(all => all.filter(f => f.id !== file.id))}><X size={15}/></button>
          </div>)}</div>}
        <div className="composer-input">{files.attach}<textarea ref={messageInput} aria-label={'Message ' + config.name} placeholder={'Message ' + config.name + '…'} rows={1} value={text} onChange={event => setText(event.target.value)} maxLength={2000} readOnly={Boolean(outgoing || submission.busy)} disabled={agent.state !== 'Active' && !recovery}
          onKeyDown={event => { if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) { event.preventDefault(); if (!event.repeat) void submit() } }}/><Button type="submit" variant="primary" disabled={files.uploading || (!outgoing && (!text.trim() || agent.state !== 'Active')) || submission.busy}><Send size={16}/>{recovery === 'interrupted' ? 'Retry send' : recovery === 'running' ? 'Check response' : 'Send'}</Button></div>
        <small>{providerNames[config.provider]} · {providerMode(tenant, config.provider)}<span className="composer-shortcut"> · Shift + Enter for a new line</span></small>
      </form>
    </div>
    {catalogOpen && <Modal title="Apps" close={() => setCatalogOpen(false)}><div className="modal-body"><AppCatalog/></div></Modal>}
    {confirmClear && <Modal title="Clear this chat?" description={`Clear your messages, draft and attached files from this conversation with ${config.name}. The agent will start fresh. Your run receipts stay in Activity.`} close={() => { if (!clearing.busy) setConfirmClear(false) }}>
      {clearError && <Notice tone="red">{clearError}</Notice>}
      <div className="modal-body actions"><Button data-initial-focus disabled={clearing.busy} onClick={() => setConfirmClear(false)}>Cancel</Button>
        <Button variant="danger" disabled={clearing.busy} onClick={() => void clearing.run(async () => {
          setClearError('')
          const ok = await change({op:'clear_chat',agentId:agent.id, session, lastMessageId:messages.at(-1)?.id ?? null}, 'Chat cleared.', error => setClearError(error.message))
          if (ok) { writeTabData(draftKey); writeTabData(draftKey + '/files'); setConfirmClear(false) }
        })}>{clearing.busy ? 'Clearing…' : 'Clear chat'}</Button></div>
    </Modal>}
    {run && <RunDialog agent={agent} mode="run" close={() => setRun(false)}/>}
  </>
}

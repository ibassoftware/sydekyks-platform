import { useEffect, useRef, useState } from 'react'
import { ArrowRight, ChevronRight, ClipboardCheck, FileCheck2, Mail, ReceiptText, RefreshCw, X } from 'lucide-react'
import { ApproveButton } from './ApproveButton'
import { AccessDenied, Back, CitationList, withoutCitationMarkers } from './Agents'
import { AgentReply } from './AgentReply'
import { useWorkspace } from './context'
import { readTabData, useSingleFlight, writeTabData } from './interactions'
import { canReview, credits, current, providerNames, sandboxCredits, toolCredits, time, total, usageCredits, visibleApprovals, visibleRuns } from './domain'
import type { Approval, Run } from './domain'
import { RunTable } from './Overview'
import { AgentAvatar, Button, Empty, Field, Notice, PageTitle, Status } from './ui'
import './receipt.css'

type ApprovalDraft = { revision: number; subject: string; body: string }

function ApprovalDetail({ approval }: { approval: Approval }) {
  const { tenant, person, change, refresh, move } = useWorkspace()
  const decision = approval.kind === 'decision'
  const editable = approval.status === 'Pending' && canReview(tenant, person, approval)
  const editKey = `approval/${tenant.id}/${person.id}/${approval.id}`
  const [draft, setDraft] = useState(() => editable ? readTabData<ApprovalDraft>(editKey) : undefined)
  const [error, setError] = useState('')
  const agent = tenant.agentList.find(item => item.id === approval.agentId)
  const run = tenant.runs.find(item => item.id === approval.runId)
  const reviewer = tenant.people.find(item => item.id === approval.reviewedBy)
  const action = useSingleFlight()
  const panel = useRef<HTMLDivElement>(null)
  const subjectField = useRef<HTMLInputElement>(null)
  const editing = editable && draft !== undefined
  const stale = editing && draft.revision !== approval.revision

  useEffect(() => {
    writeTabData(editKey, editable ? draft : undefined)
  }, [editKey, editable, draft])

  useEffect(() => { if (editing) subjectField.current?.focus() }, [editing])

  const focusAfter = (selector: string) => {
    window.requestAnimationFrame(() => panel.current?.querySelector<HTMLElement>(selector)?.focus({ preventScroll: true }))
  }
  const dismissEdit = () => {
    setDraft(undefined)
    setError('')
    focusAfter('[data-edit-draft]')
  }
  const decline = () => action.run(async () => {
    setError('')
    const done = await change({ op: 'review_approval', approvalId: approval.id, approve: false, revision: approval.revision },
      'Review declined.',
      failure => setError(failure.message))
    focusAfter(done ? '.review-outcome' : '[data-refresh-draft]')
  })
  const reloadDraft = () => action.run(async () => {
    if (await refresh()) {
      setError('')
      focusAfter('[data-review-heading]')
    }
  })
  return <div className="review-detail" ref={panel}>
    <div className="surface panel review-message">
      <div className="review-message-header"><div>{agent && <AgentAvatar agent={agent}/>}<div><h2 tabIndex={-1} data-review-heading>{approval.subject}</h2><p>{currentName(agent)} · {decision ? 'Review request' : 'Email capture'} · Revision {approval.revision}</p></div></div><Status value={approval.status === 'Pending' ? 'Needs review' : approval.status}/></div>
      {(approval.sender || approval.recipient) && <dl className="receipt-details mail-details">{approval.sender && <div><dt>From</dt><dd>{approval.sender}</dd></div>}{approval.recipient && <div><dt>{decision ? 'Proposed recipient' : 'To'}</dt><dd>{approval.recipient}</dd></div>}</dl>}
      {editing ? <form className="form-stack" onSubmit={event => {
        event.preventDefault()
        if (!stale) void action.run(async () => {
          setError('')
          const saved = await change({ op: 'edit_approval', approvalId: approval.id, ...draft },
            'Draft updated. Review the new revision before approving.', failure => setError(failure.message))
          if (saved) dismissEdit()
          else focusAfter('[data-refresh-draft]')
        })
      }}>
        {stale && <Notice tone="red">Another reviewer saved a newer revision. Your edits are still below so you can copy them. Cancel this edit to open the newer draft.</Notice>}
        <Field label="Subject"><input ref={subjectField} required value={draft.subject} maxLength={180} onChange={event => setDraft({ ...draft, subject: event.target.value })}/></Field>
        <Field label="Message"><textarea required rows={8} value={draft.body} maxLength={5000} onChange={event => setDraft({ ...draft, body: event.target.value })}/></Field>
        <div className="actions"><Button type="submit" variant="primary" disabled={action.busy || stale}>Save draft changes</Button><Button disabled={action.busy} onClick={dismissEdit}>Cancel edit</Button></div>
      </form> : <div className="mail-message">{approval.body}</div>}
      {error && <Notice tone="red">{error}<div><button data-refresh-draft type="button" className="text-button" disabled={action.busy} onClick={reloadDraft}><RefreshCw size={15}/>Refresh draft</button></div></Notice>}
      {approval.status === 'Pending' && !editable && <Notice tone="blue">A designated reviewer needs to approve this draft.</Notice>}
      {editable && !editing && <div className="review-actions actions"><ApproveButton approval={approval} disabled={action.busy} onApproved={() => focusAfter('.review-outcome')}/>
        <Button data-edit-draft disabled={action.busy} onClick={() => { setError(''); setDraft({ revision: approval.revision, subject: approval.subject, body: approval.body }) }}>Edit draft</Button><Button disabled={action.busy} variant="ghost" onClick={decline}><X size={16}/>Decline</Button></div>}
      {approval.status !== 'Pending' && <div className="review-outcome" tabIndex={-1}><FileCheck2 size={18}/><div><strong>{approval.receipt ? 'Local capture receipt ' + approval.receipt : approval.status}</strong>
        <p>{reviewer && approval.reviewedAt ? reviewer.name + ' · ' + time(approval.reviewedAt, tenant.timezone) : 'The run was stopped before delivery.'}</p></div></div>}
    </div>
    <aside className="review-aside">
      <div className="surface panel"><div className="panel-heading"><h2>Draft context</h2><p>{approval.context}</p></div><CitationList citations={approval.citations}/></div>
      {run && <div className="surface panel"><div className="panel-heading"><h2>Credit estimate</h2><p>From the same funded workspace balance.</p></div><dl className="receipt-details">
        <div><dt>Applied so far</dt><dd>{credits(total(run.charge))} Credits</dd></div>{!decision && <div><dt>Reserved to send</dt><dd>{credits(run.hold)} Credits</dd></div>}
      </dl><Button variant="ghost" onClick={() => move('activity', run.id)}>View run receipt<ArrowRight size={15}/></Button></div>}
    </aside>
  </div>
}

function currentName(agent: Parameters<typeof current>[0] | undefined) {
  return agent ? current(agent).name : 'Agent'
}

export function Approvals() {
  const { tenant, person, route, move } = useWorkspace()
  const [filter, setFilter] = useState('Pending')
  const approvals = visibleApprovals(tenant, person)
  const pending = approvals.filter(approval => approval.status === 'Pending')
  if (route.id) {
    const approval = tenant.approvals.find(item => item.id === route.id)
    return approval ? <><Back label="Approval inbox" onClick={() => move('approvals')}/><PageTitle title={approval.kind === 'decision' ? 'Review request' : 'Review email'}/><ApprovalDetail approval={approval}/></> :
      <AccessDenied to={() => move('approvals')}/>
  }
  const shown = filter === 'Pending' ? pending : approvals.filter(item => item.status !== 'Pending')
  return <>
    <PageTitle title="Approvals" description="Review proposed work and actions submitted by your agents."/>
    <div className="segmented inbox-filter" aria-label="Approval status">{['Pending', 'Reviewed'].map(state => <button key={state} aria-pressed={state === filter} onClick={() => setFilter(state)}>{state}{state === 'Pending' && ' (' + pending.length + ')'}</button>)}</div>
    <div className="surface approvals-list">
      {shown.length ? shown.map(approval => {
        const agent = tenant.agentList.find(item => item.id === approval.agentId)
        return <button className="list-row approval-row" onClick={() => move('approvals', approval.id)} key={approval.id}><span className="review-icon">{approval.kind === 'decision' ? <ClipboardCheck size={19}/> : <Mail size={19}/>}</span>
          <span className="row-text"><strong>{approval.subject}</strong><small>{currentName(agent)} · {approval.recipient || 'Review request'}</small></span><Status value={approval.status === 'Pending' ? 'Needs review' : approval.status}/><ChevronRight className="row-chevron" size={17}/></button>
      }) : <Empty icon={<ClipboardCheck size={24}/>} title={filter === 'Pending' ? 'No drafts waiting' : 'No reviewed drafts'}>{filter === 'Pending' ? 'Incoming drafts assigned to your account will appear here.' : 'Approved, declined and cancelled drafts will appear here.'}</Empty>}
    </div>
  </>
}

function RunReceipt({ run }: { run: Run }) {
  const { tenant, person, move, change, reports } = useWorkspace()
  const stepsHeading = useRef<HTMLHeadingElement>(null)
  const agent = tenant.agentList.find(item => item.id === run.agentId)
  const actor = tenant.people.find(item => item.id === run.by)
  const approval = tenant.approvals.find(item => item.id === run.approvalId)
  const showBilling = person.role !== 'Partner'
  const remoteSteps = (run.analysisSteps ?? []).filter(step =>
    step.status !== 'Reused' && step.tool !== 'Model' && step.tool !== 'List chat files' &&
    (step.logId || ['Remote Python', 'Inspect file', 'Tool discovery'].includes(step.tool)))
  const outcomes = new Map<string, number>()
  for (const step of remoteSteps) outcomes.set(step.status, (outcomes.get(step.status) ?? 0) + 1)
  const activity = []
  if (remoteSteps.length) {
    const unit = remoteSteps.some(step => !step.logId && step.status !== 'Completed') ? 'attempt' : 'call'
    activity.push(`${remoteSteps.length} remote tool ${unit}${remoteSteps.length === 1 ? '' : 's'}`)
    activity.push([...outcomes].map(([status, count]) => `${count} ${status.toLowerCase()}`).join(', '))
  }
  const cached = run.analysisSteps?.filter(step => step.status === 'Reused').length ?? 0
  if (cached) activity.push(`${cached} cached ${cached === 1 ? 'result' : 'results'} reused`)
  const activitySummary = activity.join(' · ')
  const sandboxUsage = sandboxCredits(run.analysisSteps)
  const metered = sandboxUsage > 0 && ['Completed', 'Failed', 'Blocked'].includes(run.status)
  const modelUsage = (run.analysisSteps ?? []).reduce((amount, step) => amount + (step.modelCredits ?? 0), 0)
  return <>
    <Back label="Activity" onClick={() => move('activity')}/>
    <PageTitle title="Run receipt" description={run.title} actions={<Status value={run.status}/>}/>
    {reports.some(report => report.runId === run.id) && <p><Button onClick={() => move('reports', run.id)}>View mission report<ArrowRight size={15}/></Button></p>}
    <div className="review-detail">
      <div className="surface panel form-stack">
        <div className="panel-heading"><h2>Run details</h2></div>
        <dl className="receipt-details run-details">
          <div><dt>Run ID</dt><dd className="run-id">{run.id}</dd></div>
          <div><dt>Agent</dt><dd>{currentName(agent)} · {run.version ? 'Version ' + run.version : 'Draft sample'}</dd></div>
          <div><dt>Started</dt><dd>{time(run.at, tenant.timezone)}</dd></div>
          <div><dt>Started by</dt><dd>{actor?.name ?? 'Workspace'}</dd></div>
          <div><dt>Entry point</dt><dd>{run.kind}</dd></div>
          <div><dt>Visibility</dt><dd>{run.shared ? 'Shared with assigned teammates' : 'Private run'}</dd></div>
          <div><dt>Model provider</dt><dd>{providerNames[run.provider]}</dd></div>
          <div><dt>AI transport</dt><dd>{run.transport || 'Unavailable'}</dd></div>
          {run.modelUsage?.lowerApplicableRate && <div><dt>Model pricing</dt><dd>Lower applicable rate applied</dd></div>}
          {run.modelUsage?.reasoningEffort === 'high' && <div><dt>Reasoning</dt><dd>High{run.modelUsage.reasoningTokens != null && ` · ${run.modelUsage.reasoningTokens.toLocaleString()} tokens included in output`}</dd></div>}
          {run.modelUsage && <div><dt>Model usage</dt><dd>{run.modelUsage.inputTokens} input / {run.modelUsage.outputTokens} output tokens</dd></div>}
          {run.eventId && <div><dt>Event ID</dt><dd>{run.eventId}</dd></div>}
          {approval?.receipt && <div><dt>Delivery receipt</dt><dd>{approval.receipt}</dd></div>}
          {approval?.reviewedBy && <div><dt>Reviewed by</dt><dd>{tenant.people.find(item => item.id === approval.reviewedBy)?.name}</dd></div>}
          {approval?.reviewedAt && <div><dt>Reviewed at</dt><dd>{time(approval.reviewedAt, tenant.timezone)}</dd></div>}
        </dl>
        {!!run.analysisSteps?.length && <section className="run-analysis" aria-label="Analysis steps">
          <h3 id="receipt-analysis-steps" ref={stepsHeading} tabIndex={-1}>Analysis steps</h3>
          <ol>{run.analysisSteps.map((step, index) => <li key={index}>
            <div><strong>{step.tool}</strong><span>{step.status} · {(step.elapsedMs / 1000).toLocaleString(undefined, { maximumFractionDigits: 1 })} s</span></div>
            {!!step.files?.length && <small>Files · {step.files.join(', ')}</small>}
            {step.appPrice?.icypeas && step.appPrice.executed && <small>{(step.appPrice.icypeas.hundredthsPerResult * step.appPrice.icypeas.results / 100).toLocaleString()} Icypeas credits · {usageCredits(toolCredits(step.appPrice))} workspace Credits</small>}
            {step.appPrice?.version === 'native-odoo-workspace-v1' && step.appPrice.executed && <small>iBAS connector · {usageCredits(toolCredits(step.appPrice))} workspace Credits</small>}
            {step.logId && <small>Receipt · {step.logId}</small>}
          </li>)}</ol>
        </section>}
        {run.status === 'Blocked' || run.status === 'Failed' || run.status === 'Uncertain'
          ? <Notice tone={run.status === 'Uncertain' ? 'orange' : 'red'}>{run.note}</Notice>
          : run.kind === 'Chat' || run.kind === 'Scheduled' || (run.kind === 'Manual' && !run.approvalId)
            ? <AgentReply text={run.note} citations={run.citedSourceIds?.map(sourceId => ({sourceId}))}/>
            : <blockquote>{withoutCitationMarkers(run.note, run.citedSourceIds)}</blockquote>}
        <div className="actions">
          {approval && <Button onClick={() => move('approvals', approval.id)}>Open action review<ArrowRight size={15}/></Button>}
          {run.status === 'Uncertain' && run.transport === 'Seed fixture' && person.role === 'Owner' && <Button variant="primary" onClick={() => change({ op: 'reconcile_capture', runId: run.id }, 'Original capture reconciled.')}><RefreshCw size={15}/>Check provider receipt</Button>}
          {run.status === 'Needs review' && (person.role === 'Owner' || run.by === person.id) && <Button variant="danger" onClick={() => change({ op: 'cancel_run', runId: run.id }, 'Run cancelled.')}>Cancel run</Button>}
          {run.status === 'Blocked' && person.role === 'Owner' && <Button onClick={() => move('settings', 'credits')}>Review Credit balance</Button>}
        </div>
      </div>
      {showBilling && <aside className="surface panel run-cost">
        <div className="panel-heading"><h2>Credit charges</h2><p>{metered ? 'Usage in Credits before rounding.' : 'Applied to this run, in Credits.'}</p></div>
        <dl className="receipt-details">
          <div><dt>Managed LLM</dt><dd>{metered ? usageCredits(modelUsage) : credits(run.charge.llm)}</dd></div>
          <div>
            <dt>Tools &amp; triggers</dt><dd>{metered ? usageCredits(sandboxUsage) : credits(run.charge.tools)}</dd>
            {!metered && sandboxUsage > 0 && <dd className="receipt-tool-activity"><small>Tool usage before run rounding · ≈ {usageCredits(sandboxUsage)} Credits</small></dd>}
            {activitySummary && <dd className="receipt-tool-activity"><button type="button" className="text-button"
              aria-controls="receipt-analysis-steps" aria-label={'View analysis steps: ' + activitySummary}
              onClick={() => stepsHeading.current?.focus()}>{activitySummary}<ChevronRight size={14} aria-hidden="true"/></button></dd>}
          </div>
          {(!metered || run.charge.execution > 0) && <div><dt>Execution minimum</dt><dd>{credits(run.charge.execution)}</dd></div>}
          <div className="receipt-total"><dt>Total applied</dt><dd>{credits(total(run.charge))}</dd>{metered && <dd className="receipt-rounding">Rounded up once to the nearest 0.01 Credit.</dd>}</div>
          <div><dt>Still committed</dt><dd>{credits(run.hold)}</dd></div>
          <div><dt>Admission estimate</dt><dd>{credits(total(run.quote))}</dd></div>
        </dl>
        {run.provider === 'openai' && <Notice tone="blue">{run.transport === 'Deterministic test'
          ? 'This run used the OpenAI test transport. Workspace Credits cover its execution minimum or recorded tool and trigger usage.'
          : 'OpenAI bills the workspace directly for model usage. Workspace Credits cover the execution minimum or recorded tool and trigger usage.'}</Notice>}
      </aside>}
    </div>
  </>
}

export function ActivityPage() {
  const { tenant, person, route, move } = useWorkspace()
  const [filter, setFilter] = useState('All statuses')
  const [agent, setAgent] = useState('')
  const runs = visibleRuns(tenant, person).sort((a, b) => b.at.localeCompare(a.at))
  if (route.id) {
    const run = runs.find(item => item.id === route.id)
    return run ? <RunReceipt run={run}/> : <AccessDenied to={() => move('activity')}/>
  }
  const statuses = ['Completed', 'Needs review', 'Blocked', 'Uncertain', 'Failed', 'Cancelled', 'Declined']
  const agentIds = [...new Set(runs.map(run => run.agentId))]
  return <>
    <PageTitle title="Activity" description="Follow each run from its entry point to a receipt, including reviews and Credit charges."/>
    <div className="filter-bar activity-filters"><label><span>Status</span><select value={filter} onChange={event => setFilter(event.target.value)}><option>All statuses</option>{statuses.map(status => <option key={status}>{status}</option>)}</select></label>
      <label><span>Agent</span><select value={agent} onChange={event => setAgent(event.target.value)}><option value="">All agents</option>{agentIds.map(id => <option value={id} key={id}>{currentName(tenant.agentList.find(item => item.id === id))}</option>)}</select></label></div>
    <div className="surface"><RunTable runs={runs.filter(run => (filter === 'All statuses' || run.status === filter) && (!agent || run.agentId === agent))}/></div>
    <p className="page-note"><ReceiptText size={15}/>Each receipt identifies its AI transport and delivery outcome.</p>
  </>
}

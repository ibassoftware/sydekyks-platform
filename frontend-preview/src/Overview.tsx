import { ArrowRight, Boxes, ChevronRight, CircleCheck, ClipboardCheck, Coins, MessageSquare, Plus, Radio } from 'lucide-react'
import { useWorkspace } from './context'
import { MissionReportRow } from './MissionReportRow'
import { balance, canEdit, canReview, credits, current, time, total, visibleAgents, visibleRuns } from './domain'
import type { Run } from './domain'
import { AgentAvatar, Button, Empty, SectionTitle, Status } from './ui'

export function AgentListRow({ agent, to, buttonLabel = 'Open agent' }: { agent: ReturnType<typeof visibleAgents>[number]; to: () => void; buttonLabel?: string }) {
  const config = current(agent)
  return <button className="list-row agent-list-row" onClick={to} aria-label={buttonLabel + ' ' + config.name}>
    <AgentAvatar agent={agent}/><span className="row-text"><strong>{config.name || 'Untitled agent'}</strong><small>{config.job || 'Set this agent’s job'}</small></span>
    <Status value={agent.state}/><ChevronRight size={16} className="row-chevron"/>
  </button>
}

export function RunTable({ runs }: { runs: Run[] }) {
  const { tenant, move } = useWorkspace()
  if (!runs.length) return <Empty icon={<Radio size={21}/>} title="No runs to show">Run an agent or send it a message to see a receipt here.</Empty>
  return <div className="table-scroll"><table className="run-table">
    <thead><tr><th>Run</th><th>Agent</th><th>Status</th><th>Credits used</th><th>Started</th><th aria-label="Open receipt"/></tr></thead>
    <tbody>{runs.map(run => {
      const agent = tenant.agentList.find(item => item.id === run.agentId)
      return <tr key={run.id}>
        <td><button className="table-link" onClick={() => move('activity', run.id)}>{run.title}</button><small>{run.kind}</small></td>
        <td>{agent && <span className="table-agent"><AgentAvatar agent={agent} small label={false}/>{current(agent).name || 'Untitled'}</span>}</td>
        <td><Status value={run.status}/></td><td className="numeric">{credits(total(run.charge))}</td>
        <td className="numeric">{time(run.at, tenant.timezone)}</td>
        <td><button className="table-arrow" aria-label={'Open receipt for ' + run.title} onClick={() => move('activity', run.id)}><ChevronRight size={16}/></button></td>
      </tr>
    })}</tbody>
  </table></div>
}

export function Overview() {
  const { tenant, person, reports, move, usage: summary } = useWorkspace()
  const agents = visibleAgents(tenant, person)
  const pending = tenant.approvals.filter(item => item.status === 'Pending' && canReview(tenant, person, item))
  const usage = summary ?? balance(tenant)
  const runs = visibleRuns(tenant, person)
  const billingAccess = person.role === 'Owner'
  const isNorthstar = tenant.id === 'northstar'
  return <div className="overview">
    <header className="overview-heading"><div><h1>Workspace overview</h1></div>
      {canEdit(person) && <Button onClick={() => move('agents', 'new')}><Plus size={17}/>Create agent</Button>}
    </header>
    <section className="welcome">
      <div className="welcome-art" aria-hidden="true"><div className="hero-orbit"/><div className="hero-orbit hero-orbit-inner"/><div className="hero-slash"/>
        {isNorthstar ? <><img className="hero-flux" src="/art/flux-idle.webp" alt=""/><img className="hero-moxie" src="/art/moxie-idle.webp" alt=""/><img className="hero-atlas" src="/art/atlas-idle.webp" alt=""/></> : <img className="hero-moxie hero-solo" src="/art/moxie-idle.webp" alt=""/>}
      </div>
      <div className="welcome-copy"><h2>Welcome back,<br className="hero-mobile-break"/> <em>{person.name.split(' ')[0]}.</em></h2>
        <p>{pending.length
          ? `${pending.length} ${pending.length === 1 ? 'item needs' : 'items need'} your review.`
          : 'Your review queue is clear. Open an agent to see what your team can work on next.'}</p>
        <div className="actions"><Button variant="primary" onClick={() => move('approvals')}>Open approvals<ArrowRight size={16}/></Button><Button className="hero-secondary" onClick={() => move('agents')}>Explore agents</Button></div>
      </div>
    </section>
    <div className={`metric-strip ${!billingAccess ? 'metric-two' : ''}`} aria-label="Workspace snapshot">
      <button onClick={() => move('agents')} className="metric"><span className="metric-icon tone-blue"><Boxes size={20}/></span><span><small>Active agents</small><strong>{agents.filter(item => item.state === 'Active').length}</strong></span><ChevronRight className="metric-arrow" size={16}/></button>
      <button onClick={() => move('approvals')} className="metric"><span className="metric-icon tone-orange"><ClipboardCheck size={20}/></span><span><small>Waiting for review</small><strong>{pending.length}</strong></span><ChevronRight className="metric-arrow" size={16}/></button>
      {billingAccess && <button onClick={() => move('settings', 'credits')} className="metric"><span className="metric-icon tone-teal"><Coins size={20}/></span><span><small>Credits available</small><strong>{credits(usage.available)}</strong></span><ChevronRight className="metric-arrow" size={16}/></button>}
    </div>
    {person.role !== 'Partner' && <section className="overview-reports" aria-label="Mission Reports">
      <SectionTitle title="Mission Reports" action="View all reports" onAction={() => move('reports')}/>
      <div className="surface">{reports.length ? reports.slice(0, 3).map(report =>
        <MissionReportRow key={report.runId} report={report} preview/>
      ) : <p className="report-preview-empty">No mission reports yet.</p>}</div>
    </section>}
    <div className="overview-grid">
      <section>
        <SectionTitle title="Your Sydekyks" action="All agents" onAction={() => move('agents')}/>
        <div className="surface">{agents.length ? agents.slice(0, 3).map(agent => <AgentListRow key={agent.id} agent={agent} to={() => move(person.role === 'Partner' ? 'agents' : 'chat', agent.id)} buttonLabel={person.role === 'Partner' ? 'Open agent' : 'Chat with'}/>) :
          <Empty icon={<MessageSquare size={22}/>} title="No assigned agents">Ask your workspace owner to give you access to an agent.</Empty>}</div>
      </section>
      <section>
        <SectionTitle title="Needs your review" action="View inbox" onAction={() => move('approvals')}/>
        <div className="surface review-preview">{pending.length ? pending.slice(0, 3).map(approval => <button key={approval.id} className="list-row review-preview-row" onClick={() => move('approvals', approval.id)}>
          <span className="review-icon"><ClipboardCheck size={19}/></span><span className="row-text"><strong>{approval.subject.replace(/^Re: /, '')}</strong><small>{approval.recipient || 'Review request'}</small></span><ChevronRight size={16} className="row-chevron"/>
        </button>) : <Empty icon={<CircleCheck size={23}/>} title="You’re caught up">New drafts that need your review will appear here.</Empty>}</div>
      </section>
    </div>
    <section className="overview-activity"><SectionTitle title="Recent activity" action="View activity" onAction={() => move('activity')}/><div className="surface"><RunTable runs={runs.slice(0, 4)}/></div></section>
  </div>
}

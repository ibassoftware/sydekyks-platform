import { ArrowUpRight, FileText } from 'lucide-react'
import { MissionReportRow } from './MissionReportRow'
import { AccessDenied, Back } from './Agents'
import { useWorkspace } from './context'
import { time, visibleRuns } from './domain'
import { Empty, PageTitle } from './ui'

export function MissionReports() {
  const { tenant, person, reports, route, move } = useWorkspace()
  if (person.role === 'Partner') return <AccessDenied to={() => move('home')}/>
  if (route.id) {
    const report = reports.find(item => item.runId === route.id)
    if (!report) return <AccessDenied to={() => move('reports')}/>
    const receipt = visibleRuns(tenant, person).some(run => run.id === report.runId)
    return <>
      <Back label="Mission Reports" onClick={() => move('reports')}/>
      <article className="surface mission-report">
        <header><p>{report.agentName} · <time dateTime={report.createdAt}>{time(report.createdAt, tenant.timezone)}</time></p>
          <h1>{report.title}</h1></header>
        <section><h2>What happened</h2><p>{report.outcome}</p></section>
        <section><h2>Why it matters</h2><p>{report.impact}</p></section>
        {report.nextAction && <section><h2>Next step</h2><p>{report.nextAction}</p></section>}
        <footer>{receipt
          ? <a className="text-button" href={'#/' + tenant.id + '/activity/' + report.runId}>View run receipt <ArrowUpRight size={15}/></a>
          : 'The supporting run is private.'}</footer>
      </article>
    </>
  }
  return <>
    <PageTitle title="Mission Reports" description="Outcomes your Sydekyks have flagged for attention."/>
    <div className="surface">{reports.length ? reports.map(report => <MissionReportRow key={report.runId} report={report}/>)
      : <Empty icon={<FileText size={24}/>} title="No mission reports yet">Tell a Sydekyk when you’d like an update, such as a missed deadline or a result ready for review.</Empty>}</div>
  </>
}

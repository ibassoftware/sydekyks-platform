import { ChevronRight } from 'lucide-react'
import { useWorkspace } from './context'
import { time } from './domain'
import type { MissionReport } from './domain'

export function MissionReportRow({ report, preview = false }: { report: MissionReport; preview?: boolean }) {
  const { tenant } = useWorkspace()
  return <a className="list-row mission-report-row" href={'#/' + tenant.id + '/reports/' + report.runId}>
    <span className="row-text">
      <strong>{report.title}</strong>
      {preview && <span className="report-preview-text">{report.nextAction || report.impact}</span>}
      <small>{report.agentName} · <time dateTime={report.createdAt}>{time(report.createdAt, tenant.timezone)}</time></small>
    </span>
    <ChevronRight className="row-chevron" size={16} aria-hidden="true"/>
  </a>
}

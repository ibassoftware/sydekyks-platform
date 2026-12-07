import { useEffect, useState } from 'react'
import { Clock3 } from 'lucide-react'
import { api } from './api'
import { useWorkspace } from './context'
import type { Agent } from './domain'
import { Button, Field, Notice } from './ui'
import { useSingleFlight } from './interactions'

interface Schedule {
  revision: string; enabled: boolean; minutes: number; dailyAt: string | null; timezone: string; task: string;
  nextAt: string; lastAt: string | null; lastRun: string | null; lastOutcome: string | null
}

function formatDate(at: string, timezone: string) {
  return new Intl.DateTimeFormat(undefined,{dateStyle:'medium',timeStyle:'short',timeZone:timezone}).format(new Date(at))
}

export function AgentSchedule({agent}: {agent: Agent}) {
  const {tenant, move} = useWorkspace()
  const path = '/workspaces/'+encodeURIComponent(tenant.id)+'/agents/'+encodeURIComponent(agent.id)+'/schedule'
  const [saved,setSaved] = useState<Schedule | null>()
  const [cadence,setCadence] = useState('60')
  const [minutes,setMinutes] = useState('90')
  const [at,setAt] = useState('09:00')
  const [keepExistingTask,setKeepExistingTask] = useState(true)
  const published = agent.versions.find(version => version.number === agent.currentVersion)
  const [error,setError] = useState('')
  const [done,setDone] = useState('')
  const [reload,setReload] = useState(0)
  const flight = useSingleFlight()
  useEffect(() => {
    const controller = new AbortController()
    api<{schedule:Schedule|null}>(path,undefined,controller.signal).then(({schedule}) => {
      if (controller.signal.aborted) return
      setSaved(schedule); setKeepExistingTask(true); setError('')
      if (schedule) {
        setCadence(schedule.dailyAt ? 'daily' : [30,60,10080].includes(schedule.minutes) ? String(schedule.minutes) : 'custom')
        setMinutes(String(schedule.minutes)); setAt(schedule.dailyAt?.slice(0,5) ?? '09:00')
      }
    }).catch(e => {if (!controller.signal.aborted) setError(e.message)})
    return () => controller.abort()
  },[path,reload])
  const amount = Number(cadence === 'daily' ? 1440 : cadence === 'custom' ? minutes : cadence)
  const valid = Number.isSafeInteger(amount) && amount >= 30 && (cadence !== 'daily' || Boolean(at))
  const submit = (enable:boolean) => void flight.run(async () => {
    setDone('');setError('')
    try {
      const timing = !enable && saved ? saved : {minutes:amount,dailyAt:cadence === 'daily' ? at+':00' : null}
      const result = await api<{schedule:Schedule}>(path,{
        revision:saved?.revision ?? null, enabled:enable, minutes:timing.minutes, dailyAt:timing.dailyAt,
        ...(enable && saved?.task && !keepExistingTask ? {task:''} : {}),
      })
      setSaved(result.schedule);setDone(enable ? 'Schedule saved.' : 'Schedule paused.')
    } catch(e) {setError(e instanceof Error ? e.message : 'Could not save the schedule.')}
  })
  return <details className="agent-schedule">
    <summary><Clock3 size={18} aria-hidden="true"/><strong>Schedule</strong><span>{saved?.enabled ? 'Active' : saved ? 'Paused' : 'Off'}</span></summary>
    <div className="form-stack schedule-form">
      <p className="muted">Each run follows the agent’s latest published Job instructions and uses workspace Credits.</p>
      {error && <Notice tone="red">{error} <Button onClick={() => setReload(n=>n+1)}>Reload schedule</Button></Notice>}
      {saved === undefined ? !error && <p role="status">Loading schedule…</p> : <>
        <div className="schedule-fields"><Field label="Frequency"><select value={cadence} onChange={e=>setCadence(e.target.value)}>
          <option value="30">Every 30 minutes</option><option value="60">Hourly</option><option value="daily">Daily</option><option value="10080">Every 7 days</option><option value="custom">Custom interval</option>
        </select></Field>
        {cadence === 'custom' && <Field label="Interval in minutes" hint="Minimum 30 minutes"><input type="number" min="30" step="1" value={minutes} onChange={e=>setMinutes(e.target.value)}/></Field>}
        {cadence === 'daily' && <Field label={'Time in '+tenant.timezone}><input type="time" value={at} onChange={e=>setAt(e.target.value)}/></Field>}</div>
        {published && <details className="schedule-instructions">
          <summary>View published Job instructions · v{published.number}</summary>
          <p>{published.config.instructions}</p>
        </details>}
        {saved?.task && <div className="schedule-instructions">
          <label><input type="checkbox" checked={keepExistingTask} onChange={e=>setKeepExistingTask(e.target.checked)}/> Include the task previously saved with this schedule</label>
          <p>{saved.task}</p>
        </div>}
        {saved?.enabled && <p className="muted">Next run {formatDate(saved.nextAt,saved.timezone)} · {saved.timezone}</p>}
        {saved?.lastAt && <div className="actions"><span className="muted">Last run {formatDate(saved.lastAt,saved.timezone)} · {saved.lastOutcome}</span>{saved.lastRun && <Button onClick={()=>move('activity',saved.lastRun!)}>View receipt</Button>}</div>}
        <div className="actions"><Button variant="primary" disabled={!valid || flight.busy || agent.state!=='Active'} onClick={()=>submit(true)}>{flight.busy ? 'Saving…' : saved?.enabled ? 'Save schedule' : 'Start schedule'}</Button>
        {saved?.enabled && <Button disabled={flight.busy} onClick={()=>submit(false)}>Pause schedule</Button>}</div>
        {agent.state!=='Active' && <p className="muted">Publish and activate this agent to start a schedule.</p>}
        {done && <p className="muted" role="status">{done}</p>}
      </>}
    </div>
  </details>
}

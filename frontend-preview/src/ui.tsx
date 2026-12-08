import { useContext, useEffect, useRef } from 'react'
import type { ButtonHTMLAttributes, ReactNode } from 'react'
import { ArrowRight, CircleAlert, X } from 'lucide-react'
import { AppContext } from './context'
import { current, templates } from './domain'
import type { Agent, AgentConfig, Art, Person, RunStatus } from './domain'

export function Button({ className = '', variant = 'secondary', type = 'button', ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: 'primary' | 'secondary' | 'ghost' | 'danger' }) {
  return <button type={type} className={`button button-${variant} ${className}`} {...props} />
}

export function IconButton({ label, className = '', ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { label: string }) {
  return <button type="button" aria-label={label} title={label} className={`icon-button ${className}`} {...props} />
}

export function Brand({ compact = false }: { compact?: boolean }) {
  return <img className="brand" alt="Sydekyks" width={compact ? 40 : 132} height={compact ? 40 : 44}
    src={compact ? '/brand/sydekyks-cape-logo-square.png' : '/brand/sydekyks-cape-logo.png'}/>
}

export function PersonAvatar({ person, small = false }: { person: Person; small?: boolean }) {
  return <span aria-hidden="true" className={`person-avatar tone-${person.color} ${small ? 'avatar-small' : ''}`}>{person.name.split(' ').slice(0, 2).map(part => part[0]).join('').toUpperCase()}</span>
}

export function PortraitImage({ agent, art = 'rivet', size }: { agent?: Agent; art?: Art; size?: number }) {
  const preset = `/art/${art}-portrait.webp`
  const src = agent?.customPortrait ? '/api/agent-portraits/' + encodeURIComponent(agent.customPortrait) : preset
  return <img key={src} src={src} alt="" width={size} height={size} onError={event => {
    if (event.currentTarget.getAttribute('src') !== preset) event.currentTarget.src = preset
  }}/>
}

export function AgentAvatar({ agent, config, small = false, label = true }: { agent?: Agent; config?: AgentConfig; small?: boolean; label?: boolean }) {
  const value = config ?? (agent ? current(agent) : undefined)
  const tone = value ? templates[value.template].color : 'blue'
  return <span className={`agent-avatar tone-${tone} ${small ? 'avatar-small' : ''}`}>
    <PortraitImage agent={agent} art={value?.art}/>
    {label && <span className="ai-label">AI</span>}
  </span>
}

const statusTones: Record<string, string> = {
  Active: 'green', Completed: 'green', Connected: 'green', Ready: 'green', Approved: 'green',
  'Needs review': 'orange', Pending: 'orange', Uncertain: 'orange', 'Needs reconnect': 'orange', 'Needs text': 'orange',
  Blocked: 'red', Failed: 'red', Declined: 'red',
}
export function Status({ value }: { value: RunStatus | string }) {
  return <span className={`status status-${statusTones[value] ?? 'neutral'}`}><i />{value}</span>
}

export function PageTitle({ title, description, actions }: { title: string; description?: string; actions?: ReactNode }) {
  return <header className="page-heading"><div><h1>{title}</h1>{description && <p>{description}</p>}</div>{actions && <div className="actions">{actions}</div>}</header>
}

export function SectionTitle({ title, description, action, onAction }: { title: string; description?: string; action?: string; onAction?: () => void }) {
  return <div className="section-heading"><div><h2>{title}</h2>{description && <p>{description}</p>}</div>{action && <button className="text-button" type="button" onClick={onAction}>{action}<ArrowRight size={15}/></button>}</div>
}

export function Empty({ icon, title, children, action }: { icon: ReactNode; title: string; children: ReactNode; action?: ReactNode }) {
  return <div className="empty"><span className="empty-icon">{icon}</span><h3>{title}</h3><p>{children}</p>{action}</div>
}

export function Field({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return <label className="field"><span>{label}</span>{children}{hint && <small>{hint}</small>}</label>
}

export function Notice({ children, tone = 'orange' }: { children: ReactNode; tone?: 'orange' | 'blue' | 'red' }) {
  return <div className={`notice notice-${tone}`} role={tone === 'red' ? 'alert' : undefined}><CircleAlert size={17}/><div>{children}</div></div>
}

export function Modal({ title, description, close, children }: { title: string; description?: string; close: () => void; children: ReactNode }) {
  const error = useContext(AppContext)?.requestError
  const previousError = useRef(error)
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    const dialog = ref.current
    dialog?.showModal()
    dialog?.querySelector<HTMLElement>('[data-initial-focus]')?.focus()
    return () => dialog?.close()
  }, [])
  return <dialog ref={ref} className="modal" aria-label={title} onCancel={event => { event.preventDefault(); close() }} onClick={event => { if (event.target === event.currentTarget) close() }}>
    <div className="modal-header"><div><h2>{title}</h2>{description && <p>{description}</p>}</div><IconButton label="Close dialog" onClick={close}><X size={20}/></IconButton></div>
    {error && error !== previousError.current && <div className="modal-error"><Notice tone="red">{error.message}</Notice></div>}
    {children}
  </dialog>
}

export function Switch({ checked, onChange, label, disabled }: { checked: boolean; onChange: (checked: boolean) => void; label: string; disabled?: boolean }) {
  return <button type="button" aria-label={label} role="switch" aria-checked={checked} disabled={disabled} className="switch" onClick={() => onChange(!checked)}><span /></button>
}

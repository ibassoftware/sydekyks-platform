import { useEffect, useRef, useState } from 'react'
import type { KeyboardEvent as ReactKeyboardEvent } from 'react'
import { Activity, Bell, Building2, CircleAlert, Boxes, Check, ChevronDown, ChevronRight, ChevronsUpDown, CircleHelp, ClipboardCheck, FlaskConical, FileText, Home, Menu, Plug, Search, Settings, Users, X } from 'lucide-react'
import { AppContext } from './context'
import type { Route } from './context'
import { canChat, current, visibleAgents, visibleApprovals, visibleRuns } from './domain'
import type { Person, Tenant } from './domain'
import { api, ApiError } from './api'
import type { Mutation, Session, View } from './api'
import { AgentAvatar, Brand, Button, Field, IconButton, Modal, Notice, PersonAvatar } from './ui'
import { Pages } from './pages'
import { AccountSetup, PlatformAdmin } from './Platform'
import { notificationDefaults } from './Settings'
import { clearTabData, useSingleFlight } from './interactions'

const navigation = [
  { page: 'home', title: 'Overview', icon: Home },
  { page: 'agents', title: 'Agents', icon: Boxes },
  { page: 'approvals', title: 'Approvals', icon: ClipboardCheck },
  { page: 'reports', title: 'Mission Reports', icon: FileText },
  { page: 'activity', title: 'Activity', icon: Activity },
  { page: 'connections', title: 'Connections', icon: Plug },
  { page: 'people', title: 'People', icon: Users },
  { page: 'settings', title: 'Settings', icon: Settings },
]

function getRoute(): Route {
  const [workspace, page, id, tab] = window.location.hash.replace(/^#\/?/, '').split('/')
  if (page === 'knowledge' || (page === 'agents' && tab === 'knowledge')) {
    const next = page === 'knowledge' ? { workspace, page: 'connections' } : { workspace, page, id, tab: 'tools' }
    window.history.replaceState(null, '', path(next.workspace, next.page, next.id, next.tab))
    return next
  }
  return { workspace: workspace || '', page: page || 'home', id, tab }
}

function path(workspace: string, page = 'home', id?: string, tab?: string) {
  return '#/' + [workspace, page, id, tab].filter(Boolean).join('/')
}

const localServer = ['localhost', '127.0.0.1', '[::1]'].includes(window.location.hostname)

export function App() {
  if (window.location.pathname === '/setup' || window.location.pathname === '/activate') {
    return <AccountSetup activation={window.location.pathname === '/activate'}/>
  }
  if (localServer && window.location.port === '4179') return <div className="signin-layout"><div className="signin-card">
    <div className="signin-brand"><Brand/></div>
    <section className="surface panel form-stack">
      <div className="panel-heading"><h1>Open your Sydekyks workspace</h1><p>Sign in on the local workspace server.</p></div>
      <a className="button button-primary" href={'http://127.0.0.1:4181/' + window.location.hash}>Open Sydekyks<ChevronRight size={16}/></a>
    </section>
  </div></div>
  return <AlphaApp/>
}

function AlphaApp() {
  const [route, setRoute] = useState(getRoute)
  const [session, setSession] = useState<Session | null>()
  const [view, setView] = useState<View>()
  const [problem, setProblem] = useState('')
  const [reload, setReload] = useState(0)
  const [sessionRetry, setSessionRetry] = useState(0)
  const [sessionProblem, setSessionProblem] = useState('')

  useEffect(() => {
    const onHash = () => { setRoute(getRoute()); window.scrollTo(0, 0) }
    window.addEventListener('hashchange', onHash)
    return () => window.removeEventListener('hashchange', onHash)
  }, [])

  const signOut = () => {
    clearTabData()
    setView(undefined)
    setSession(null)
    setProblem('')
  }

  useEffect(() => {
    const abort = new AbortController()
    setSessionProblem('')
    api<Session>('/session', undefined, abort.signal).then(setSession).catch(error => {
      if (abort.signal.aborted) return
      if (error instanceof ApiError && error.status === 401) setSession(null)
      else setSessionProblem(error.message)
    })
    return () => abort.abort()
  }, [sessionRetry])

  const selected = session?.workspaces.find(item => item.id === route.workspace) ??
    (!route.workspace ? session?.workspaces[0] : undefined)

  useEffect(() => {
    if (!selected) return
    const abort = new AbortController()
    setProblem('')
    api<View>('/workspaces/' + encodeURIComponent(selected.id), undefined, abort.signal).then(setView).catch(error => {
      if (abort.signal.aborted) return
      if (error instanceof ApiError && error.status === 401) signOut()
      else setProblem(error.message)
    })
    return () => abort.abort()
  }, [selected?.id, reload])

  if (session === undefined) return <div className="signin-layout">
    {sessionProblem ? <div className="surface panel form-stack"><Notice tone="red">{sessionProblem}</Notice><Button onClick={() => setSessionRetry(value => value + 1)}>Retry</Button></div>
      : <p role="status">Checking your session…</p>}
  </div>
  if (session === null) return <SignIn problem={problem} onSession={value => {
    if (!value.workspaces.some(item => item.id === route.workspace) && value.workspaces[0]) {
      window.location.hash = path(value.workspaces[0].id)
      setRoute(getRoute())
    }
    setProblem('')
    setSession(value)
  }}/>
  if (!selected) return <div className="signin-layout"><div className="surface panel form-stack"><h1>Choose a workspace</h1>
    <p>This account can only open its assigned workspaces.</p>
    {session.workspaces.map(item => <a key={item.id} className="button button-secondary" href={path(item.id)}>{item.name}</a>)}
    <Button onClick={async () => { await api('/auth/logout', {}); signOut() }}>Sign out</Button>
  </div></div>
  if (problem || view?.tenant.id !== selected.id) return <div className="signin-layout"><div className="surface panel form-stack">
    {problem ? <><Notice tone="red">{problem}</Notice><Button onClick={() => setReload(value => value + 1)}>Retry</Button></> : <p role="status">Opening {selected.name}…</p>}
  </div></div>

  return <WorkspaceApp route={{ ...route, workspace: selected.id }} session={session} view={view} signOut={signOut}
    onView={next => setView(current => current?.tenant.id === next.tenant.id && current.person.id === next.person.id
      && current.revision <= next.revision ? next : current)}/>
}

function SignIn({ problem, onSession }: { problem: string; onSession: (session: Session) => void }) {
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [error, setError] = useState('')
  const signIn = useSingleFlight()
  const [firstAccount, setFirstAccount] = useState(false)
  useEffect(() => {
    const abort = new AbortController()
    api<{ setupAvailable: boolean }>('/onboarding/status', undefined, abort.signal).then(r => setFirstAccount(r.setupAvailable)).catch(() => {})
    return () => abort.abort()
  }, [])
  return <div className="signin-layout"><div className="signin-card">
    <div className="signin-brand"><Brand/></div>
    <form className="surface panel form-stack" onSubmit={async event => {
      event.preventDefault()
      await signIn.run(async () => {
        setError('')
        try {
          await api('/auth/login', { email, password })
          setPassword('')
          onSession(await api<Session>('/session'))
        } catch (failure) {
          setPassword('')
          setError(failure instanceof Error ? failure.message : 'Unable to sign in.')
        }
      })
    }}>
      <div className="panel-heading"><h1>Sign in to Sydekyks</h1><p>Use the email and password assigned to your workspace.</p></div>
      <Field label="Email address"><input required type="email" autoComplete="username" value={email} onChange={event => setEmail(event.target.value)}/></Field>
      <Field label="Password"><input required type="password" autoComplete="current-password" value={password} onChange={event => setPassword(event.target.value)}/></Field>
      {(error || problem) && <Notice tone="red">{error || problem}</Notice>}
      <Button type="submit" variant="primary" disabled={signIn.busy}>{signIn.busy ? 'Signing in…' : 'Sign in'}</Button>
      {firstAccount && <a href="/setup">Create the first administrator account</a>}
    </form>
  </div></div>
}

function WorkspaceApp({ route, session, view, signOut, onView }: {
  route: Route; session: Session; view: View; signOut: () => void; onView: (view: View) => void
}) {
  const { tenant, person } = view
  const [mobileNav, setMobileNav] = useState(false)
  const wasMobileNavOpen = useRef(false)
  const focusAfterDrawer = useRef<'toggle' | 'main'>('toggle')
  const mainRegion = useRef<HTMLElement>(null)
  const [menu, setMenu] = useState<'workspace' | 'person' | 'notifications' | null>(null)
  const [search, setSearch] = useState(false)
  const [query, setQuery] = useState('')
  const [help, setHelp] = useState(false)
  const [toast, setToast] = useState<{ message: string; error: boolean }>()
  const toastTimer = useRef<number | undefined>(undefined)
  const previousRoute = useRef(location.hash)
  const agents = visibleAgents(tenant, person)
  const pending = visibleApprovals(tenant, person).filter(item => item.status === 'Pending')
  const chatAgent = agents.find(item => item.id === route.id)
  const chatLayout = Boolean(route.page === 'chat' && chatAgent && chatAgent.state !== 'Draft' && canChat(person, chatAgent))
  const title = route.page === 'chat' ? 'Agent chats'
    : route.page === 'platform' ? 'Platform admin' : navigation.find(item => item.page === route.page)?.title ?? 'Workspace'
  const preferences = tenant.notifications[person.id] ?? notificationDefaults
  const runs = visibleRuns(tenant, person)
  const issueRuns = preferences.blocked ? runs.filter(item => ['Blocked', 'Failed', 'Uncertain'].includes(item.status)).slice(0, 3) : []
  const approvalAlerts = preferences.approvals ? pending.slice(0, 4) : []

  const closeDrawer = (focus: 'toggle' | 'main' = 'toggle') => {
    focusAfterDrawer.current = focus
    setMobileNav(false)
  }

  useEffect(() => {
    const desktop = window.matchMedia('(min-width: 761px)')
    const closeOnDesktop = () => { if (desktop.matches) closeDrawer('main') }
    desktop.addEventListener('change', closeOnDesktop)
    return () => desktop.removeEventListener('change', closeOnDesktop)
  }, [])

  useEffect(() => {
    const drawer = document.getElementById('workspace-sidebar')
    if (mobileNav) {
      drawer?.querySelector<HTMLElement>('.sidebar-close')?.focus({ preventScroll: true })
    } else if (wasMobileNavOpen.current) {
      const target = focusAfterDrawer.current === 'toggle'
        ? document.querySelector<HTMLElement>('.mobile-menu')
        : mainRegion.current
      target?.focus({ preventScroll: true })
    }
    wasMobileNavOpen.current = mobileNav
  }, [mobileNav])

  function keepFocusInDrawer(event: ReactKeyboardEvent<HTMLElement>) {
    if (!mobileNav || event.key !== 'Tab') return
    const links = [...event.currentTarget.querySelectorAll<HTMLElement>('a[href], button:not(:disabled)')]
      .filter(item => item.getClientRects().length && getComputedStyle(item).visibility === 'visible')
    const boundary = event.shiftKey ? links[0] : links.at(-1)
    if (document.activeElement === boundary) {
      event.preventDefault()
      const opposite = event.shiftKey ? links.at(-1) : links[0]
      opposite?.focus()
    }
  }


  useEffect(() => {
    const onHash = () => {
      const directlyOpened = previousRoute.current !== location.hash
      previousRoute.current = location.hash
      setMenu(null)
      closeDrawer('main')
      if (directlyOpened) window.scrollTo(0, 0)
    }
    const onKey = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault(); setSearch(open => !open); setQuery('')
      }
      if (event.key === 'Escape' && !document.querySelector('dialog[open]')) {
        if (menu) {
          setMenu(null)
          const selector = menu === 'person' ? '.profile-button'
            : menu === 'workspace' ? '.workspace-button' : '.notifications-wrap > button'
          document.querySelector<HTMLElement>(selector)?.focus()
        } else if (mobileNav) closeDrawer()
      }
    }
    window.addEventListener('hashchange', onHash)
    window.addEventListener('keydown', onKey)
    return () => { window.removeEventListener('hashchange', onHash); window.removeEventListener('keydown', onKey) }
  }, [menu, mobileNav])

  const move = (page: string, id?: string, tab?: string) => {
    window.location.hash = path(tenant.id, page, id, tab)
    setMenu(null)
    closeDrawer('main')
    setSearch(false)
  }
  const notify = (message: string, error = false) => {
    window.clearTimeout(toastTimer.current)
    setToast({ message, error })
    toastTimer.current = window.setTimeout(() => setToast(undefined), error ? 7500 : 4300)
  }
  const workspacePath = '/workspaces/' + encodeURIComponent(tenant.id)
  const refresh = async () => {
    try {
      onView(await api<View>(workspacePath))
      return true
    } catch (error) {
      if (error instanceof ApiError && error.status === 401) signOut()
      else notify(error instanceof Error ? error.message : 'Unable to reload the workspace.', true)
      return false
    }
  }
  const request = async <T,>(suffix: string, payload: object, success?: string, onError?: (error: ApiError) => void): Promise<T | undefined> => {
    try {
      setToast(undefined)
      const value = await api<Mutation<T>>(workspacePath + suffix, payload)
      onView(value.view)
      if (success) notify(success)
      return value.result
    } catch (error) {
      const failure = error instanceof ApiError ? error : new ApiError(0, 'The workspace could not complete this action.')
      if (failure.status === 401) signOut()
      else if (onError) onError(failure)
      else notify(failure.message, true)
      return undefined
    }
  }
  const change = <T,>(payload: object, success?: string, onError?: (error: ApiError) => void) => request<T>('/commands', payload, success, onError)
  const workspaceNav = navigation.filter(item => item.page !== 'reports' || person.role !== 'Partner')
  const managePages = new Set(['connections', 'people', 'settings'])
  const quickLinks = [
    ...workspaceNav.map(item => ({ title: item.title, description: 'Workspace', Icon: item.icon, open: () => move(item.page) })),
    ...agents.map(agent => ({ title: current(agent).name || 'Untitled agent', description: current(agent).job, Icon: Boxes, open: () => move('agents', agent.id) })),
  ].filter(item => `${item.title} ${item.description}`.toLowerCase().includes(query.toLowerCase().trim()))

  return <AppContext.Provider value={{ route, tenant, person, reports: view.missionReports ?? [], usage: view.creditSummary, requestError: toast?.error ? toast : undefined, move, change, request, refresh, notify }}>
    <a className="skip" href="#main-content" tabIndex={mobileNav ? -1 : undefined} aria-hidden={mobileNav || undefined}
      onClick={event => { event.preventDefault(); mainRegion.current?.focus() }}>Skip to content</a>
    {mobileNav && <div className="sidebar-backdrop" aria-hidden="true" onClick={() => closeDrawer()}/>}
    <aside id="workspace-sidebar" className={`sidebar ${mobileNav ? 'sidebar-open' : ''}`}
      role={mobileNav ? 'dialog' : undefined} aria-modal={mobileNav || undefined} aria-label={mobileNav ? 'Workspace navigation' : 'Workspace sidebar'}
      onKeyDown={keepFocusInDrawer}>
      <div className="sidebar-heading">
        <a aria-label="Sydekyks overview" className="brand-link" href={path(tenant.id)} onClick={() => closeDrawer('main')}><Brand/></a>
        <IconButton className="sidebar-close" label="Close navigation" onClick={() => closeDrawer()}><X size={22}/></IconButton>
      </div>
      <div className="workspace-wrap">
        <button className="workspace-button" aria-label="Switch workspace" aria-expanded={menu === 'workspace'} onClick={() => setMenu(menu === 'workspace' ? null : 'workspace')}>
          <span className={`workspace-avatar ${tenant.id === 'harbor' ? 'workspace-harbor' : ''}`}>{tenant.name.split(' ').map(part => part[0]).slice(0, 2).join('')}</span>
          <span className="sidebar-label"><strong>{tenant.name}</strong><small>Workspace</small></span><ChevronsUpDown size={16}/>
        </button>
        {menu === 'workspace' && <div className="popup sidebar-popup"><p>Switch workspace</p>{session.workspaces.map(item => <a href={path(item.id)} key={item.id} onClick={() => { setMenu(null); closeDrawer('main') }}><span>{item.name}</span>{tenant.id === item.id && <Check size={16}/>}</a>)}</div>}
      </div>
      <nav className="sidebar-nav" aria-label="Workspace">
        <p className="nav-label">Workspace</p>
        {workspaceNav.filter(item => !managePages.has(item.page)).map(item => <a key={item.page} href={path(tenant.id, item.page)} aria-current={route.page === item.page ? 'page' : undefined} onClick={() => closeDrawer('main')}><item.icon size={17}/><span>{item.title}</span>{item.page === 'approvals' && pending.length > 0 && <b>{pending.length}</b>}</a>)}
        <p className="nav-label">Agent chats</p>
        {person.role === 'Partner' ? <span className="rail-note">Partner access is for setup.</span> : agents.filter(agent => agent.state !== 'Draft').map(agent => <a key={agent.id} href={path(tenant.id, 'chat', agent.id)} aria-current={route.page === 'chat' && route.id === agent.id ? 'page' : undefined} onClick={() => closeDrawer('main')}><AgentAvatar agent={agent} small/><span>{current(agent).name}</span></a>)}
        {!agents.length && <span className="rail-note">No assigned agents</span>}
        <p className="nav-label">Manage</p>
        {session.platformAdmin && <a href={path(tenant.id,'platform')} aria-current={route.page==='platform'?'page':undefined} onClick={()=>closeDrawer('main')}><Building2 size={17}/><span>Platform admin</span></a>}
        {workspaceNav.filter(item => managePages.has(item.page)).map(item => <a key={item.page} href={path(tenant.id, item.page)} aria-current={route.page === item.page ? 'page' : undefined} onClick={() => closeDrawer('main')}><item.icon size={17}/><span>{item.title}</span></a>)}
      </nav>
      <div className="sidebar-foot">
        <button className="side-help" onClick={() => setHelp(true)}><CircleHelp size={17}/>About this workspace</button>
        <div className="profile-wrap">
          <button aria-label="Account menu" className="profile-button" aria-expanded={menu === 'person'} onClick={() => setMenu(menu === 'person' ? null : 'person')}><PersonAvatar person={person}/><span className="sidebar-label"><strong>{person.name}</strong><small>{session.platformAdmin ? 'Platform administrator' : person.role}</small></span><ChevronDown size={16}/></button>
          {menu === 'person' && <div className="popup sidebar-popup profile-popup"><p>{person.email}</p>
            <button onClick={async () => {
              try { await api('/auth/logout', {}); signOut() }
              catch (error) { notify(error instanceof Error ? error.message : 'Unable to sign out.', true) }
            }}>Sign out</button></div>}
        </div>
      </div>
    </aside>
    <div className={chatLayout ? 'app-body app-body-chat' : 'app-body'} inert={mobileNav}>
      <header className="topbar">
        <div className="breadcrumbs"><IconButton className="mobile-menu" label="Open navigation" aria-expanded={mobileNav} aria-controls="workspace-sidebar" onClick={() => {
          setMenu(null)
          setMobileNav(true)
        }}><Menu size={22}/></IconButton><span className="crumb-workspace">{tenant.name}</span><ChevronRight className="crumb-arrow" size={14}/><span aria-current="page">{title}</span></div>
        <div className="topbar-tools">
          {localServer && <span className="preview-tag"><FlaskConical size={14}/>Local server{tenant.managedMode === 'test' ? ' · Test AI' : ''}</span>}
          <button className="search-button" onClick={() => { setQuery(''); setSearch(true) }} aria-label="Search workspace"><Search size={17}/><span>Search</span><kbd>⌘ K</kbd></button>
          <div className="notifications-wrap">
            <IconButton label="Notifications" aria-expanded={menu === 'notifications'} onClick={() => setMenu(menu === 'notifications' ? null : 'notifications')}><Bell size={19}/>{(approvalAlerts.length > 0 || issueRuns.length > 0) && <i className="notification-dot"/>}</IconButton>
            {menu === 'notifications' && <div className="popup notification-popup"><p>Notifications</p>
              {approvalAlerts.map(item => <button key={item.id} onClick={() => move('approvals', item.id)}><ClipboardCheck size={17}/><span>{item.subject}<small>Waiting for review</small></span></button>)}
              {issueRuns.map(item => <button key={item.id} onClick={() => move('activity', item.id)}><CircleAlert size={17}/><span>{item.title}<small>{item.status}</small></span></button>)}
              {preferences.digest && <button onClick={() => move('activity')}><Activity size={17}/>Activity summary · {runs.filter(item => item.status === 'Completed').length} completed</button>}
              {!approvalAlerts.length && !issueRuns.length && !preferences.digest && <p className="plain-popup-text">You’re caught up.</p>}
              <button onClick={() => move('settings', 'notifications')}><Settings size={17}/>Notification settings</button></div>}
          </div>
        </div>
      </header>
      <main className={chatLayout ? 'main-content main-content-chat' : 'main-content'} id="main-content" ref={mainRegion} tabIndex={-1}>
        {route.page === 'platform' && session.platformAdmin ? <PlatformAdmin/> : <Pages key={[tenant.id, person.id, route.page, route.id].join('/')}/>}
      </main>
    </div>
    {search && <Modal title="Search workspace" close={() => setSearch(false)}><div className="modal-body"><div className="search-field"><Search size={18}/><input data-initial-focus aria-label="Search pages and agents" placeholder="Find a page or agent…" value={query} onChange={event => setQuery(event.target.value)}/></div>
      <div className="search-results">{quickLinks.map(item => <button key={item.description + item.title} onClick={item.open}><item.Icon size={18}/><span><strong>{item.title}</strong><small>{item.description}</small></span><ChevronRight size={16}/></button>)}{quickLinks.length === 0 && <p>No matching pages or agents.</p>}</div></div></Modal>}
    {help && <Modal title="About this workspace" close={() => setHelp(false)}><div className="modal-body prose"><p>Sign in with an account provisioned for the workspace. Workspace activity, settings and balances are stored on the workspace server.</p><p>Contact your workspace owner for help with access or billing.</p></div></Modal>}
    {toast && <div inert={mobileNav} className={`toast ${toast.error ? 'toast-error' : ''}`} role={toast.error ? 'alert' : 'status'}>{!toast.error && <Check size={18}/>}<span>{toast.message}</span><IconButton label="Dismiss message" onClick={() => setToast(undefined)}><X size={16}/></IconButton></div>}
  </AppContext.Provider>
}

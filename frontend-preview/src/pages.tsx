import { AccessDenied, Agents, Chat } from './Agents'
import { useWorkspace } from './context'
import { Connections, People } from './Manage'
import { Overview } from './Overview'
import { ActivityPage, Approvals } from './Reviews'
import { MissionReports } from './MissionReports'
import { SettingsPage } from './Settings'

export function Pages() {
  const { route, move } = useWorkspace()
  switch (route.page) {
    case 'home': return <Overview/>
    case 'agents': return <Agents/>
    case 'chat': return <Chat/>
    case 'approvals': return <Approvals/>
    case 'reports': return <MissionReports/>
    case 'activity': return <ActivityPage/>
    case 'connections': return <Connections/>
    case 'people': return <People/>
    case 'settings': return <SettingsPage/>
    default: return <AccessDenied to={() => move('home')}/>
  }
}

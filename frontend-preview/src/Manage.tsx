import { useState } from 'react'
import { UserPlus } from 'lucide-react'
import { AppCatalog } from './AppCatalog'
import { useWorkspace } from './context'
import { canConnect } from './domain'
import type { Connection, Role } from './domain'
import { Button, Field, Modal, PageTitle, PersonAvatar, Status } from './ui'

export function Connections() {
  const {tenant,person,change} = useWorkspace()
  const [revoke,setRevoke] = useState<Connection>()
  return <>
    <PageTitle title="Connections" description="Find apps and manage the accounts connected to this workspace."/>
    <div className="surface panel"><AppCatalog/></div>
    {canConnect(person) && tenant.connections.length > 0 && <details className="surface panel"><summary>Existing test accounts</summary>
      {tenant.connections.map(item => <div className="setting-row" key={item.id}><div><strong>{item.app}</strong><p>{item.account} · {item.status}</p></div>
        <div className="actions">{item.status === 'Connected' ? <>
          <Button onClick={() => change({op:'capture_state',connectionId:item.id,action:'test'},'Test account checked.')}>Test</Button>
          <Button onClick={() => setRevoke(item)}>Revoke test account</Button></> :
          <Button onClick={() => change({op:'capture_connect',app:item.app,account:item.account},'Test account reconnected.')}>Reconnect test account</Button>}</div></div>)}
    </details>}
    {revoke && <Modal title="Revoke test account?" description={revoke.account} close={() => setRevoke(undefined)}><div className="modal-body actions">
      <Button variant="danger" onClick={async () => {if (await change({op:'capture_state',connectionId:revoke.id,action:'revoke'},'Test account revoked.')) setRevoke(undefined)}}>Revoke</Button>
      <Button onClick={() => setRevoke(undefined)}>Cancel</Button></div></Modal>}
  </>
}

const roleDescriptions = {
  Owner: 'Manages the workspace, assignments, usage, and billing requests.',
  Builder: 'Creates agents and publishes agents assigned to them.',
  Member: 'Chats with assigned agents and reviews only designated actions.',
  Partner: 'Configures their assigned client’s connections and BYOK.',
} as const

export function People() {
  const { tenant, person, change } = useWorkspace()
  const [invite, setInvite] = useState(false)
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [role, setRole] = useState<Exclude<Role, 'Owner'>>('Member')
  const canManage = person.role === 'Owner'
  const updateRole = (id: string, newRole: Role) => change({ op: 'set_role', personId: id, role: newRole }, 'Workspace role updated.')
  return <>
    <PageTitle title="People" description="Manage workspace teammates and their role. Agent-by-agent permissions live in the agent builder." actions={canManage && <Button variant="primary" onClick={() => { setName(''); setEmail(''); setRole('Member'); setInvite(true) }}><UserPlus size={17}/>Invite teammate</Button>}/>
    <div className="review-detail">
      <div className="surface"><div className="people-title"><h2>Workspace team</h2><span>{tenant.people.filter(item => !item.invited).length} active</span></div>
        {tenant.people.map(item => <div className="person-row" key={item.id}><PersonAvatar person={item}/><span className="row-text"><strong>{item.name}{item.id === person.id ? ' (you)' : ''}</strong><small>{item.email}</small></span>
          {canManage && item.role !== 'Owner' ? <select aria-label={'Role for ' + item.name} value={item.role} onChange={event => updateRole(item.id, event.target.value as Role)}><option>Builder</option><option>Member</option><option>Partner</option></select> : <span className="version-label">{item.role}</span>}
          {item.invited && <Status value="Awaiting provisioning"/>}
        </div>)}
      </div>
      <aside className="surface panel"><div className="panel-heading"><h2>Workspace roles</h2></div><dl className="role-list">{Object.entries(roleDescriptions).map(([name, description]) => <div key={name}><dt>{name}</dt><dd>{description}</dd></div>)}</dl></aside>
    </div>
    {invite && <Modal title="Invite a teammate" description="The workspace records the invitation. An operator provisions the account manually." close={() => setInvite(false)}>
      <form className="modal-body form-stack" onSubmit={async event => {
        event.preventDefault()
        const invited = await change({ op: 'invite', name, email, role }, 'Invitation recorded for manual provisioning.')
        if (invited) setInvite(false)
      }}>
        <Field label="Full name"><input value={name} onChange={event => setName(event.target.value)} required maxLength={60}/></Field>
        <Field label="Email address"><input value={email} onChange={event => setEmail(event.target.value)} type="email" required placeholder="name@studio.example"/></Field>
        <Field label="Role"><select value={role} onChange={event => setRole(event.target.value as typeof role)}><option>Member</option><option>Builder</option><option>Partner</option></select></Field>
        <div className="actions"><Button variant="primary" type="submit">Create invitation</Button><Button onClick={() => setInvite(false)}>Cancel</Button></div>
      </form>
    </Modal>}
  </>
}

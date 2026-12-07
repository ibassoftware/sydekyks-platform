import { useState } from 'react'
import { Check } from 'lucide-react'
import { useWorkspace } from './context'
import type { Approval } from './domain'
import { canReview } from './domain'
import { useSingleFlight } from './interactions'
import { Button, Modal, Notice } from './ui'

export function ApproveButton({ approval, disabled, onApproved }: {
  approval: Approval; disabled?: boolean; onApproved?: () => void
}) {
  const { tenant, person, change, refresh } = useWorkspace()
  const [revision, setRevision] = useState<number>()
  const action = useSingleFlight()
  if (approval.status !== 'Pending' || !canReview(tenant, person, approval)) return null
  const decision = approval.kind === 'decision'
  const stale = revision !== approval.revision
  const close = () => { if (!action.busy) setRevision(undefined) }
  const confirm = () => action.run(async () => {
    if (stale || revision === undefined) return
    const done = await change({ op: 'review_approval', approvalId: approval.id, revision, approve: true },
      decision ? 'Review approved.' : 'Email approved and captured locally.')
    if (done) {
      setRevision(undefined)
      onApproved?.()
    } else {
      await refresh()
    }
  })
  return <>
    <Button variant="primary" disabled={disabled || action.busy} onClick={() => setRevision(approval.revision)}>
      <Check size={16}/>{decision ? 'Approve' : 'Approve email'}
    </Button>
    {revision !== undefined && <Modal title={decision ? 'Approve this proposal?' : 'Approve this email?'}
      description={decision ? 'Record your decision on the revision below. Any delivery is a separate action.' : 'Review the exact revision that will be captured by the local mailbox.'} close={close}>
      <div className="modal-body form-stack">
        {stale ? <Notice tone="red">The draft changed. Close this dialog and review the current revision.</Notice> : <>
          <dl className="receipt-details">
            {approval.sender && <div><dt>From</dt><dd>{approval.sender}</dd></div>}
            {approval.recipient && <div><dt>{decision ? 'Proposed recipient' : 'To'}</dt><dd>{approval.recipient}</dd></div>}
            <div><dt>Subject</dt><dd>{approval.subject}</dd></div>
          </dl>
          <div className="mail-message confirmation-message">{approval.body}</div>
        </>}
        <div className="actions">
          <Button variant="primary" disabled={action.busy || stale} onClick={() => void confirm()}>
            <Check size={16}/>{action.busy ? 'Confirming…' : decision ? 'Confirm approval' : 'Confirm capture'}
          </Button>
          <Button data-initial-focus disabled={action.busy} onClick={close}>Back to draft</Button>
        </div>
      </div>
    </Modal>}
  </>
}

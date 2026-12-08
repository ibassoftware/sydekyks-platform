import { useId, useRef, useState } from 'react'
import { Check } from 'lucide-react'
import heroPortraits from '../../alpha-server/hero-portraits.json'
import { useWorkspace } from './context'
import type { Agent, Art } from './domain'
import { useSingleFlight } from './interactions'
import { Button, Modal, Notice, PortraitImage } from './ui'

const heroes = Object.keys(heroPortraits) as Art[]
const maxBytes = 6 * 1024 * 1024

export function HeroPortraitPicker({ agent, value, onChange }: { agent: Agent; value: Art; onChange: (hero: Art) => void }) {
  const { request } = useWorkspace()
  const [selection, setSelection] = useState<Art | null>(null)
  const [error, setError] = useState('')
  const flight = useSingleFlight()
  const fileInput = useRef<HTMLInputElement>(null)
  const help = useId()
  const path = '/agents/' + encodeURIComponent(agent.id) + '/portrait'

  const changePortrait = (file?: File) => void flight.run(async () => {
    setError('')
    if (file && (file.size < 1 || file.size > maxBytes)) {
      setError('Choose an image up to 6 MB.')
      return
    }
    await request(file ? path : path + '/remove', file ?? {},
      file ? 'Portrait uploaded.' : 'Preset portrait restored.', reason => setError(reason.message))
  })

  return <fieldset className="portrait-picker">
    <legend>Hero portrait</legend>
    <div className="portrait-current">
      <PortraitImage agent={agent} art={value} size={50}/>
      <strong>{agent.customPortrait ? 'Uploaded portrait' : heroPortraits[value]}</strong>
      <div className="actions">
        {agent.customPortrait
          ? <Button disabled={flight.busy} onClick={() => changePortrait()}>Use preset</Button>
          : <Button disabled={flight.busy} aria-haspopup="dialog" onClick={() => setSelection(value)}>Choose preset</Button>}
        <Button disabled={flight.busy} aria-describedby={help} onClick={() => fileInput.current?.click()}>
          {flight.busy ? 'Updating…' : agent.customPortrait ? 'Replace image' : 'Upload image'}
        </Button>
        <input hidden ref={fileInput} type="file" aria-label="Portrait image" accept="image/jpeg,image/png,image/webp" onChange={event => {
          const file = event.currentTarget.files?.[0]
          event.currentTarget.value = ''
          if (file) changePortrait(file)
        }}/>
      </div>
    </div>
    <p id={help} className="portrait-upload-help">JPEG, PNG or WebP up to 6 MB. Images are cropped to a square.</p>
    {error && <Notice tone="red">{error}</Notice>}
    {selection !== null && <Modal title="Choose a hero portrait" close={() => setSelection(null)}>
      <div className="portrait-grid" role="radiogroup" aria-label="Hero portraits">
        {heroes.map(hero => <label key={hero} className="portrait-option">
          <input type="radio" name="hero-portrait" value={hero} checked={selection === hero}
            onChange={() => setSelection(hero)}/>
          <img src={`/art/${hero}-portrait.webp`} alt="" width="80" height="80" loading="lazy" decoding="async"/>
          <span>{heroPortraits[hero]}</span>
          {selection === hero && <i aria-hidden="true"><Check size={12}/></i>}
        </label>)}
      </div>
      <div className="portrait-actions"><Button onClick={() => setSelection(null)}>Cancel</Button>
        <Button variant="primary" onClick={() => { onChange(selection); setSelection(null) }}>Use portrait</Button></div>
    </Modal>}
  </fieldset>
}

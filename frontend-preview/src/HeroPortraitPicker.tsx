import { useState } from 'react'
import { Check } from 'lucide-react'
import heroPortraits from '../../alpha-server/hero-portraits.json'
import type { Art } from './domain'
import { Button, Modal } from './ui'

const heroes = Object.keys(heroPortraits) as Art[]

export function HeroPortraitPicker({ value, onChange }: { value: Art; onChange: (hero: Art) => void }) {
  const [selection, setSelection] = useState<Art | null>(null)
  return <fieldset className="portrait-picker">
    <legend>Hero portrait</legend>
    <div className="portrait-current">
      <img src={`/art/${value}-portrait.webp`} alt="" width="50" height="50"/>
      <strong>{heroPortraits[value]}</strong>
      <Button aria-haspopup="dialog" onClick={() => setSelection(value)}>Choose portrait</Button>
    </div>
    {selection !== null && <Modal title="Choose a hero portrait" close={() => setSelection(null)}>
      <div className="portrait-grid" role="radiogroup" aria-label="Hero portraits">
        {heroes.map(hero => <label key={hero} className="portrait-option">
          <input type="radio" name="hero-portrait" value={hero} checked={selection === hero}
            data-initial-focus={value === hero || undefined} onChange={() => setSelection(hero)}/>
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

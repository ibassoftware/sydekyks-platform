import { lazy, memo, Suspense, useEffect, useRef, useState, type ComponentType } from 'react'
import Markdown, { type Components } from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { visit } from 'unist-util-visit'
import type { Root } from 'mdast'
import { Check, Copy } from 'lucide-react'
import './agent-reply.css'

// The source stays readable and copyable while the browser loads language grammars.
const HighlightedSource = lazy<ComponentType<{ source: string; language: string }>>(() => import('./highlightSource').catch(() => ({
  default: ({ source }) => <>{source}</>,
})))

const languageNames: Record<string, string> = {
  python: 'Python', py: 'Python', javascript: 'JavaScript', js: 'JavaScript',
  typescript: 'TypeScript', ts: 'TypeScript', bash: 'Bash', sh: 'Shell', rust: 'Rust',
  sql: 'SQL', json: 'JSON', yaml: 'YAML', yml: 'YAML', css: 'CSS', html: 'HTML', xml: 'XML',
}

function CodeBlock({ source, language }: { source: string; language: string }) {
  const [status, setStatus] = useState<'idle' | 'copied' | 'select'>('idle')
  const code = useRef<HTMLElement>(null)
  useEffect(() => {
    if (status === 'idle') return
    const timeout = window.setTimeout(() => setStatus('idle'), 2500)
    return () => window.clearTimeout(timeout)
  }, [status])
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(source)
      setStatus('copied')
    } catch {
      const selection = window.getSelection()
      if (selection && code.current) {
        const range = document.createRange()
        range.selectNodeContents(code.current)
        selection.removeAllRanges()
        selection.addRange(range)
      }
      setStatus('select')
    }
  }
  const name = language.toLowerCase()
  const label = Object.hasOwn(languageNames, name) ? languageNames[name] : language || 'Code'
  return <div className="reply-code">
    <div className="reply-code-toolbar">
      <span>{label}</span>
      <button type="button" onClick={copy} aria-label="Copy code">
        {status === 'copied' ? <Check size={14} aria-hidden="true"/> : <Copy size={14} aria-hidden="true"/>}
        <span role="status">{status === 'copied' ? 'Copied' : status === 'select' ? 'Use system copy' : 'Copy code'}</span>
      </button>
    </div>
    <pre tabIndex={0} aria-label={language ? label + ' code' : 'Code'}><code ref={code}>{language
      ? <Suspense fallback={source}><HighlightedSource source={source} language={language}/></Suspense>
      : source}</code></pre>
  </div>
}

// Citations have their own UI below the reply. Preserve their literal spelling inside code.
function removeCitations(sourceIds: string[]) {
  const known = new Set(sourceIds)
  return (tree: Root) => {
    visit(tree, 'text', node => {
      node.value = node.value.replace(/ ?\[source:([^\]]+)\]/g,
        (original, id: string) => known.has(id) ? '' : original)
    })
  }
}

const components: Components = {
  pre({ node, children }) {
    const code = node?.children[0]
    if (code?.type !== 'element' || code.tagName !== 'code') return <pre>{children}</pre>
    const classes = code.properties.className
    const langClass = Array.isArray(classes) && classes.find(c => typeof c === 'string' && c.startsWith('language-'))
    const language = typeof langClass === 'string' ? langClass.slice(9) : ''
    // The Markdown renderer appends one newline when turning a code node into HTML.
    const source = code.children.map(c => c.type === 'text' ? c.value : '').join('').replace(/\n$/, '')
    return <CodeBlock source={source} language={language}/>
  },
  table({ children }) {
    return <div className="reply-table" tabIndex={0} role="region" aria-label="Response table"><table>{children}</table></div>
  },
  a({ href, children }) {
    return href && /^https?:\/\//i.test(href)
      ? <a href={href} target="_blank" rel="noopener noreferrer">{children}</a>
      : <>{children}</>
  },
  // Attachments are rendered separately by verified file ID. Never fetch inline model-generated images.
  img({ alt }) { return alt || null },
  h1({ children }) { return <h3>{children}</h3> },
  h2({ children }) { return <h3>{children}</h3> },
  h3({ children }) { return <h4>{children}</h4> },
}

export const AgentReply = memo(function AgentReply({ text, citations }: { text: string; citations?: {sourceId: string}[] }) {
  return <div className="agent-reply"><Markdown components={components}
    remarkPlugins={citations?.length ? [remarkGfm, [removeCitations, citations.map(c => c.sourceId)]] : [remarkGfm]}>
    {text}
  </Markdown></div>
})

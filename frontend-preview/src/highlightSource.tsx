import { memo, type ReactNode } from 'react'
import type { RootContent } from 'hast'
import { createLowlight } from 'lowlight'
import bash from 'highlight.js/lib/languages/bash'
import css from 'highlight.js/lib/languages/css'
import javascript from 'highlight.js/lib/languages/javascript'
import json from 'highlight.js/lib/languages/json'
import python from 'highlight.js/lib/languages/python'
import rust from 'highlight.js/lib/languages/rust'
import sql from 'highlight.js/lib/languages/sql'
import typescript from 'highlight.js/lib/languages/typescript'
import xml from 'highlight.js/lib/languages/xml'
import yaml from 'highlight.js/lib/languages/yaml'

const grammar = createLowlight({ bash, css, javascript, json, python, rust, sql, typescript, xml, yaml })

function renderToken(node: RootContent, index: number): ReactNode {
  if (node.type === 'text') return node.value
  if (node.type !== 'element') return null
  const classes = node.properties.className
  return <span key={index} className={Array.isArray(classes) ? classes.join(' ') : undefined}>{node.children.map(renderToken)}</span>
}

export default memo(function HighlightedSource({ source, language }: { source: string; language: string }) {
  const name = language.toLowerCase()
  if (!grammar.registered(name)) return source
  return grammar.highlight(name, source).children.map(renderToken)
})

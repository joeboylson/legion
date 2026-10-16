// The deployment log, newest last, reloaded whenever anything changes.

import { useEffect, useState } from 'react'

import type { Entry } from '@/generated/Entry'
import { clockTime, entryKindLabel, entryRecipient, missionTail } from '@/lib/format'
import { askFor } from '@/lib/legion'

const ALL_ENTRIES = { mission: null, position: null, kinds: null, since_ms: null, open_questions: false }

export function LogTab({ deploymentId, changeCount }: { deploymentId: string; changeCount: number }) {
  const [entries, setEntries] = useState<Entry[]>([])
  const [problem, setProblem] = useState<string>()

  useEffect(() => {
    askFor('entries', { name: 'log.read', data: { filter: ALL_ENTRIES } }, { deployment: deploymentId })
      .then(reply => {
        setEntries(reply.entries)
        setProblem(undefined)
      })
      .catch((error: unknown) => setProblem(String(error)))
  }, [deploymentId, changeCount])

  if (problem !== undefined) return <p className="text-danger">{problem}</p>
  return (
    <ol className="m-0 flex max-w-none list-none flex-col p-0 font-mono">
      {entries.map(entry => (
        <li key={entry.id} className="m-0 grid grid-cols-[var(--space-8)_1fr] gap-3 border-b border-border px-0 py-1">
          <span className="text-muted-foreground">{clockTime(entry.at_ms)}</span>
          <span>
            <span className="text-muted-foreground">
              {entry.from}
              {entryRecipient(entry)} {entryKindLabel(entry)}
              {entry.mission !== null && ` m${missionTail(entry.mission)}`}:{' '}
            </span>
            <span className="whitespace-pre-wrap font-sans">{entry.text}</span>
          </span>
        </li>
      ))}
    </ol>
  )
}

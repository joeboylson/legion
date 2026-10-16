// The envelopes the app sends and reads (docs/actions.md): each action it
// takes goes out as one, from the admin, and comes back as a result tied to
// it by `reply_to`; what happens arrives as events.

import type { Action } from '@/generated/Action'
import type { Envelope } from '@/generated/Envelope'
import type { Reply } from '@/generated/Reply'
import type { Subject } from '@/generated/Subject'
import type { Via } from '@/generated/Via'

import { newUlid } from './ulid'

// Owned by legion-proto (ENVELOPE_VERSION).
const ENVELOPE_VERSION = 1

export type EventEnvelope = Extract<Envelope, { type: 'event' }>
export type ResultEnvelope = Extract<Envelope, { type: 'result' }>

const NO_SUBJECT: Subject = { folder: null, deployment: null, mission: null, part: null, position: null }

// An action from the admin, `via` the app's window or a browser tab, with a fresh ID.
export const actionEnvelope = (action: Action, about: Partial<Subject>, via: Via, id: string = newUlid(), at: number = Date.now()): Envelope => ({
  v: ENVELOPE_VERSION,
  id,
  at,
  actor: { kind: 'admin', machine: null, deployment: null, position: null, via },
  subject: { ...NO_SUBJECT, ...about },
  cause: null,
  type: 'action',
  ...action,
})

export const isEvent = (envelope: Envelope): envelope is EventEnvelope => envelope.type === 'event'

export const isResult = (envelope: Envelope): envelope is ResultEnvelope => envelope.type === 'result'

// A result's reply, or its error thrown.
export const replyOf = (result: ResultEnvelope): Reply => {
  if ('error' in result.outcome) throw new Error(result.outcome.error)
  return result.outcome.ok
}

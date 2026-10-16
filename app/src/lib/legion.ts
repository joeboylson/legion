// Talking to legiond, the same way from every screen whether the app runs
// in its own window or in a browser tab: each action goes out as an
// envelope from the admin, and events come back as envelopes.

import type { Action } from '@/generated/Action'
import type { Reply } from '@/generated/Reply'
import type { Subject } from '@/generated/Subject'

import { actionEnvelope, type EventEnvelope } from './envelopes'
import { browserConnection } from './legion-browser'
import { isInAppWindow, type StopListening } from './legion-connection'
import { windowConnection } from './legion-window'

const connection = isInAppWindow() ? windowConnection : browserConnection

// Takes `action`, about the IDs in `about` (docs/actions.md says which each needs).
export const askLegion = (action: Action, about: Partial<Subject> = {}): Promise<Reply> => connection.ask(actionEnvelope(action, about, connection.via))

type ReplyOf<Kind extends Reply['type']> = Extract<Reply, { type: Kind }>

// Asks, and checks the reply is the kind expected.
export const askFor = async <Kind extends Reply['type']>(kind: Kind, action: Action, about: Partial<Subject> = {}): Promise<ReplyOf<Kind>> => {
  const reply = await askLegion(action, about)
  if (reply.type !== kind) throw new Error(`legiond answered ${reply.type}, not ${kind}`)
  return reply as ReplyOf<Kind>
}

export const onLegionEvent = (handle: (event: EventEnvelope) => void): Promise<StopListening> => connection.onEvent(handle)

export const onConnectionChange = (handle: (isConnected: boolean) => void): Promise<StopListening> => connection.onConnectionChange(handle)

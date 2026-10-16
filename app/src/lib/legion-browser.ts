// A browser tab's way to legiond: its WebSocket, on the same local address
// that served the page. One connection carries every request and, once it
// asks to watch, every event. It comes back by itself when legiond
// restarts, so the tab can stay open.

import type { Envelope } from '@/generated/Envelope'
import type { Reply } from '@/generated/Reply'

import { actionEnvelope, isEvent, isResult, replyOf, type EventEnvelope } from './envelopes'
import type { LegionConnection, StopListening } from './legion-connection'

// The same wait as the window's back end.
const RECONNECT_DELAY_MS = 2000
// Owned by legiond (WEBSOCKET_ROUTE).
const WEBSOCKET_PATH = '/ws'
// legiond takes everything from a browser tab as from the web, whatever it says.
const BROWSER_VIA = 'web'

type Waiting = { resolve: (reply: Reply) => void; reject: (problem: Error) => void }

// The connection is I/O and its state lives here, shared by every screen.
const waiting = new Map<string, Waiting>()
const eventHandlers = new Set<(event: EventEnvelope) => void>()
const connectionHandlers = new Set<(isConnected: boolean) => void>()
let opening: Promise<WebSocket> | undefined

export const socketAddress = (pageLocation: Pick<Location, 'host'>): string => `ws://${pageLocation.host}${WEBSOCKET_PATH}`

// Settles the action a result answers; events go to every listener. The
// actions Legion takes on its own are sent too, and need nothing here.
export const handleEnvelope = (envelope: Envelope): void => {
  if (isEvent(envelope)) return eventHandlers.forEach(handle => handle(envelope))
  if (!isResult(envelope) || envelope.reply_to === null) return
  const request = waiting.get(envelope.reply_to)
  if (request === undefined) return
  waiting.delete(envelope.reply_to)
  try {
    request.resolve(replyOf(envelope))
  } catch (problem) {
    request.reject(problem as Error)
  }
}

const tellConnection = (isConnected: boolean) => connectionHandlers.forEach(handle => handle(isConnected))

const send = (socket: WebSocket, envelope: Envelope) => socket.send(JSON.stringify(envelope))

const connect = (): Promise<WebSocket> => {
  if (opening !== undefined) return opening
  opening = new Promise((resolve, reject) => {
    const socket = new WebSocket(socketAddress(window.location))
    socket.onopen = () => {
      send(socket, actionEnvelope({ name: 'events.watch', data: {} }, {}, BROWSER_VIA))
      tellConnection(true)
      resolve(socket)
    }
    socket.onmessage = message => handleEnvelope(JSON.parse(String(message.data)) as Envelope)
    socket.onclose = () => {
      opening = undefined
      const lost = [...waiting.values()]
      waiting.clear()
      lost.forEach(request => request.reject(new Error('lost the connection to legiond')))
      tellConnection(false)
      reject(new Error("can't reach legiond"))
      setTimeout(() => void connect().catch(() => undefined), RECONNECT_DELAY_MS)
    }
  })
  return opening
}

const listenTo = <Handler>(handlers: Set<Handler>, handle: Handler): Promise<StopListening> => {
  handlers.add(handle)
  void connect().catch(() => undefined)
  return Promise.resolve(() => void handlers.delete(handle))
}

export const browserConnection: LegionConnection = {
  via: BROWSER_VIA,
  ask: async envelope => {
    const socket = await connect()
    const reply = new Promise<Reply>((resolve, reject) => waiting.set(envelope.id, { resolve, reject }))
    send(socket, envelope)
    return reply
  },
  onEvent: handle => listenTo(eventHandlers, handle),
  onConnectionChange: handle => listenTo(connectionHandlers, handle),
}

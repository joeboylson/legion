// How the screens reach legiond, whichever way the app runs: in its Tauri
// window, or in a browser tab served by legiond itself.

import type { Envelope } from '@/generated/Envelope'
import type { Reply } from '@/generated/Reply'
import type { Via } from '@/generated/Via'

import type { EventEnvelope } from './envelopes'

export type StopListening = () => void

export type LegionConnection = {
  // How this connection's actions reach legiond.
  via: Via
  ask: (action: Envelope) => Promise<Reply>
  onEvent: (handle: (event: EventEnvelope) => void) => Promise<StopListening>
  onConnectionChange: (handle: (isConnected: boolean) => void) => Promise<StopListening>
}

// Tauri puts this on the window; a browser tab doesn't have it.
const TAURI_MARKER = '__TAURI_INTERNALS__'

export const isInAppWindow = (): boolean => typeof window !== 'undefined' && TAURI_MARKER in window

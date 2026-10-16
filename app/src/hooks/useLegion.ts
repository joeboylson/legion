// Everything the screen shows, kept current: loaded once, then again
// whenever legiond reports a change.

import { useCallback, useEffect, useRef, useState } from 'react'

import type { Folder } from '@/generated/Folder'
import type { Deployment } from '@/generated/Deployment'
import type { PipelineDetail } from '@/generated/PipelineDetail'
import type { SessionInfo } from '@/generated/SessionInfo'
import type { Channels } from '@/generated/Channels'
import { askFor, onConnectionChange, onLegionEvent } from '@/lib/legion'
import type { DeploymentSnapshot } from '@/lib/escalations'

// Changes come in bursts (a handoff is several entries); load once per burst.
const RELOAD_DELAY_MS = 233

export type LegionData = {
  isConnected: boolean
  folders: Folder[]
  snapshots: DeploymentSnapshot[]
  // The channel this machine hosts and the ones it subscribes to; none
  // from a legiond older than channels.
  channels?: Channels
  problem?: string
  // Bumps on every change, for views that load their own data.
  changeCount: number
  reload: () => void
}

// Each pipeline, by folder and then pipeline name.
type Pipelines = ReadonlyMap<string, ReadonlyMap<string, PipelineDetail>>

const loadPipelines = async (folderPaths: readonly string[]): Promise<Pipelines> => {
  const details = await Promise.all(folderPaths.map(folder => askFor('folder_detail', { name: 'folder.read', data: {} }, { folder })))
  return new Map(details.map(({ detail }) => [detail.folder.path, new Map(detail.pipelines.map(pipeline => [pipeline.name, pipeline]))]))
}

const loadDeploymentSnapshot = async (
  deployment: Deployment,
  allSessions: readonly SessionInfo[],
  pipelines: Pipelines,
): Promise<DeploymentSnapshot> => {
  const sessions = allSessions.filter(session => session.deployment === deployment.id)
  const pipeline = pipelines.get(deployment.folder)?.get(deployment.pipeline)
  const isOpen = deployment.closed_ms === null
  // Closed: its missions, and the questions left unanswered when it closed,
  // are still worth reading; its suggestions went to a commander that's gone.
  const [missionsReply, questionsReply, suggestionsReply] = await Promise.all([
    askFor('missions', { name: 'mission.list', data: {} }, { deployment: deployment.id }),
    askFor('entries', { name: 'log.read', data: { filter: { mission: null, position: null, kinds: null, since_ms: null, open_questions: true } } }, { deployment: deployment.id }),
    isOpen
      ? askFor(
          'entries',
          { name: 'log.read', data: { filter: { mission: null, position: null, kinds: ['suggestion'], since_ms: null, open_questions: false } } },
          { deployment: deployment.id },
        )
      : { entries: [] },
  ])
  return {
    deployment,
    sessions,
    pipelineOperators: pipeline?.operators ?? [],
    pipelineSteps: pipeline?.decisions ?? [],
    missions: missionsReply.missions,
    openQuestions: questionsReply.entries,
    suggestions: suggestionsReply.entries,
  }
}

// A legiond older than channels may never answer the channel request, so
// it's given up on after a while rather than holding up everything else.
const CHANNELS_WAIT_MS = 2000

const loadChannels = (): Promise<Channels | undefined> =>
  Promise.race([
    askFor('channels', { name: 'channel.status', data: {} })
      .then(reply => reply.channels)
      .catch(() => undefined),
    new Promise<undefined>(resolve => window.setTimeout(() => resolve(undefined), CHANNELS_WAIT_MS)),
  ])

const loadEverything = async (): Promise<{ folders: Folder[]; snapshots: DeploymentSnapshot[]; channels?: Channels }> => {
  const [foldersReply, deploymentsReply, sessionsReply, channels] = await Promise.all([
    askFor('folders', { name: 'folder.list', data: {} }),
    askFor('deployments', { name: 'deployment.list', data: {} }),
    askFor('sessions', { name: 'session.list', data: {} }),
    loadChannels(),
  ])
  const pipelines = await loadPipelines([...new Set(deploymentsReply.deployments.map(deployment => deployment.folder))])
  const snapshots = await Promise.all(
    deploymentsReply.deployments.map(deployment => loadDeploymentSnapshot(deployment, sessionsReply.sessions, pipelines)),
  )
  return { folders: foldersReply.folders, snapshots, channels }
}

export const useLegion = (): LegionData => {
  const [isConnected, setIsConnected] = useState(false)
  const [folders, setFolders] = useState<Folder[]>([])
  const [snapshots, setSnapshots] = useState<DeploymentSnapshot[]>([])
  const [channels, setChannels] = useState<Channels>()
  const [problem, setProblem] = useState<string>()
  const [changeCount, setChangeCount] = useState(0)
  const pendingReload = useRef<number | undefined>(undefined)

  const reload = useCallback(() => {
    window.clearTimeout(pendingReload.current)
    pendingReload.current = window.setTimeout(() => {
      loadEverything()
        .then(loaded => {
          setFolders(loaded.folders)
          setSnapshots(loaded.snapshots)
          setChannels(loaded.channels)
          setIsConnected(true)
          setProblem(undefined)
          setChangeCount(count => count + 1)
        })
        .catch((error: unknown) => {
          setIsConnected(false)
          setProblem(String(error))
        })
    }, RELOAD_DELAY_MS)
  }, [])

  useEffect(() => {
    reload()
    const stopEvents = onLegionEvent(() => reload())
    const stopConnection = onConnectionChange(connected => {
      setIsConnected(connected)
      if (connected) reload()
    })
    return () => {
      void stopEvents.then(stop => stop())
      void stopConnection.then(stop => stop())
    }
  }, [reload])

  return { isConnected, folders, snapshots, channels, problem, changeCount, reload }
}

import { useTranslation } from 'react-i18next'

import type { McpElement, McpServer } from '@/api/queries'
import { StatusBadge, type StatusTone } from '@/components/app/status-badge'
import { useFormat } from '@/lib/format'

type State = McpElement['state']
const STATES: State[] = ['approved', 'new', 'changed', 'missing']
const STATE_TONE: Record<State, StatusTone> = { approved: 'success', new: 'info', changed: 'warning', missing: 'neutral' }

export function StateBadge({ state }: { state: State }) {
  const { t } = useTranslation()
  return <StatusBadge tone={STATE_TONE[state]}>{t(`mcp.state.${state}`)}</StatusBadge>
}

/** How many elements are in each state, the empty states left out. */
export function ElementCounts({ elements }: { elements: McpServer['elements'] }) {
  const { t } = useTranslation()
  const states = STATES.filter((s) => elements[s] > 0)
  if (states.length === 0) return <span className="text-muted-foreground">—</span>
  return (
    <div className="flex flex-wrap gap-1">
      {states.map((s) => (
        <StatusBadge key={s} tone={STATE_TONE[s]}>
          {t(`mcp.stateCount.${s}`, { count: elements[s] })}
        </StatusBadge>
      ))}
    </div>
  )
}

/** Who may use the server. No project at all is flagged: no client sees it. */
export function ProjectsLabel({ server }: { server: McpServer }) {
  const { t } = useTranslation()
  if (server.all_projects) return <>{t('mcp.projects.all')}</>
  if (server.project_ids.length === 0) return <StatusBadge tone="warning">{t('mcp.projects.none')}</StatusBadge>
  return <>{t('mcp.projects.count', { count: server.project_ids.length })}</>
}

export function ReadStatus({ read }: { read: McpServer['last_read'] }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  if (!read) return <span className="text-muted-foreground">{t('mcp.read.never')}</span>
  return (
    <span className="flex flex-wrap items-center gap-2" title={fmt.dateTime(read.read_at)}>
      <StatusBadge tone={read.ok ? 'success' : 'destructive'}>{read.ok ? t('mcp.read.ok') : t('mcp.read.failed')}</StatusBadge>
      <span className="text-muted-foreground text-xs">{fmt.relative(read.read_at)}</span>
    </span>
  )
}

import { useInfiniteQuery } from '@tanstack/react-query'
import { RefreshCw, Search, Wrench } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { adminApi, call, type Schemas } from '@/api/client'
import { EmptyState } from '@/components/app/empty-state'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge, type StatusTone } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { visible } from '@/lib/definition'
import { useFormat } from '@/lib/format'
import { GuardrailReport } from '@/pages/limits/guardrails'

type McpCall = Schemas['McpCall']
type Status = McpCall['status']

const STATUS_TONE: Record<Status, StatusTone> = {
  success: 'success',
  input_required: 'info',
  tool_error: 'warning',
  denied: 'warning',
  client_aborted: 'neutral',
  error: 'destructive',
}
const STATUSES = Object.keys(STATUS_TONE) as Status[]
const PERIODS = { '24h': 1, '7d': 7, '30d': 30 }
type Period = keyof typeof PERIODS

/** Single calls to MCP servers, newest first. Never arguments, results or addresses. */
export function McpCalls({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const [period, setPeriod] = useState<Period>('24h')
  const [status, setStatus] = useState<Status | ''>('')
  const [search, setSearch] = useState('')
  // Both bounds stay the same across cursor pages; a refresh moves the window.
  const [filter, setFilter] = useState(() => ({ period, status, id: '', end: Date.now() }))
  const list = useInfiniteQuery({
    queryKey: ['org', orgId, 'mcp-calls', filter],
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam }) =>
      (
        await call(
          adminApi.GET('/usage/mcp-calls', {
            params: {
              query: {
                organization_id: orgId,
                from: new Date(filter.end - PERIODS[filter.period] * 86_400_000).toISOString(),
                to: new Date(filter.end).toISOString(),
                limit: 25,
                ...(filter.status && { status: filter.status }),
                ...(filter.id && { request_id: filter.id }),
                ...(pageParam && { cursor: pageParam }),
              },
            },
          }),
        )
      ).data,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  })
  return (
    <>
      <form
        className="flex flex-wrap items-end gap-3"
        onSubmit={(e) => {
          e.preventDefault()
          setFilter({ period, status, id: search.trim(), end: Date.now() })
        }}
      >
        <div className="grid gap-1.5">
          <Label htmlFor="mc-period">{t('usage.period')}</Label>
          <NativeSelect id="mc-period" value={period} onChange={(e) => setPeriod(e.target.value as Period)}>
            {(Object.keys(PERIODS) as Period[]).map((p) => (
              <option key={p} value={p}>
                {t(`usage.periods.${p}`)}
              </option>
            ))}
          </NativeSelect>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="mc-status">{t('mcp.calls.status')}</Label>
          <NativeSelect id="mc-status" value={status} onChange={(e) => setStatus(e.target.value as Status | '')}>
            <option value="">{t('mcp.calls.anyStatus')}</option>
            {STATUSES.map((s) => (
              <option key={s} value={s}>
                {t(`mcp.calls.statuses.${s}`)}
              </option>
            ))}
          </NativeSelect>
        </div>
        <div className="grid flex-auto gap-1.5">
          <Label htmlFor="mc-request">{t('observability.request')}</Label>
          <Input id="mc-request" type="search" value={search} onChange={(e) => setSearch(e.target.value)} />
        </div>
        <Button type="submit">
          <Search aria-hidden />
          {t('observability.apply')}
        </Button>
        <Button type="button" variant="outline" disabled={list.isFetching} onClick={() => setFilter({ ...filter, end: Date.now() })}>
          <RefreshCw aria-hidden />
          {t('observability.refresh')}
        </Button>
      </form>
      <p className="text-muted-foreground text-sm">{t('mcp.calls.description')}</p>
      <QueryState query={list}>
        {({ pages }) => {
          const rows = pages.flatMap((p) => p.data)
          if (rows.length === 0) return <EmptyState icon={Wrench} title={t('mcp.calls.empty')} />
          return (
            <>
              <Card className="gap-0 py-0">
                <CardContent className="divide-y">
                  {rows.map((row) => (
                    <CallRow key={row.request_id} row={row} />
                  ))}
                </CardContent>
              </Card>
              {list.hasNextPage && (
                <Button variant="outline" disabled={list.isFetchingNextPage} onClick={() => void list.fetchNextPage()}>
                  {t('payloads.more')}
                </Button>
              )}
            </>
          )
        }}
      </QueryState>
    </>
  )
}

function CallRow({ row }: { row: McpCall }) {
  const { t, i18n } = useTranslation()
  const fmt = useFormat()
  const bytes = (n: number) =>
    new Intl.NumberFormat(i18n.resolvedLanguage, { style: 'unit', unit: 'byte', unitDisplay: 'narrow', notation: 'compact' }).format(n)
  return (
    <article className="grid gap-1 py-4 text-sm">
      <div className="flex flex-wrap items-center gap-2">
        <strong className="break-all">{row.server}</strong>
        <code className="break-all">{row.item === undefined ? t('mcp.calls.outside') : visible(row.item)}</code>
        <StatusBadge tone={STATUS_TONE[row.status]}>{t(`mcp.calls.statuses.${row.status}`)}</StatusBadge>
        {/* A code added by a newer node is shown as it is. */}
        {row.code && <span className="text-muted-foreground text-xs">{t(`mcp.calls.code.${row.code}`, { defaultValue: row.code })}</span>}
      </div>
      <p className="text-muted-foreground">
        {[
          fmt.dateTime(row.recorded_at),
          t(`mcp.calls.operation.${row.operation}`),
          t(row.local ? 'observability.local' : 'observability.external'),
          `${new Intl.NumberFormat(i18n.resolvedLanguage).format(row.duration_ms)} ms`,
          ...(row.request_bytes !== undefined && row.response_bytes !== undefined
            ? [t('mcp.calls.sizes', { request: bytes(row.request_bytes), response: bytes(row.response_bytes) })]
            : []),
        ].join(' · ')}
      </p>
      <code className="text-xs break-all select-all">{row.request_id}</code>
      {row.guardrails && <GuardrailReport report={row.guardrails} />}
    </article>
  )
}

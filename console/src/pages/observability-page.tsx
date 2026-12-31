import { useInfiniteQuery } from '@tanstack/react-query'
import { Activity, ExternalLink, RefreshCw, Search } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useSearchParams } from 'react-router'

import { adminApi, call, type Schemas } from '@/api/client'
import { useOrganization } from '@/auth/organization'
import { CopyButton } from '@/components/app/copy-button'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { useFormat } from '@/lib/format'
import { GuardrailReport } from '@/pages/limits/guardrails'
import { McpCalls } from '@/pages/mcp/mcp-calls'
import { NoOrganization } from '@/pages/no-organization'

const JAEGER = 'http://127.0.0.1:26686'
const periods = { '24h': 1, '7d': 7, '30d': 30 }
type Period = keyof typeof periods

export function ObservabilityPage() {
  const { current } = useOrganization()
  if (!current) return <NoOrganization />
  return <Observability orgId={current.organization_id} key={current.organization_id} />
}

function Observability({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const [params] = useSearchParams()
  const mcp = params.get('show') === 'mcp'
  return (
    <div className="grid gap-6">
      <PageHeader title={t('nav.observability')} description={t('observability.description')} />
      <nav aria-label={t('observability.show.label')} className="flex flex-wrap gap-2">
        {(['models', 'mcp'] as const).map((k) => {
          const active = (k === 'mcp') === mcp
          return (
            <Button key={k} asChild size="sm" variant={active ? 'secondary' : 'ghost'}>
              <Link to={k === 'mcp' ? '?show=mcp' : '?'} aria-current={active ? 'page' : undefined}>
                {t(`observability.show.${k}`)}
              </Link>
            </Button>
          )
        })}
      </nav>
      {mcp ? <McpCalls orgId={orgId} /> : <Requests orgId={orgId} />}
    </div>
  )
}

function Requests({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const [period, setPeriod] = useState<Period>('24h')
  const [search, setSearch] = useState('')
  // Freeze both bounds across cursor pages, advance the window on refresh.
  const [filter, setFilter] = useState(() => ({ period, id: '', end: Date.now() }))
  const list = useInfiniteQuery({
    queryKey: ['org', orgId, 'observability', filter],
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam }) => (await call(adminApi.GET('/usage/receipts', {
      params: { query: {
        organization_id: orgId,
        from: new Date(filter.end - periods[filter.period] * 86400000).toISOString(),
        to: new Date(filter.end).toISOString(),
        limit: 25,
        ...(filter.id && { request_id: filter.id }),
        ...(pageParam && { cursor: pageParam }),
      } },
    }))).data,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  })
  const local = ['127.0.0.1', 'localhost', '[::1]'].includes(location.hostname)
  return (
    <>
      <form className="flex flex-wrap items-end gap-3" onSubmit={(e) => {
        e.preventDefault()
        setFilter({ period, id: search.trim(), end: Date.now() })
      }}>
        <div className="grid gap-1.5">
          <Label htmlFor="period">{t('usage.period')}</Label>
          <NativeSelect id="period" value={period} onChange={(e) => setPeriod(e.target.value as Period)}>
            {(Object.keys(periods) as Period[]).map((p) => <option key={p} value={p}>{t(`usage.periods.${p}`)}</option>)}
          </NativeSelect>
        </div>
        <div className="grid flex-auto gap-1.5">
          <Label htmlFor="request-id">{t('observability.request')}</Label>
          <Input id="request-id" type="search" value={search} onChange={(e) => setSearch(e.target.value)} />
        </div>
        <Button type="submit"><Search />{t('observability.apply')}</Button>
        <Button type="button" variant="outline" disabled={list.isFetching} onClick={() => setFilter({ ...filter, end: Date.now() })}>
          <RefreshCw />{t('observability.refresh')}
        </Button>
      </form>
      <QueryState query={list}>
        {({ pages }) => {
          const enabled = local && pages[0]?.local_jaeger === true
          const rows = pages.flatMap((p) => p.data)
          return (
            <>
              <div className="bg-muted/50 flex flex-wrap items-center gap-3 rounded-xl border p-4 text-sm">
                {enabled ? (
                  <>
                    <div className="min-w-0 flex-1 basis-64">
                      <StatusBadge tone="info">{t('observability.enabled')}</StatusBadge>
                      <p className="text-muted-foreground mt-2">{t('observability.note')}</p>
                    </div>
                    <Button asChild variant="outline"><a href={JAEGER} target="_blank" rel="noopener noreferrer">Jaeger <ExternalLink /></a></Button>
                    <Button asChild variant="outline"><a href="http://127.0.0.1:18889/metrics" target="_blank" rel="noopener noreferrer">{t('observability.metrics')} <ExternalLink /></a></Button>
                  </>
                ) : local ? (
                  <p>{t('observability.disabled')} <code>lgw-local otel enable</code></p>
                ) : <p>{t('observability.remote')}</p>}
              </div>
              {rows.length === 0 ? <EmptyState icon={Activity} title={t('observability.empty')} /> : (
                <Card className="gap-0 py-0">
                  <CardContent className="divide-y">
                    {rows.map((row) => <RequestRow key={row.request_id} row={row} enabled={enabled} />)}
                  </CardContent>
                </Card>
              )}
              {list.hasNextPage && <Button variant="outline" disabled={list.isFetchingNextPage} onClick={() => void list.fetchNextPage()}>
                {t('payloads.more')}
              </Button>}
            </>
          )
        }}
      </QueryState>
    </>
  )
}

function RequestRow({ row, enabled }: { row: Schemas['Receipt']; enabled: boolean }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  return (
    <article className="grid gap-3 py-4 text-sm lg:grid-cols-[minmax(0,2fr)_minmax(0,3fr)]">
      <div className="min-w-0 space-y-1">
        <div className="flex flex-wrap items-center gap-2">
          <strong className="break-all">{row.model}</strong>
          <StatusBadge tone={row.status === 'success' ? 'success' : row.status === 'error' ? 'destructive' : 'warning'}>
            {t(`payloads.status.${row.status}`)} {row.http_status}
          </StatusBadge>
          {row.attempts.length > 1 && <StatusBadge tone="warning">{t('observability.fallback')}</StatusBadge>}
        </div>
        <p className="text-muted-foreground">{fmt.dateTime(row.recorded_at)} · {t(`payloads.dialect.${row.dialect}`)}</p>
        <code className="block select-all text-xs break-all">{row.request_id}</code>
        {row.signed_receipt && <CopyButton value={row.signed_receipt} label={t('observability.signedReceipt')} />}
        {row.guardrails && <GuardrailReport report={row.guardrails} />}
      </div>
      <ol aria-label={t('observability.attempts')} className="grid gap-2">
        {!row.attempts.length && <li className="text-muted-foreground">{t('observability.none')}</li>}
        {row.attempts.map((a, i) => {
          const id = a.trace_id && /^[0-9a-f]{32}$/.test(a.trace_id) && !/^0+$/.test(a.trace_id) ? a.trace_id : null
          return (
            <li key={i} className="flex flex-wrap items-center gap-2">
              <span className="text-muted-foreground tabular-nums">{i + 1}.</span>
              <StatusBadge tone={a.status === 'success' ? 'success' : 'destructive'}>{t(`payloads.status.${a.status}`)}</StatusBadge>
              <div className="min-w-0 flex-1 basis-32">
                <code className="block text-xs break-all">{a.deployment_id}</code>
                <span className="text-muted-foreground text-xs break-all">
                  {[a.local == null ? null : t(a.local ? 'observability.local' : 'observability.external'), a.error_category].filter(Boolean).join(' · ')}
                </span>
              </div>
              {enabled && id ? (
                <a className="text-primary inline-flex items-center gap-1 font-medium hover:underline" href={`${JAEGER}/trace/${id}`}
                  target="_blank" rel="noopener noreferrer">
                  {t('observability.open', { number: i + 1 })} <ExternalLink className="size-4" aria-hidden />
                </a>
              ) : id ? <code className="select-all text-xs break-all">{id}</code>
                : <span className="text-muted-foreground text-xs">{t('observability.missing')}</span>}
            </li>
          )
        })}
      </ol>
    </article>
  )
}

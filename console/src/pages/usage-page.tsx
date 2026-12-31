import { useQuery } from '@tanstack/react-query'
import { ChartColumn, Coins, Download, MessageSquare, TriangleAlert, Type } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Bar, BarChart, CartesianGrid, Legend, ResponsiveContainer, Tooltip, XAxis, YAxis } from 'recharts'
import { toast } from 'sonner'

import { adminApi, call, type Schemas } from '@/api/client'
import { keys, useModels, useProjects, type UsageReport } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatCard } from '@/components/app/stat-card'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { tokenStore } from '@/auth/token-store'
import { McpUsage } from '@/pages/mcp/mcp-usage'
import { NoOrganization } from '@/pages/no-organization'
import { RecordedPayloads } from '@/pages/payloads'

type Bucket = Schemas['UsageBucket']
type Period = '24h' | '7d' | '30d' | 'month' | '12m'
type Dimension = '' | 'project' | 'key' | 'model' | 'provider'
type Metric = 'cost' | 'tokens' | 'requests'

const PERIODS: Period[] = ['24h', '7d', '30d', 'month', '12m']
const DIMENSIONS: Dimension[] = ['', 'project', 'model', 'key', 'provider']
const METRICS: Metric[] = ['cost', 'tokens', 'requests']
/** Series shown one by one in the chart; the rest add up in «other». */
const TOP = 5
const OTHER = '\u0000other'

/** Range and bucket size of a period, in UTC like the ledger. */
// oxlint-disable-next-line react/only-export-components
export function rangeOf(period: Period, now = new Date()): { from: string; to: string; granularity: 'hour' | 'day' | 'month' } {
  const day = (d: Date) => new Date(Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate()))
  const to = now.toISOString()
  switch (period) {
    case '24h': {
      const h = new Date(now.getTime() - 23 * 3600_000)
      h.setUTCMinutes(0, 0, 0)
      return { from: h.toISOString(), to, granularity: 'hour' }
    }
    case '7d':
      return { from: new Date(day(now).getTime() - 6 * 86400_000).toISOString(), to, granularity: 'day' }
    case '30d':
      return { from: new Date(day(now).getTime() - 29 * 86400_000).toISOString(), to, granularity: 'day' }
    case 'month':
      return { from: new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), 1)).toISOString(), to, granularity: 'day' }
    case '12m':
      return { from: new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() - 11, 1)).toISOString(), to, granularity: 'month' }
  }
}

function value(b: Bucket, metric: Metric): number {
  if (metric === 'cost') return Number(b.cost.amount)
  if (metric === 'requests') return b.requests
  return b.input_tokens + b.cached_input_tokens + b.cache_write_tokens + b.output_tokens
}

const groupOf = (b: Bucket, dim: Dimension) => (dim ? (b.group[dim] ?? '') : '')

/** Chart rows: one per bucket start, one column per top group. */
// oxlint-disable-next-line react/only-export-components
export function chartRows(series: Bucket[], dim: Dimension, metric: Metric): { rows: Record<string, number | string>[]; groups: string[] } {
  const totals = new Map<string, number>()
  for (const b of series) totals.set(groupOf(b, dim), (totals.get(groupOf(b, dim)) ?? 0) + value(b, metric))
  const ranked = [...totals.entries()].sort((a, b) => b[1] - a[1]).map(([g]) => g)
  const top = ranked.slice(0, TOP)
  const groups = ranked.length > TOP ? [...top, OTHER] : top
  const byStart = new Map<string, Record<string, number | string>>()
  for (const b of series) {
    const row = byStart.get(b.start) ?? { start: b.start }
    const g = top.includes(groupOf(b, dim)) ? groupOf(b, dim) : OTHER
    row[g] = ((row[g] as number | undefined) ?? 0) + value(b, metric)
    byStart.set(b.start, row)
  }
  return { rows: [...byStart.values()].sort((a, b) => String(a.start).localeCompare(String(b.start))), groups }
}

export function UsagePage() {
  const { current } = useOrganization()
  if (!current) return <NoOrganization />
  return <Usage orgId={current.organization_id} />
}

function Usage({ orgId }: { orgId: string }) {
  const { t, i18n } = useTranslation()
  const lng = i18n.resolvedLanguage ?? 'it'
  const { isAuditor, isPayloadReader } = useOrganization()
  const [period, setPeriod] = useState<Period>('30d')
  const [project, setProject] = useState('')
  const [model, setModel] = useState('')
  const [dim, setDim] = useState<Dimension>('model')
  const [metric, setMetric] = useState<Metric>('cost')
  const projects = useProjects(orgId)
  const models = useModels(orgId)
  const range = useMemo(() => rangeOf(period), [period])

  const filters = {
    organization_id: orgId,
    from: range.from,
    to: range.to,
    ...(project && { project_id: project }),
    ...(model && { model }),
  }
  const fetchUsage = async (granularity: 'hour' | 'day' | 'month' | 'total', groupBy: Dimension[]) =>
    (
      await call(
        adminApi.GET('/usage', {
          params: { query: { ...filters, granularity, ...(groupBy.filter(Boolean).length && { group_by: groupBy.filter((d) => d !== '') }) } },
        }),
      )
    ).data as UsageReport
  const series = useQuery({
    queryKey: [...keys.usage(orgId), 'series', filters, range.granularity, dim],
    queryFn: () => fetchUsage(range.granularity, [dim]),
  })
  const totals = useQuery({
    queryKey: [...keys.usage(orgId), 'totals', filters, dim],
    queryFn: () => fetchUsage('total', [dim]),
  })

  const projectName = new Map((projects.data ?? []).map((p) => [p.id, p.name]))
  const label = (g: string) => {
    if (g === OTHER) return t('usage.other')
    if (!dim) return t('usage.all')
    if (!g) return t('usage.none')
    if (dim === 'project') return projectName.get(g) ?? g
    if (dim === 'provider') return t(`family.${g}`, { defaultValue: g })
    return g
  }
  const currency = totals.data?.buckets[0]?.cost.currency ?? series.data?.buckets[0]?.cost.currency
  const money = (n: number, cur = currency ?? 'USD') =>
    new Intl.NumberFormat(lng, { style: 'currency', currency: cur, maximumFractionDigits: n !== 0 && Math.abs(n) < 1 ? 4 : 2 }).format(n)
  const compact = new Intl.NumberFormat(lng, { notation: 'compact', maximumFractionDigits: 1 })
  const integer = new Intl.NumberFormat(lng)
  const formatMetric = (n: number) => (metric === 'cost' ? money(n) : compact.format(n))
  const bucketLabel = (iso: string) => {
    const d = new Date(iso)
    const opts: Intl.DateTimeFormatOptions =
      range.granularity === 'hour'
        ? { hour: '2-digit', minute: '2-digit' }
        : range.granularity === 'month'
          ? { month: 'short', year: '2-digit', timeZone: 'UTC' }
          : { day: 'numeric', month: 'short', timeZone: 'UTC' }
    return new Intl.DateTimeFormat(lng, opts).format(d)
  }

  const download = async () => {
    const params = new URLSearchParams({ ...filters, granularity: range.granularity, ...(dim && { group_by: dim }) })
    const token = tokenStore.get()
    const res = await fetch(`/admin/v1/usage?${params}`, {
      headers: { Accept: 'text/csv', ...(token && { Authorization: `Bearer ${token}` }) },
      credentials: 'same-origin',
    })
    if (!res.ok) {
      toast.error(t('common.failed'))
      return
    }
    const url = URL.createObjectURL(await res.blob())
    const a = document.createElement('a')
    a.href = url
    a.download = `usage-${period}.csv`
    a.click()
    URL.revokeObjectURL(url)
  }

  return (
    <>
      <PageHeader
        title={t('nav.usage')}
        description={t('usage.description')}
        actions={
          <Button variant="outline" onClick={() => void download()}>
            <Download aria-hidden />
            {t('usage.csv')}
          </Button>
        }
      />
      <div className="grid items-end gap-3 sm:grid-cols-2 lg:grid-cols-5">
        <div className="grid gap-1.5">
          <Label htmlFor="u-period">{t('usage.period')}</Label>
          <NativeSelect id="u-period" value={period} onChange={(e) => setPeriod(e.target.value as Period)}>
            {PERIODS.map((p) => (
              <option key={p} value={p}>
                {t(`usage.periods.${p}`)}
              </option>
            ))}
          </NativeSelect>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="u-project">{t('usage.project')}</Label>
          <NativeSelect id="u-project" value={project} onChange={(e) => setProject(e.target.value)}>
            <option value="">{isAuditor ? t('usage.allProjects') : t('usage.myProjects')}</option>
            {(projects.data ?? []).map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </NativeSelect>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="u-model">{t('usage.model')}</Label>
          <NativeSelect id="u-model" value={model} onChange={(e) => setModel(e.target.value)}>
            <option value="">{t('usage.allModels')}</option>
            {(models.data ?? []).map((m) => (
              <option key={m.id} value={m.name}>
                {m.name}
              </option>
            ))}
          </NativeSelect>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="u-group">{t('usage.groupBy')}</Label>
          <NativeSelect id="u-group" value={dim} onChange={(e) => setDim(e.target.value as Dimension)}>
            {DIMENSIONS.map((d) => (
              <option key={d} value={d}>
                {t(`usage.dimensions.${d || 'none'}`)}
              </option>
            ))}
          </NativeSelect>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="u-metric">{t('usage.metric')}</Label>
          <NativeSelect id="u-metric" value={metric} onChange={(e) => setMetric(e.target.value as Metric)}>
            {METRICS.map((m) => (
              <option key={m} value={m}>
                {t(`usage.metrics.${m}`)}
              </option>
            ))}
          </NativeSelect>
        </div>
      </div>

      <QueryState query={totals}>
        {(report) => {
          const sum = (f: (b: Bucket) => number) => report.buckets.reduce((acc, b) => acc + f(b), 0)
          const requests = sum((b) => b.requests)
          const errors = sum((b) => b.errors)
          const translated = sum((b) => b.translated_requests)
          const estimated = report.buckets.some((b) => b.estimated)
          return (
            <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
              <StatCard label={t('usage.stat.cost')} icon={Coins} value={money(sum((b) => Number(b.cost.amount)))} footer={estimated ? t('usage.estimated') : undefined} />
              <StatCard
                label={t('usage.stat.requests')}
                icon={MessageSquare}
                value={integer.format(requests)}
                footer={translated > 0 ? t('usage.translatedShare', { count: translated }) : undefined}
              />
              <StatCard
                label={t('usage.stat.tokens')}
                icon={Type}
                value={compact.format(sum((b) => b.input_tokens + b.cached_input_tokens + b.cache_write_tokens + b.output_tokens))}
                footer={t('usage.tokensSplit', {
                  input: compact.format(sum((b) => b.input_tokens + b.cached_input_tokens + b.cache_write_tokens)),
                  output: compact.format(sum((b) => b.output_tokens)),
                })}
              />
              <StatCard
                label={t('usage.stat.errors')}
                icon={TriangleAlert}
                value={integer.format(errors)}
                footer={requests > 0 ? t('usage.errorRate', { rate: ((errors / requests) * 100).toFixed(1) }) : undefined}
              />
            </div>
          )
        }}
      </QueryState>

      <Card>
        <CardHeader>
          <CardTitle>{t('usage.chartTitle', { metric: t(`usage.metrics.${metric}`) })}</CardTitle>
        </CardHeader>
        <CardContent>
          <QueryState query={series}>
            {(report) => {
              if (report.buckets.length === 0)
                return <EmptyState icon={ChartColumn} title={t('usage.empty.title')} description={t('usage.empty.description')} />
              const { rows, groups } = chartRows(report.buckets, dim, metric)
              return (
                <div className="h-72 w-full" role="img" aria-label={t('usage.chartTitle', { metric: t(`usage.metrics.${metric}`) })}>
                  <ResponsiveContainer width="100%" height="100%">
                    <BarChart data={rows} margin={{ top: 8, right: 8, bottom: 0, left: 8 }}>
                      <CartesianGrid vertical={false} stroke="var(--border)" />
                      <XAxis dataKey="start" tickFormatter={bucketLabel} stroke="var(--muted-foreground)" fontSize={12} tickLine={false} axisLine={false} />
                      <YAxis tickFormatter={formatMetric} stroke="var(--muted-foreground)" fontSize={12} tickLine={false} axisLine={false} width={72} />
                      <Tooltip
                        cursor={{ fill: 'var(--muted)', opacity: 0.5 }}
                        labelFormatter={(l) => bucketLabel(String(l))}
                        formatter={(v, name) => [formatMetric(Number(v)), label(String(name))]}
                        contentStyle={{
                          background: 'var(--popover)',
                          border: '1px solid var(--border)',
                          borderRadius: 8,
                          color: 'var(--popover-foreground)',
                          fontSize: 12,
                        }}
                      />
                      {groups.length > 1 && <Legend formatter={(v) => label(String(v))} wrapperStyle={{ fontSize: 12 }} />}
                      {groups.map((g, i) => (
                        <Bar key={g} dataKey={g} stackId="usage" fill={`var(--chart-${(i % 5) + 1})`} radius={i === groups.length - 1 ? [4, 4, 0, 0] : 0} />
                      ))}
                    </BarChart>
                  </ResponsiveContainer>
                </div>
              )
            }}
          </QueryState>
        </CardContent>
      </Card>

      {dim && (
        <QueryState query={totals}>
          {(report) =>
            report.buckets.length === 0 ? null : (
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>{t(`usage.dimensions.${dim}`)}</TableHead>
                    <TableHead className="text-right">{t('usage.stat.requests')}</TableHead>
                    <TableHead className="text-right">{t('usage.stat.errors')}</TableHead>
                    <TableHead className="text-right">{t('usage.translated')}</TableHead>
                    <TableHead className="text-right">{t('usage.input')}</TableHead>
                    <TableHead className="text-right">{t('usage.output')}</TableHead>
                    <TableHead className="text-right">{t('usage.stat.cost')}</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {[...report.buckets]
                    .sort((a, b) => Number(b.cost.amount) - Number(a.cost.amount) || b.requests - a.requests)
                    .map((b) => (
                      <TableRow key={`${groupOf(b, dim)}-${b.cost.currency}`}>
                        <TableCell className={dim === 'key' || dim === 'model' ? 'font-mono text-xs' : undefined}>{label(groupOf(b, dim))}</TableCell>
                        <TableCell className="text-right tabular-nums">{integer.format(b.requests)}</TableCell>
                        <TableCell className="text-right tabular-nums">{integer.format(b.errors)}</TableCell>
                        <TableCell className="text-right tabular-nums">{integer.format(b.translated_requests)}</TableCell>
                        <TableCell className="text-right tabular-nums">{compact.format(b.input_tokens + b.cached_input_tokens + b.cache_write_tokens)}</TableCell>
                        <TableCell className="text-right tabular-nums">{compact.format(b.output_tokens)}</TableCell>
                        <TableCell className="text-right tabular-nums">{money(Number(b.cost.amount), b.cost.currency)}</TableCell>
                      </TableRow>
                    ))}
                </TableBody>
              </Table>
            )
          }
        </QueryState>
      )}
      <McpUsage orgId={orgId} projectId={project || undefined} from={range.from} to={range.to} />
      {isPayloadReader && <RecordedPayloads orgId={orgId} projectId={project || undefined} from={range.from} to={range.to} />}
      <p className="text-muted-foreground text-xs">{t('usage.utcNote')}</p>
    </>
  )
}

import { useInfiniteQuery, useMutation, useQuery } from '@tanstack/react-query'
import { Download, GitCompareArrows, History, ShieldBan, Undo2 } from 'lucide-react'
import { useEffect } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useSearchParams } from 'react-router'
import { toast } from 'sonner'

import { adminApi, call, type Schemas } from '@/api/client'
import { keys } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { EmptyState } from '@/components/app/empty-state'
import { Field } from '@/components/app/field'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { NativeSelect } from '@/components/ui/native-select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useFormat } from '@/lib/format'
import { useProblemMessage } from '@/lib/problems'
import { useResourceName } from '@/lib/resources'
import { NoOrganization } from '@/pages/no-organization'

import { ChangeList } from './change-list'
import { useNames } from './names'

type ConfigVersion = Schemas['ConfigVersion']
const COMPARE_ID = 'versions-compare'

export function VersionsPage() {
  const { current, isOrgAdmin } = useOrganization()
  if (!current) return <NoOrganization />
  if (!isOrgAdmin) return <VersionsAdminOnly />
  return <Versions key={current.organization_id} orgId={current.organization_id} />
}

export function VersionsAdminOnly() {
  const { t } = useTranslation()
  return (
    <>
      <PageHeader title={t('nav.versions')} description={t('versions.description')} />
      <EmptyState icon={ShieldBan} title={t('versions.adminOnly.title')} description={t('versions.adminOnly.description')} />
    </>
  )
}

/** A version number in the address, or null: the address can be written by hand. */
const versionParam = (value: string | null) => (value && /^[1-9]\d{0,15}$/.test(value) ? Number(value) : null)

function Versions({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const [params, setParams] = useSearchParams()
  const [from, to] = [versionParam(params.get('from')), versionParam(params.get('to'))]
  const versions = useInfiniteQuery({
    queryKey: [...keys.versions(orgId), 'pages'],
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam }) =>
      (
        await call(
          adminApi.GET('/organizations/{org_id}/config/versions', {
            params: { path: { org_id: orgId }, query: { limit: 25, cursor: pageParam } },
          }),
        )
      ).data,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  })
  const compare = (a: number, b: number) => setParams({ from: String(a), to: String(b) })
  return (
    <>
      <PageHeader title={t('nav.versions')} description={t('versions.description')} />
      <QueryState query={versions} rows={6}>
        {(data) => {
          const rows = data.pages.flatMap((p) => p.data)
          if (rows.length === 0)
            return <EmptyState icon={History} title={t('versions.empty')} description={t('versions.emptyDescription')} />
          return (
            <>
              <Comparison orgId={orgId} rows={rows} from={from} to={to} onCompare={compare} />
              <VersionsTable orgId={orgId} rows={rows} onCompare={compare} />
              {versions.hasNextPage && (
                <div className="flex justify-center">
                  <Button variant="outline" disabled={versions.isFetchingNextPage} onClick={() => void versions.fetchNextPage()}>
                    {t('audit.more')}
                  </Button>
                </div>
              )}
            </>
          )
        }}
      </QueryState>
    </>
  )
}

/** Two versions of choice and what changed from one to the other. */
function Comparison({
  orgId,
  rows,
  from,
  to,
  onCompare,
}: {
  orgId: string
  rows: ConfigVersion[]
  from: number | null
  to: number | null
  onCompare: (from: number, to: number) => void
}) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const kept = rows.filter((v) => v.has_content)
  const label = (v: ConfigVersion) => `${v.version} · ${fmt.dateTime(v.created_at)}`
  const options = (selected: number | null) => (
    <>
      {selected === null && <option value="">{t('versions.compare.choose')}</option>}
      {/* A version of the address that is not among the loaded ones. */}
      {selected !== null && !kept.some((v) => v.version === selected) && <option value={selected}>{selected}</option>}
      {kept.map((v) => (
        <option key={v.version} value={v.version}>
          {label(v)}
        </option>
      ))}
    </>
  )
  const latest = kept[0]?.version
  // Coming from a rollback, or with a link to a comparison, that is what to read first.
  const asked = from !== null && to !== null
  useEffect(() => {
    if (asked) document.getElementById(COMPARE_ID)?.focus()
    // Only on arrival: choosing a version must not take the focus from the select.
    // oxlint-disable-next-line react/exhaustive-deps
  }, [])
  if (kept.length < 2 && from === null && to === null) return null
  return (
    <Card>
      <CardHeader>
        <CardTitle>
          <h2 id={COMPARE_ID} tabIndex={-1} className="w-fit scroll-mt-20 outline-none">
            {t('versions.compare.title')}
          </h2>
        </CardTitle>
        <CardDescription>{t('versions.compare.description')}</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        <div className="grid gap-3 sm:grid-cols-2">
          <Field id="v-from" label={t('versions.compare.from')}>
            <NativeSelect id="v-from" value={from ?? ''} onChange={(e) => onCompare(Number(e.target.value), to ?? latest ?? 0)}>
              {options(from)}
            </NativeSelect>
          </Field>
          <Field id="v-to" label={t('versions.compare.to')}>
            <NativeSelect id="v-to" value={to ?? ''} onChange={(e) => onCompare(from ?? kept[1]?.version ?? 0, Number(e.target.value))}>
              {options(to)}
            </NativeSelect>
          </Field>
        </div>
        {asked && <Differences orgId={orgId} from={from} to={to} />}
      </CardContent>
    </Card>
  )
}

function Differences({ orgId, from, to }: { orgId: string; from: number; to: number }) {
  const { t } = useTranslation()
  const names = useNames(orgId, [from, to])
  const diff = useQuery({
    queryKey: keys.versionDiff(orgId, from, to),
    queryFn: async () =>
      (
        await call(
          adminApi.GET('/organizations/{org_id}/config/versions/{version}/diff', {
            params: { path: { org_id: orgId, version: to }, query: { against: from } },
          }),
        )
      ).data,
    // A version never changes.
    staleTime: Infinity,
  })
  return (
    <section aria-label={t('versions.compare.result', { from, to })} className="grid gap-3">
      <QueryState query={diff}>
        {(d) =>
          d.changes.length === 0 ? (
            <p className="text-sm">{t('versions.compare.same')}</p>
          ) : (
            <>
              <p className="text-sm">{t('versions.compare.count', { count: d.changes.length, from, to })}</p>
              <ChangeList changes={d.changes} names={names} />
            </>
          )
        }
      </QueryState>
      <p className="text-muted-foreground text-xs">{t('versions.compare.keys')}</p>
    </section>
  )
}

function VersionsTable({
  orgId,
  rows,
  onCompare,
}: {
  orgId: string
  rows: ConfigVersion[]
  onCompare: (from: number, to: number) => void
}) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const resourceName = useResourceName()
  const message = useProblemMessage()
  const download = useMutation({
    mutationFn: async (version: number) =>
      (
        await call(
          adminApi.GET('/organizations/{org_id}/config/export', { params: { path: { org_id: orgId }, query: { version } } }),
        )
      ).data,
    onSuccess: (document_, version) => {
      const url = URL.createObjectURL(new Blob([JSON.stringify(document_, null, 2)], { type: 'application/json' }))
      const a = document.createElement('a')
      a.href = url
      a.download = `config-${orgId}-v${version}.json`
      a.click()
      URL.revokeObjectURL(url)
    },
    onError: (err) => toast.error(t('common.failed'), { description: message(err) }),
  })
  const current = rows[0].version
  const withContent = new Map(rows.map((v) => [v.version, v.has_content]))
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>{t('overview.versions.version')}</TableHead>
          <TableHead>{t('overview.versions.when')}</TableHead>
          <TableHead>{t('overview.versions.author')}</TableHead>
          <TableHead>{t('overview.versions.changes')}</TableHead>
          <TableHead>
            <span className="sr-only">{t('common.actions')}</span>
          </TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {rows.map((v) => (
          <TableRow key={v.version}>
            <TableCell>
              <span className="flex items-center gap-2">
                <span className="font-mono">{v.version}</span>
                {v.version === current && <StatusBadge tone="success">{t('versions.current')}</StatusBadge>}
              </span>
            </TableCell>
            <TableCell className="whitespace-nowrap" title={v.created_at}>
              {fmt.dateTime(v.created_at)}
            </TableCell>
            <TableCell>{v.author.email ?? t(`actor.${v.author.type}`)}</TableCell>
            <TableCell className="text-muted-foreground whitespace-normal">
              {v.rolled_back_from && (
                <span className="text-foreground block">{t('versions.rolledBackFrom', { version: v.rolled_back_from })}</span>
              )}
              {v.changes
                .map((c) => t('overview.versions.change', { action: t(`change.${c.action}`), type: resourceName(c.resource_type) }))
                .join(', ')}
              {v.reason && <span className="block text-xs italic wrap-anywhere">{v.reason}</span>}
            </TableCell>
            <TableCell>
              {v.has_content ? (
                <span className="flex justify-end gap-1">
                  {v.version > 1 && withContent.get(v.version - 1) !== false && (
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      title={t('versions.comparePrevious')}
                      aria-label={t('versions.comparePreviousFor', { version: v.version })}
                      onClick={() => {
                        onCompare(v.version - 1, v.version)
                        // The answer is above the table: the focus goes there, and the page with it.
                        document.getElementById(COMPARE_ID)?.focus()
                      }}
                    >
                      <GitCompareArrows aria-hidden />
                    </Button>
                  )}
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    title={t('versions.download')}
                    aria-label={t('versions.downloadFor', { version: v.version })}
                    disabled={download.isPending}
                    onClick={() => download.mutate(v.version)}
                  >
                    <Download aria-hidden />
                  </Button>
                  {v.version !== current && (
                    <Button asChild variant="ghost" size="icon-sm" title={t('versions.rollback.link')}>
                      <Link to={`/versions/${v.version}/rollback`} aria-label={t('versions.rollback.linkFor', { version: v.version })}>
                        <Undo2 aria-hidden />
                      </Link>
                    </Button>
                  )}
                </span>
              ) : (
                <span className="text-muted-foreground block text-right text-xs" title={t('versions.noContentHint')}>
                  {t('versions.noContent')}
                </span>
              )}
            </TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  )
}

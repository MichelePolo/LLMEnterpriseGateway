import { useInfiniteQuery } from '@tanstack/react-query'
import { ScrollText } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'

import { adminApi, call, type Schemas } from '@/api/client'
import { useOrganization } from '@/auth/organization'
import { useMe } from '@/auth/session'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { definitionText, visible } from '@/lib/definition'
import { useFormat } from '@/lib/format'
import { RESOURCE_TYPES, useResourceName } from '@/lib/resources'


interface Filters {
  scope: 'org' | 'all'
  action: string
  resourceType: string
  from: string
  to: string
}

const OUTCOME_TONE = { success: 'success', denied: 'warning', failed: 'destructive' } as const

/** Audit log, newest first; organization events need org_admin or auditor. */
export function AuditPage() {
  const { t } = useTranslation()
  const fmt = useFormat()
  const resourceName = useResourceName()
  const me = useMe()
  const { current } = useOrganization()
  const empty: Filters = { scope: current ? 'org' : 'all', action: '', resourceType: '', from: '', to: '' }
  const [draft, setDraft] = useState<Filters>(empty)
  const [filters, setFilters] = useState<Filters>(empty)

  const events = useInfiniteQuery({
    queryKey: ['audit', filters, current?.organization_id],
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam }) =>
      (
        await call(
          adminApi.GET('/audit-events', {
            params: {
              query: {
                limit: 50,
                cursor: pageParam,
                ...(filters.scope === 'org' && current && { organization_id: current.organization_id }),
                ...(filters.action && { action: filters.action.trim() }),
                ...(filters.resourceType && { resource_type: filters.resourceType }),
                ...(filters.from && { from: new Date(`${filters.from}T00:00:00`).toISOString() }),
                ...(filters.to && { to: new Date(`${filters.to}T23:59:59`).toISOString() }),
              },
            },
          }),
        )
      ).data as Schemas['AuditEventPage'],
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  })

  const set = <K extends keyof Filters>(k: K, v: Filters[K]) => setDraft((d) => ({ ...d, [k]: v }))
  const apply = (e: FormEvent) => {
    e.preventDefault()
    setFilters(draft)
  }

  return (
    <>
      <PageHeader title={t('nav.audit')} description={t('audit.description')} />
      <form className="grid items-end gap-3 sm:grid-cols-2 lg:grid-cols-6" onSubmit={apply}>
        <div className="grid gap-1.5">
          <Label htmlFor="a-scope">{t('audit.scope')}</Label>
          <NativeSelect id="a-scope" value={draft.scope} onChange={(e) => {
              // The scope changes what the page shows: apply it at once, like a tab.
              const scope = e.target.value as Filters['scope']
              set('scope', scope)
              setFilters((f) => ({ ...f, scope }))
            }}>
            {current && <option value="org">{t('audit.scopeOrg', { name: current.name })}</option>}
            <option value="all">{me.installation_admin ? t('audit.scopeAllAdmin') : t('audit.scopeAll')}</option>
          </NativeSelect>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="a-type">{t('audit.resourceType')}</Label>
          <NativeSelect id="a-type" value={draft.resourceType} onChange={(e) => set('resourceType', e.target.value)}>
            <option value="">{t('audit.anyType')}</option>
            {RESOURCE_TYPES.map((r) => (
              <option key={r} value={r}>
                {resourceName(r)}
              </option>
            ))}
          </NativeSelect>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="a-action">{t('audit.action')}</Label>
          <Input id="a-action" className="font-mono" placeholder="key.revoked" value={draft.action} onChange={(e) => set('action', e.target.value)} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="a-from">{t('audit.from')}</Label>
          <Input id="a-from" type="date" value={draft.from} onChange={(e) => set('from', e.target.value)} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="a-to">{t('audit.to')}</Label>
          <Input id="a-to" type="date" value={draft.to} onChange={(e) => set('to', e.target.value)} />
        </div>
        <Button type="submit">{t('audit.apply')}</Button>
      </form>
      <QueryState query={events}>
        {(data) => {
          const rows = data.pages.flatMap((p) => p.data)
          if (rows.length === 0) return <EmptyState icon={ScrollText} title={t('audit.empty')} />
          return (
            <>
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>{t('audit.time')}</TableHead>
                    <TableHead>{t('audit.actor')}</TableHead>
                    <TableHead>{t('audit.action')}</TableHead>
                    <TableHead>{t('audit.resource')}</TableHead>
                    <TableHead>{t('audit.outcome')}</TableHead>
                    <TableHead>{t('audit.version')}</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {rows.map((e) => (
                    <TableRow key={e.id}>
                      <TableCell className="whitespace-nowrap" title={e.time}>
                        {fmt.dateTime(e.time)}
                      </TableCell>
                      <TableCell>
                        <div>{e.actor.email ?? t(`actor.${e.actor.type}`)}</div>
                        {e.source_ip && <div className="text-muted-foreground font-mono text-xs">{e.source_ip}</div>}
                      </TableCell>
                      <TableCell className="font-mono text-xs">
                        {e.action}
                        {e.reason && <div className="text-muted-foreground font-sans italic">{e.reason}</div>}
                        {e.details && Object.keys(e.details).length > 0 && (
                          <details className="mt-1 max-w-md">
                            <summary className="text-muted-foreground cursor-pointer font-sans">{t('audit.details')}</summary>
                            <pre className="mt-1 max-h-64 overflow-auto whitespace-pre-wrap wrap-anywhere">{visible(definitionText(e.details))}</pre>
                          </details>
                        )}
                      </TableCell>
                      <TableCell className="text-xs">
                        <div>{resourceName(e.resource.type)}</div>
                        {e.resource.id && <div className="text-muted-foreground font-mono">{e.resource.id}</div>}
                      </TableCell>
                      <TableCell>
                        <StatusBadge tone={OUTCOME_TONE[e.outcome]}>{t(`audit.outcomes.${e.outcome}`)}</StatusBadge>
                      </TableCell>
                      <TableCell className="font-mono text-xs">
                        {e.config_version_after ? `${e.config_version_before ?? '∅'} → ${e.config_version_after}` : '—'}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
              {events.hasNextPage && (
                <div className="flex justify-center">
                  <Button variant="outline" disabled={events.isFetchingNextPage} onClick={() => void events.fetchNextPage()}>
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

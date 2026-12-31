import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { adminApi, call } from '@/api/client'
import { keys, useMcpServers } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { QueryState } from '@/components/app/query-state'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { visible } from '@/lib/definition'

/** Calls to MCP servers in the period, by element. Nothing at all when there are none. */
export function McpUsage({ orgId, projectId, from, to }: { orgId: string; projectId?: string; from: string; to: string }) {
  const { t, i18n } = useTranslation()
  const { isOrgAdmin } = useOrganization()
  const servers = useMcpServers(orgId, isOrgAdmin)
  const usage = useQuery({
    queryKey: [...keys.usage(orgId), 'mcp', projectId, from, to],
    queryFn: async () =>
      (
        await call(
          adminApi.GET('/usage/mcp', {
            params: {
              query: {
                organization_id: orgId,
                from,
                to,
                granularity: 'total',
                group_by: ['server', 'item'],
                ...(projectId && { project_id: projectId }),
              },
            },
          }),
        )
      ).data,
  })
  const integer = new Intl.NumberFormat(i18n.resolvedLanguage)
  // The report groups by id. Who is not an administrator cannot read the names.
  const names = new Map((servers.data ?? []).map((s) => [s.id, s.name]))
  if (usage.data?.buckets.length === 0) return null
  return (
    <section aria-labelledby="mcp-usage" className="grid gap-3">
      <div>
        <h2 id="mcp-usage" className="text-lg font-semibold">
          {t('mcp.usage.title')}
        </h2>
        <p className="text-muted-foreground text-sm">{t('mcp.usage.description')}</p>
      </div>
      <QueryState query={usage}>
        {(report) => (
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>{t('mcp.usage.server')}</TableHead>
                <TableHead>{t('mcp.usage.item')}</TableHead>
                <TableHead className="text-right">{t('mcp.usage.calls')}</TableHead>
                <TableHead className="text-right">{t('mcp.usage.errors')}</TableHead>
                <TableHead className="text-right">{t('mcp.usage.denied')}</TableHead>
                <TableHead className="text-right">{t('mcp.usage.duration')}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {[...report.buckets]
                .sort((a, b) => b.calls - a.calls)
                .map((b) => (
                  <TableRow key={`${b.group.server}\n${b.group.item}`}>
                    <TableCell>{names.get(b.group.server) ?? <code className="text-xs">{b.group.server}</code>}</TableCell>
                    <TableCell className="max-w-md font-mono text-xs whitespace-normal wrap-anywhere">
                      {b.group.item ? visible(b.group.item) : t('mcp.calls.outside')}
                    </TableCell>
                    <TableCell className="text-right tabular-nums">{integer.format(b.calls)}</TableCell>
                    <TableCell className="text-right tabular-nums">{integer.format(b.errors)}</TableCell>
                    <TableCell className="text-right tabular-nums">{integer.format(b.denied)}</TableCell>
                    <TableCell className="text-right tabular-nums">
                      {b.average_duration_ms === null ? '—' : `${integer.format(b.average_duration_ms)} ms`}
                    </TableCell>
                  </TableRow>
                ))}
            </TableBody>
          </Table>
        )}
      </QueryState>
    </section>
  )
}

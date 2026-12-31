import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowLeft, Pencil, RefreshCw, TriangleAlert } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useParams } from 'react-router'
import { toast } from 'sonner'

import { adminApi, call } from '@/api/client'
import { keys, type McpServer } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { Address } from '@/components/app/address'
import { MissingGatewayUrl } from '@/components/app/missing-gateway-url'
import { PageHeader } from '@/components/app/page-header'
import { ProblemAlert } from '@/components/app/problem-alert'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { visible } from '@/lib/definition'
import { useFormat } from '@/lib/format'
import { NoOrganization } from '@/pages/no-organization'

import { ProjectsLabel, ReadStatus } from './mcp-badges'
import { Catalog } from './mcp-catalog'
import { McpServerFormDialog } from './mcp-server-form'
import { McpAdminOnly } from './mcp-servers-page'

export function McpServerDetailPage() {
  const { current, isOrgAdmin } = useOrganization()
  const { serverId = '' } = useParams()
  if (!current) return <NoOrganization />
  if (!isOrgAdmin) return <McpAdminOnly />
  return <McpServerDetail key={serverId} orgId={current.organization_id} serverId={serverId} />
}

function McpServerDetail({ orgId, serverId }: { orgId: string; serverId: string }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [editing, setEditing] = useState(false)
  const path = { org_id: orgId, mcp_server_id: serverId }
  const server = useQuery({
    queryKey: [...keys.mcpServers(orgId), serverId],
    queryFn: async () => (await call(adminApi.GET('/organizations/{org_id}/mcp-servers/{mcp_server_id}', { params: { path } }))).data,
  })
  const catalog = useQuery({
    queryKey: keys.mcpCatalog(orgId, serverId),
    queryFn: async () => (await call(adminApi.GET('/organizations/{org_id}/mcp-servers/{mcp_server_id}/catalog', { params: { path } }))).data,
  })
  const read = useMutation({
    mutationFn: () => call(adminApi.POST('/organizations/{org_id}/mcp-servers/{mcp_server_id}/catalog/read', { params: { path } })),
    onSuccess: ({ data }) => {
      // A failed reading is an answer too: the page shows why.
      if (data.last_read?.ok) toast.success(t('mcp.read.done'))
    },
    onSettled: () => void queryClient.invalidateQueries({ queryKey: keys.mcpServers(orgId) }),
  })

  return (
    <>
      <Button asChild variant="ghost" size="sm" className="-ml-2 w-fit">
        <Link to="/mcp-servers">
          <ArrowLeft aria-hidden />
          {t('nav.mcpServers')}
        </Link>
      </Button>
      <QueryState query={server} rows={4}>
        {(s) => (
          <>
            <PageHeader
              title={s.name}
              actions={
                <>
                  <Button variant="outline" onClick={() => setEditing(true)}>
                    <Pencil aria-hidden />
                    {t('common.edit')}
                  </Button>
                  <Button disabled={read.isPending} onClick={() => read.mutate()}>
                    <RefreshCw aria-hidden />
                    {read.isPending ? t('mcp.read.reading') : t('mcp.read.button')}
                  </Button>
                </>
              }
            />
            <ServerFacts server={s} />
            <ProblemAlert error={read.error} />
            <ReadNotes server={s} />
            <McpServerFormDialog orgId={orgId} server={s} open={editing} onOpenChange={setEditing} />
          </>
        )}
      </QueryState>
      <QueryState query={catalog}>{(c) => <Catalog orgId={orgId} serverId={serverId} catalog={c} />}</QueryState>
    </>
  )
}

function ServerFacts({ server }: { server: McpServer }) {
  const { t } = useTranslation()
  const read = server.last_read
  const software = [read?.server_info?.name, read?.server_info?.version].filter(Boolean).join(' ')
  const masked = `••••${server.credential.last_four ?? ''}`
  return (
    <Card size="sm">
      <CardContent className="grid gap-4">
        <div className="grid gap-1.5">
          <p className="text-muted-foreground text-sm">{t('mcp.field.clientUrl')}</p>
          {server.client_url ? <Address value={server.client_url} /> : <MissingGatewayUrl />}
        </div>
        <dl className="grid gap-x-6 gap-y-2 text-sm sm:grid-cols-[auto_1fr]">
          <Fact label={t('mcp.field.status')}>
            <StatusBadge tone={server.enabled ? 'success' : 'neutral'}>{server.enabled ? t('common.enabled') : t('common.disabled')}</StatusBadge>
          </Fact>
          <Fact label={t('mcp.field.url')}>
            <span className="font-mono text-xs break-all">{server.url}</span>
          </Fact>
          <Fact label={t('mcp.field.credential')}>
            <span className="font-mono text-xs">
              {server.credential.configured
                ? t('mcp.credentialAs', { masked, header: server.credential_header ?? 'Authorization' })
                : t('providers.noCredential')}
            </span>
          </Fact>
          <Fact label={t('mcp.field.onPremises')}>{server.on_premises ? t('providers.onPremises.yes') : t('providers.onPremises.no')}</Fact>
          <Fact label={t('mcp.field.projects')}>
            <ProjectsLabel server={server} />
            {!server.all_projects && server.project_ids.length === 0 && (
              <p className="text-muted-foreground mt-1 text-xs">{t('mcp.projects.noneHint')}</p>
            )}
          </Fact>
          <Fact label={t('mcp.field.timeout')}>{t('mcp.seconds', { count: server.timeout_ms / 1000 })}</Fact>
          <Fact label={t('mcp.field.elicitation')}>{server.elicitation ? t('common.yes') : t('common.no')}</Fact>
          <Fact label={t('mcp.field.lastRead')}>
            <span className="flex flex-wrap items-center gap-2">
              <ReadStatus read={read} />
              {read?.tested_from && <span className="text-muted-foreground text-xs">{t(`mcp.read.from.${read.tested_from}`)}</span>}
            </span>
          </Fact>
          {read?.protocol && <Fact label={t('mcp.field.protocol')}>{read.protocol}</Fact>}
          {software && <Fact label={t('mcp.field.software')}>{visible(software)}</Fact>}
        </dl>
      </CardContent>
    </Card>
  )
}

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0">{children}</dd>
    </>
  )
}

/** What the last reading says that the administrator should know. */
function ReadNotes({ server }: { server: McpServer }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const read = server.last_read
  if (!read) return null
  return (
    <>
      {!read.ok && (
        <Alert variant="destructive">
          <TriangleAlert aria-hidden />
          <AlertTitle>{t('mcp.read.failedTitle')}</AlertTitle>
          <AlertDescription>
            {read.error && <p>{t(`mcp.read.error.${read.error.code}`)}</p>}
            {read.error?.message && <p className="font-mono text-xs wrap-anywhere">{visible(read.error.message)}</p>}
            <p>{read.succeeded_at ? t('mcp.read.failedKeep', { when: fmt.dateTime(read.succeeded_at) }) : t('mcp.read.failedNone')}</p>
          </AlertDescription>
        </Alert>
      )}
      {(read.session || read.truncated) && (
        <Alert variant="warning">
          <TriangleAlert aria-hidden />
          <AlertDescription>
            {read.session && <p>{t('mcp.read.session')}</p>}
            {read.truncated && <p>{t('mcp.read.truncated')}</p>}
          </AlertDescription>
        </Alert>
      )}
    </>
  )
}

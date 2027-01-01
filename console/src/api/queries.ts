import { queryOptions, useQueries, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useRef } from 'react'

import { ApiError, adminApi, call, fetchAll, type Schemas } from './client'

/**
 * Read hooks of the Admin API. Query keys start with `['org', orgId, ...]` for tenant
 * data, so a write can invalidate everything of one organization at once.
 */
const PAGE = 200

export type Organization = Schemas['Organization']
export type Project = Schemas['Project']
export type Provider = Schemas['Provider']
export type Deployment = Schemas['Deployment']
export type LogicalModel = Schemas['LogicalModel']
export type ApiKey = Schemas['ApiKey']
export type AccessToken = Schemas['AccessToken']
export type Node = Schemas['Node']
export type ReceiptKey = Schemas['ReceiptKey']
export type ConfigVersion = Schemas['ConfigVersion']
export type AuditEvent = Schemas['AuditEvent']
export type Membership = Schemas['Membership']
export type ConsoleSession = Schemas['ConsoleSession']
export type Invitation = Schemas['Invitation']
export type Directory = Schemas['Directory']
export type DirectoryToken = Schemas['DirectoryToken']
export type DirectoryGroup = Schemas['DirectoryGroup']
export type DirectoryGroupMapping = Schemas['DirectoryGroupMapping']
export type IdentityProvider = Schemas['IdentityProvider']
export type PriceList = Schemas['PriceList']
export type UsageReport = Schemas['UsageReport']
export type ClientAccess = Schemas['ClientAccess']
export type CapabilityTest = Schemas['CapabilityTest']
export type McpServer = Schemas['McpServer']
export type McpCatalog = Schemas['McpCatalog']
export type McpElement = Schemas['McpElement']

export const keys = {
  organizations: ['organizations'] as const,
  organization: (org: string) => ['org', org, 'detail'] as const,
  projects: (org: string) => ['org', org, 'projects'] as const,
  providers: (org: string) => ['org', org, 'providers'] as const,
  deployments: (org: string, provider: string) => ['org', org, 'deployments', provider] as const,
  capabilityTests: (org: string, provider: string) => ['org', org, 'capability-tests', provider] as const,
  upstreamModels: (org: string, provider: string) => ['org', org, 'upstream-models', provider] as const,
  models: (org: string) => ['org', org, 'models'] as const,
  mcpServers: (org: string) => ['org', org, 'mcp-servers'] as const,
  mcpCatalog: (org: string, server: string) => ['org', org, 'mcp-servers', server, 'catalog'] as const,
  apiKeys: (org: string, project: string) => ['org', org, 'keys', project] as const,
  members: (org: string) => ['org', org, 'members'] as const,
  sessions: (org: string) => ['org', org, 'sessions'] as const,
  invitations: (org: string) => ['org', org, 'invitations'] as const,
  directory: (org: string) => ['org', org, 'directory'] as const,
  directoryGroups: (org: string) => ['org', org, 'directory-groups'] as const,
  identityProviders: (org: string) => ['org', org, 'identity-providers'] as const,
  priceLists: (org: string) => ['org', org, 'price-lists'] as const,
  usage: (org: string) => ['org', org, 'usage'] as const,
  versions: (org: string) => ['org', org, 'config', 'versions'] as const,
  configDocument: (org: string, version: number) => ['org', org, 'config', 'document', version] as const,
  versionDiff: (org: string, from: number, to: number) => ['org', org, 'config', 'diff', from, to] as const,
  // Not under `config`: a save must not run the plan again behind the page.
  rollbackPlan: (org: string, version: number) => ['org', org, 'rollback-plan', version] as const,
  propagation: (org: string) => ['org', org, 'config', 'propagation'] as const,
  accessTokens: ['me', 'access-tokens'] as const,
  ownSessions: ['me', 'sessions'] as const,
  installationSettings: ['installation', 'settings'] as const,
  clientAccess: ['installation', 'client-access'] as const,
  nodes: ['installation', 'nodes'] as const,
  receiptKeys: ['installation', 'receipt-keys'] as const,
  signingKey: ['installation', 'signing-key'] as const,
}

/**
 * The provider test as a query: the models the provider offers and, for Ollama, the
 * server's default context as loaded models show it. Not retried: a failure is an answer.
 */
export function providerTestQuery(org: string, provider: string) {
  return queryOptions({
    queryKey: keys.upstreamModels(org, provider),
    queryFn: async () =>
      (
        await call(
          adminApi.POST('/organizations/{org_id}/providers/{provider_id}/test', {
            params: { path: { org_id: org, provider_id: provider } },
          }),
        )
      ).data,
    staleTime: 60_000,
    retry: false,
  })
}

export function useOrganizations() {
  return useQuery({
    queryKey: keys.organizations,
    queryFn: () =>
      fetchAll<Organization>((cursor) => call(adminApi.GET('/organizations', { params: { query: { limit: PAGE, cursor } } }))),
  })
}

export function useProjects(org: string) {
  return useQuery({
    queryKey: keys.projects(org),
    queryFn: () =>
      fetchAll<Project>((cursor) =>
        call(
          adminApi.GET('/organizations/{org_id}/projects', {
            params: { path: { org_id: org }, query: { limit: PAGE, cursor } },
          }),
        ),
      ),
  })
}

export function useProviders(org: string) {
  return useQuery({
    queryKey: keys.providers(org),
    queryFn: () =>
      fetchAll<Provider>((cursor) =>
        call(
          adminApi.GET('/organizations/{org_id}/providers', {
            params: { path: { org_id: org }, query: { limit: PAGE, cursor } },
          }),
        ),
      ),
  })
}

/** The MCP servers of the organization; only its administrators may read them. */
export function useMcpServers(org: string, enabled = true) {
  return useQuery({
    queryKey: keys.mcpServers(org),
    enabled,
    queryFn: () =>
      fetchAll<McpServer>((cursor) =>
        call(
          adminApi.GET('/organizations/{org_id}/mcp-servers', {
            params: { path: { org_id: org }, query: { limit: PAGE, cursor } },
          }),
        ),
      ),
  })
}

async function listDeployments(org: string, provider: string) {
  return fetchAll<Deployment>((cursor) =>
    call(
      adminApi.GET('/organizations/{org_id}/providers/{provider_id}/deployments', {
        params: { path: { org_id: org, provider_id: provider }, query: { limit: PAGE, cursor } },
      }),
    ),
  )
}

export function useDeployments(org: string, provider: string) {
  return useQuery({ queryKey: keys.deployments(org, provider), queryFn: () => listDeployments(org, provider) })
}

/** A capability test still waiting for a node or running on one. */
export const isActive = (t: CapabilityTest) => t.state === 'queued' || t.state === 'running'

/**
 * The latest capability tests of a provider's deployments, newest first. While one is
 * queued or running the list is read again every two seconds; when one ends, the
 * deployments are read again too, since their observed capabilities changed.
 */
export function useCapabilityTests(org: string, provider: string) {
  const queryClient = useQueryClient()
  const query = useQuery({
    queryKey: keys.capabilityTests(org, provider),
    queryFn: async () =>
      (
        await call(
          adminApi.GET('/organizations/{org_id}/capability-tests', {
            params: { path: { org_id: org }, query: { provider_id: provider, limit: 50 } },
          }),
        )
      ).data.data,
    refetchInterval: (q) => (q.state.data?.some(isActive) ? 2000 : false),
  })
  const active = query.data?.filter(isActive).length ?? 0
  const before = useRef(active)
  useEffect(() => {
    if (active < before.current) void queryClient.invalidateQueries({ queryKey: keys.deployments(org, provider) })
    before.current = active
  }, [active, org, provider, queryClient])
  return query
}

/** Every deployment of the organization, with its provider: for routes and key filters. */
export function useAllDeployments(org: string) {
  const providers = useProviders(org)
  const list = providers.data ?? []
  const results = useQueries({
    queries: list.map((p) => ({ queryKey: keys.deployments(org, p.id), queryFn: () => listDeployments(org, p.id) })),
  })
  const pending = providers.isPending || results.some((r) => r.isPending)
  const error = providers.error ?? results.find((r) => r.error)?.error ?? null
  const data = pending
    ? undefined
    : list.flatMap((p, i) => (results[i]?.data ?? []).map((d) => ({ ...d, provider: p })))
  return { data, error, isPending: pending }
}

export function useModels(org: string) {
  return useQuery({
    queryKey: keys.models(org),
    queryFn: () =>
      fetchAll<LogicalModel>((cursor) =>
        call(
          adminApi.GET('/organizations/{org_id}/models', {
            params: { path: { org_id: org }, query: { limit: PAGE, cursor } },
          }),
        ),
      ),
  })
}

export function useApiKeys(org: string, project: string | undefined) {
  return useQuery({
    queryKey: keys.apiKeys(org, project ?? ''),
    enabled: Boolean(project),
    queryFn: () =>
      fetchAll<ApiKey>((cursor) =>
        call(
          adminApi.GET('/organizations/{org_id}/projects/{project_id}/keys', {
            params: { path: { org_id: org, project_id: project! }, query: { limit: PAGE, cursor } },
          }),
        ),
      ),
  })
}

export function useConfigVersions(org: string, limit = 10) {
  return useQuery({
    queryKey: [...keys.versions(org), limit],
    queryFn: async () =>
      (
        await call(
          adminApi.GET('/organizations/{org_id}/config/versions', {
            params: { path: { org_id: org }, query: { limit } },
          }),
        )
      ).data.data,
  })
}

export function usePropagation(org: string) {
  return useQuery({
    queryKey: keys.propagation(org),
    queryFn: async () =>
      (await call(adminApi.GET('/organizations/{org_id}/config/propagation', { params: { path: { org_id: org } } }))).data,
    refetchInterval: 15_000,
  })
}

export function useMembers(org: string) {
  return useQuery({
    queryKey: keys.members(org),
    queryFn: () =>
      fetchAll<Membership>((cursor) =>
        call(
          adminApi.GET('/organizations/{org_id}/members', {
            params: { path: { org_id: org }, query: { limit: PAGE, cursor } },
          }),
        ),
      ),
  })
}

/** Open console sessions of the organization, for its administrators. */
export function useSessions(org: string) {
  return useQuery({
    queryKey: keys.sessions(org),
    queryFn: () =>
      fetchAll<ConsoleSession>((cursor) =>
        call(
          adminApi.GET('/organizations/{org_id}/sessions', {
            params: { path: { org_id: org }, query: { limit: PAGE, cursor } },
          }),
        ),
      ),
  })
}

export function useInvitations(org: string) {
  return useQuery({
    queryKey: keys.invitations(org),
    queryFn: () =>
      fetchAll<Invitation>((cursor) =>
        call(
          adminApi.GET('/organizations/{org_id}/invitations', {
            params: { path: { org_id: org }, query: { limit: PAGE, cursor } },
          }),
        ),
      ),
  })
}

/** The company directory; `null` when the organization has none. */
export function useDirectory(org: string) {
  return useQuery({
    queryKey: keys.directory(org),
    queryFn: async () => {
      try {
        return (await call(adminApi.GET('/organizations/{org_id}/directory', { params: { path: { org_id: org } } }))).data
      } catch (e) {
        if (e instanceof ApiError && e.code === 'not_found') return null
        throw e
      }
    },
  })
}

export function useDirectoryGroups(org: string) {
  return useQuery({
    queryKey: keys.directoryGroups(org),
    queryFn: () =>
      fetchAll<DirectoryGroup>((cursor) =>
        call(
          adminApi.GET('/organizations/{org_id}/directory/groups', {
            params: { path: { org_id: org }, query: { limit: PAGE, cursor } },
          }),
        ),
      ),
  })
}

export function useIdentityProviders(org: string) {
  return useQuery({
    queryKey: keys.identityProviders(org),
    queryFn: async () =>
      (await call(adminApi.GET('/organizations/{org_id}/identity-providers', { params: { path: { org_id: org } } }))).data.data,
  })
}

export function useOrganizationDetail(org: string) {
  return useQuery({
    queryKey: keys.organization(org),
    queryFn: async () => (await call(adminApi.GET('/organizations/{org_id}', { params: { path: { org_id: org } } }))).data,
  })
}

export function usePriceLists(org: string, enabled = true) {
  return useQuery({
    queryKey: keys.priceLists(org),
    enabled,
    queryFn: () =>
      fetchAll<PriceList>((cursor) =>
        call(
          adminApi.GET('/organizations/{org_id}/price-lists', {
            params: { path: { org_id: org }, query: { limit: PAGE, cursor } },
          }),
        ),
      ),
  })
}

/** The address clients call (ADR-0033), readable by every signed-in user; null until set. */
export function useClientAccess() {
  return useQuery({
    queryKey: keys.clientAccess,
    queryFn: async () => (await call(adminApi.GET('/installation/client-access'))).data,
    staleTime: 5 * 60_000,
  })
}

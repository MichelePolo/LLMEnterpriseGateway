import { createContext, useContext, useMemo, useState, type ReactNode } from 'react'

import { useMe, type CurrentUser } from './session'

type Membership = CurrentUser['organizations'][number]

interface OrganizationContext {
  /** The organization the console is working on; null if the user belongs to none. */
  current: Membership | null
  organizations: Membership[]
  select: (orgId: string) => void
  /** The `default` organization stays hidden while it is the only one (dashboard.md). */
  showSwitcher: boolean
  isOrgAdmin: boolean
  /** Organization administrator or auditor: reads the audit and every project. */
  isAuditor: boolean
  /** Reads configuration every project sees (models): admin, auditor or a project role. */
  isReader: boolean
  /** May read recorded payloads of the current organization. */
  isPayloadReader: boolean
  /** Projects where the user may chat: `project_member` or above (ADR-0036). */
  chatProjects: Membership['projects']
  /** Effective role on a project, as `/me` computes it. */
  projectRole: (projectId: string) => ProjectRoleName | undefined
}

export type ProjectRoleName = Membership['projects'][number]['role']

const KEY = 'lgw-organization'
const Ctx = createContext<OrganizationContext | null>(null)

export function OrganizationProvider({ children }: { children: ReactNode }) {
  const me = useMe()
  const [selected, setSelected] = useState<string | null>(() => localStorage.getItem(KEY))
  const value = useMemo<OrganizationContext>(() => {
    const orgs = me.organizations
    const current = orgs.find((o) => o.organization_id === selected) ?? orgs[0] ?? null
    const admin = current?.roles.includes('org_admin') ?? false
    return {
      current,
      organizations: orgs,
      select: (id) => {
        localStorage.setItem(KEY, id)
        setSelected(id)
      },
      showSwitcher: orgs.length > 1,
      isOrgAdmin: admin,
      isAuditor: admin || (current?.roles.includes('auditor') ?? false),
      isReader: admin || (current?.roles.includes('auditor') ?? false) || (current?.projects.length ?? 0) > 0,
      isPayloadReader: current?.payload_reader ?? false,
      chatProjects: (current?.projects ?? []).filter((p) => p.role === 'project_admin' || p.role === 'project_member'),
      projectRole: (projectId) => current?.projects.find((p) => p.project_id === projectId)?.role,
    }
  }, [me, selected])
  return <Ctx value={value}>{children}</Ctx>
}

// oxlint-disable-next-line react/only-export-components
export function useOrganization(): OrganizationContext {
  const c = useContext(Ctx)
  if (!c) throw new Error('useOrganization outside OrganizationProvider')
  return c
}

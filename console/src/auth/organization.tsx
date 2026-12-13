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
}

const KEY = 'lgw-organization'
const Ctx = createContext<OrganizationContext | null>(null)

export function OrganizationProvider({ children }: { children: ReactNode }) {
  const me = useMe()
  const [selected, setSelected] = useState<string | null>(() => localStorage.getItem(KEY))
  const value = useMemo<OrganizationContext>(() => {
    const orgs = me.organizations
    const current = orgs.find((o) => o.organization_id === selected) ?? orgs[0] ?? null
    return {
      current,
      organizations: orgs,
      select: (id) => {
        localStorage.setItem(KEY, id)
        setSelected(id)
      },
      showSwitcher: orgs.length > 1,
      isOrgAdmin: current?.roles.includes('org_admin') ?? false,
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

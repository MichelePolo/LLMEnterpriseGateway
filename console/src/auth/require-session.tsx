import { Navigate, Outlet, useLocation } from 'react-router'

import { FullPageState } from '@/components/app/full-page-state'

import { OrganizationProvider } from './organization'
import { useSession } from './session'
import { useSetupStatus } from './setup-status'

/**
 * Guard of every page inside the console: first-run setup first, then a signed-in user
 * (OIDC session or personal access token, ADR-0022), then the organization context.
 */
export function RequireSession() {
  const location = useLocation()
  const setup = useSetupStatus()
  const { signedIn, me, loading, error, retry } = useSession()

  if (setup.isPending) return <FullPageState />
  if (setup.error) return <FullPageState error={setup.error} onRetry={() => void setup.refetch()} />
  if (setup.data.required) return <Navigate to="/setup" replace />
  if (loading) return <FullPageState />
  if (error && !me) return <FullPageState error={error} onRetry={retry} />
  if (!signedIn || !me) return <Navigate to="/login" replace state={{ from: location.pathname }} />
  return (
    <OrganizationProvider>
      <Outlet />
    </OrganizationProvider>
  )
}

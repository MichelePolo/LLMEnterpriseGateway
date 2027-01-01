import { QueryClientProvider } from '@tanstack/react-query'
import { lazy, Suspense } from 'react'
import { BrowserRouter, Route, Routes } from 'react-router'

import { makeQueryClient } from '@/api/query-client'
import { RequireSession } from '@/auth/require-session'
import { SessionProvider } from '@/auth/session'
import { AppShell } from '@/components/app/app-shell'
import { FullPageState } from '@/components/app/full-page-state'
import { Toaster } from '@/components/ui/sonner'
import { TooltipProvider } from '@/components/ui/tooltip'
import { LoginPage } from '@/pages/login-page'
import { NotFoundPage } from '@/pages/not-found-page'
import { OverviewPage } from '@/pages/overview-page'
import { SetupPage } from '@/pages/setup-page'
import { ThemeProvider } from '@/theme/theme-provider'


// Section pages load on first visit; setup, login and overview are in the main bundle.
const AccessPage = lazy(() => import('@/pages/access/access-page').then((m) => ({ default: m.AccessPage })))
const AccountPage = lazy(() => import('@/pages/account-page').then((m) => ({ default: m.AccountPage })))
const DocsPage = lazy(() => import('@/pages/docs/docs-page').then((m) => ({ default: m.DocsPage })))
const EndpointsPage = lazy(() => import('@/pages/endpoints-page').then((m) => ({ default: m.EndpointsPage })))
const ChatPage = lazy(() => import('@/pages/chat/chat-page').then((m) => ({ default: m.ChatPage })))
const AuditPage = lazy(() => import('@/pages/audit-page').then((m) => ({ default: m.AuditPage })))
const KeysPage = lazy(() => import('@/pages/keys/keys-page').then((m) => ({ default: m.KeysPage })))
const McpServerDetailPage = lazy(() => import('@/pages/mcp/mcp-server-detail-page').then((m) => ({ default: m.McpServerDetailPage })))
const McpServersPage = lazy(() => import('@/pages/mcp/mcp-servers-page').then((m) => ({ default: m.McpServersPage })))
const ModelsPage = lazy(() => import('@/pages/models/models-page').then((m) => ({ default: m.ModelsPage })))
const OrganizationsPage = lazy(() => import('@/pages/organizations/organizations-page').then((m) => ({ default: m.OrganizationsPage })))
const PoliciesPage = lazy(() => import('@/pages/policies/policies-page').then((m) => ({ default: m.PoliciesPage })))
const ProviderDetailPage = lazy(() => import('@/pages/providers/provider-detail-page').then((m) => ({ default: m.ProviderDetailPage })))
const ProvidersPage = lazy(() => import('@/pages/providers/providers-page').then((m) => ({ default: m.ProvidersPage })))
const ObservabilityPage = lazy(() => import('@/pages/observability-page').then((m) => ({ default: m.ObservabilityPage })))
const UsagePage = lazy(() => import('@/pages/usage-page').then((m) => ({ default: m.UsagePage })))
const SettingsPage = lazy(() => import('@/pages/settings-page').then((m) => ({ default: m.SettingsPage })))

const VersionsPage = lazy(() => import('@/pages/versions/versions-page').then((m) => ({ default: m.VersionsPage })))
const RollbackPage = lazy(() => import('@/pages/versions/rollback-page').then((m) => ({ default: m.RollbackPage })))

const queryClient = makeQueryClient()

/** Routes of the console; exported for tests. */
// oxlint-disable-next-line react/only-export-components
export function AppRoutes() {
  return (
    <Suspense fallback={<FullPageState />}>
      <Routes>
        <Route path="/setup" element={<SetupPage />} />
        <Route path="/login" element={<LoginPage />} />
        <Route element={<RequireSession />}>
          <Route element={<AppShell />}>
            <Route index element={<OverviewPage />} />
            <Route path="chat" element={<ChatPage />} />
            <Route path="providers" element={<ProvidersPage />} />
            <Route path="providers/:providerId" element={<ProviderDetailPage />} />
            <Route path="models" element={<ModelsPage />} />
            <Route path="mcp-servers" element={<McpServersPage />} />
            <Route path="mcp-servers/:serverId" element={<McpServerDetailPage />} />
            <Route path="keys" element={<KeysPage />} />
            <Route path="endpoints" element={<EndpointsPage />} />
            <Route path="observability" element={<ObservabilityPage />} />
            <Route path="usage" element={<UsagePage />} />
            <Route path="organizations" element={<OrganizationsPage />} />
            <Route path="access" element={<AccessPage />} />
            <Route path="policies" element={<PoliciesPage />} />
            <Route path="versions" element={<VersionsPage />} />
            <Route path="versions/:version/rollback" element={<RollbackPage />} />
            <Route path="audit" element={<AuditPage />} />
            <Route path="settings" element={<SettingsPage />} />
            <Route path="account" element={<AccountPage />} />
            <Route path="docs" element={<DocsPage />} />
            <Route path="docs/:slug" element={<DocsPage />} />
            <Route path="*" element={<NotFoundPage />} />
          </Route>
        </Route>
      </Routes>
    </Suspense>
  )
}

export default function App() {
  return (
    <QueryClientProvider client={queryClient}>
      <ThemeProvider>
        <TooltipProvider>
          <BrowserRouter>
            <SessionProvider>
              <AppRoutes />
            </SessionProvider>
          </BrowserRouter>
          <Toaster />
        </TooltipProvider>
      </ThemeProvider>
    </QueryClientProvider>
  )
}

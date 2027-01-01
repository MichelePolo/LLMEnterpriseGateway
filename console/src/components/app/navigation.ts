import {
  Activity,
  Boxes,
  Building2,
  ChartColumn,
  History,
  KeyRound,
  LayoutDashboard,
  MessagesSquare,
  Plug,
  ScrollText,
  Server,
  Settings,
  ShieldCheck,
  Users,
  Wrench,
  type LucideIcon,
} from 'lucide-react'

/** Navigation keys double as i18n keys under `nav.`. */
export type NavKey =
  | 'overview'
  | 'chat'
  | 'organizations'
  | 'access'
  | 'keys'
  | 'endpoints'
  | 'providers'
  | 'models'
  | 'mcpServers'
  | 'policies'
  | 'usage'
  | 'observability'
  | 'versions'
  | 'audit'
  | 'settings'

/**
 * Who sees an item, mirroring the `x-required-role` of the pages' main reads:
 * `installation` (installation administrator), `orgAdmin`, `auditor` (organization
 * administrator or auditor), `reader` (also anyone with a project role), `chat` (a
 * project role that may write: member or administrator).
 */
export type NavRequirement = 'installation' | 'orgAdmin' | 'auditor' | 'reader' | 'chat'

export interface NavItem {
  key: NavKey
  path: string
  icon: LucideIcon
  requires?: NavRequirement
}

export const NAV_SECTIONS: { key: 'gateway' | 'governance'; items: NavItem[] }[] = [
  {
    key: 'gateway',
    items: [
      { key: 'overview', path: '/', icon: LayoutDashboard },
      { key: 'chat', path: '/chat', icon: MessagesSquare, requires: 'chat' },
      { key: 'providers', path: '/providers', icon: Server, requires: 'orgAdmin' },
      { key: 'models', path: '/models', icon: Boxes, requires: 'reader' },
      { key: 'mcpServers', path: '/mcp-servers', icon: Wrench, requires: 'orgAdmin' },
      { key: 'keys', path: '/keys', icon: KeyRound, requires: 'reader' },
      { key: 'endpoints', path: '/endpoints', icon: Plug },
      { key: 'usage', path: '/usage', icon: ChartColumn, requires: 'reader' },
      { key: 'observability', path: '/observability', icon: Activity, requires: 'reader' },
    ],
  },
  {
    key: 'governance',
    items: [
      { key: 'organizations', path: '/organizations', icon: Building2 },
      { key: 'access', path: '/access', icon: Users, requires: 'orgAdmin' },
      { key: 'policies', path: '/policies', icon: ShieldCheck, requires: 'orgAdmin' },
      { key: 'versions', path: '/versions', icon: History, requires: 'orgAdmin' },
      { key: 'audit', path: '/audit', icon: ScrollText, requires: 'auditor' },
      { key: 'settings', path: '/settings', icon: Settings, requires: 'installation' },
    ],
  },
]

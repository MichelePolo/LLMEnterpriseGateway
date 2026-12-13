import { useTranslation } from 'react-i18next'

import type { Project } from '@/api/queries'
import { Checkbox } from '@/components/ui/checkbox'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'

export type OrgRoleName = 'org_admin' | 'auditor'
export type ProjectRoleName = 'project_admin' | 'project_member' | 'project_viewer'
export interface ProjectGrant {
  project_id: string
  role: ProjectRoleName
}

// oxlint-disable-next-line react/only-export-components
export const ORG_ROLES: OrgRoleName[] = ['org_admin', 'auditor']
// oxlint-disable-next-line react/only-export-components
export const PROJECT_ROLES: ProjectRoleName[] = ['project_admin', 'project_member', 'project_viewer']

/** Organization roles as checkboxes. */
export function OrgRolesEditor({
  idPrefix,
  value,
  onChange,
}: {
  idPrefix: string
  value: OrgRoleName[]
  onChange: (roles: OrgRoleName[]) => void
}) {
  const { t } = useTranslation()
  return (
    <fieldset className="grid gap-2">
      <legend className="mb-1 text-sm font-medium">{t('access.field.orgRoles')}</legend>
      {ORG_ROLES.map((r) => (
        <div key={r} className="flex items-start gap-2">
          <Checkbox
            id={`${idPrefix}-${r}`}
            checked={value.includes(r)}
            onCheckedChange={(v) => onChange(v === true ? [...value, r] : value.filter((x) => x !== r))}
          />
          <div className="grid gap-0.5">
            <Label htmlFor={`${idPrefix}-${r}`}>{t(`access.role.${r}`)}</Label>
            <p className="text-muted-foreground text-xs">{t(`access.roleHint.${r}`)}</p>
          </div>
        </div>
      ))}
    </fieldset>
  )
}

/**
 * The payload reader permission: separate from the roles, an organization admin does not
 * read payloads unless granted it (ADR-0025).
 */
export function PayloadReaderEditor({ id, value, onChange }: { id: string; value: boolean; onChange: (v: boolean) => void }) {
  const { t } = useTranslation()
  return (
    <fieldset className="grid gap-2">
      <legend className="mb-1 text-sm font-medium">{t('access.field.extraPermissions')}</legend>
      <div className="flex items-start gap-2">
        <Checkbox id={id} checked={value} onCheckedChange={(v) => onChange(v === true)} />
        <div className="grid gap-0.5">
          <Label htmlFor={id}>{t('access.payloadReader.label')}</Label>
          <p className="text-muted-foreground text-xs">{t('access.payloadReader.hint')}</p>
        </div>
      </div>
    </fieldset>
  )
}

/** One role (or none) per active project. */
export function ProjectRolesEditor({
  idPrefix,
  projects,
  value,
  onChange,
}: {
  idPrefix: string
  projects: Project[]
  value: ProjectGrant[]
  onChange: (grants: ProjectGrant[]) => void
}) {
  const { t } = useTranslation()
  const active = projects.filter((p) => p.status === 'active')
  if (active.length === 0) return null
  return (
    <fieldset className="grid gap-2">
      <legend className="mb-1 text-sm font-medium">{t('access.field.projectRoles')}</legend>
      {active.map((p) => {
        const id = `${idPrefix}-p-${p.id}`
        const current = value.find((g) => g.project_id === p.id)?.role ?? ''
        return (
          <div key={p.id} className="grid grid-cols-[1fr_12rem] items-center gap-2">
            <Label htmlFor={id} className="truncate">
              {p.name}
            </Label>
            <NativeSelect
              id={id}
              value={current}
              onChange={(e) => {
                const rest = value.filter((g) => g.project_id !== p.id)
                const role = e.target.value as ProjectRoleName | ''
                onChange(role ? [...rest, { project_id: p.id, role }] : rest)
              }}
            >
              <option value="">{t('access.role.none')}</option>
              {PROJECT_ROLES.map((r) => (
                <option key={r} value={r}>
                  {t(`access.role.${r}`)}
                </option>
              ))}
            </NativeSelect>
          </div>
        )
      })}
    </fieldset>
  )
}

/** Short text of roles for tables: "Admin, Progetto default: membro". */
// oxlint-disable-next-line react/only-export-components
export function useRoleSummary() {
  const { t } = useTranslation()
  return (roles: string[] | undefined, projects: ProjectGrant[] | undefined, names: Map<string, string>) => {
    const parts = (roles ?? []).map((r) => t(`access.role.${r}`, { defaultValue: r }))
    for (const g of projects ?? []) {
      parts.push(`${names.get(g.project_id) ?? g.project_id}: ${t(`access.role.${g.role}`)}`)
    }
    return parts.length ? parts.join(', ') : '—'
  }
}

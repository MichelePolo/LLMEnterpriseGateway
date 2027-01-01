import { useTranslation } from 'react-i18next'

import type { Schemas } from '@/api/client'
import { DiffText } from '@/components/app/diff-text'
import { StatusBadge } from '@/components/app/status-badge'
import { definitionText, visible } from '@/lib/definition'
import { useResourceName } from '@/lib/resources'

export type ConfigChange = Schemas['ConfigChange']

const TONE = { created: 'success', updated: 'info', deleted: 'warning' } as const
/** Up to this many resources their fields are open from the start. */
const OPEN_UP_TO = 5

const text = (value: unknown) => (value === null || value === undefined ? null : definitionText(value))

/**
 * Differences by resource, with every field before and after. `labels` names the two
 * sides; `actions` is false where the change is a difference that stays, not an action.
 */
export function ChangeList({
  changes,
  labels,
  actions = true,
}: {
  changes: ConfigChange[]
  labels?: { removed: string; added: string }
  actions?: boolean
}) {
  const { t } = useTranslation()
  const resourceName = useResourceName()
  const sides = labels ?? { removed: t('versions.before'), added: t('versions.after') }
  return (
    <ul className="divide-y rounded-lg border">
      {changes.map((c) => (
        <li key={`${c.resource_type}/${c.resource_id}`} className="px-3 py-2.5">
          <details open={changes.length <= OPEN_UP_TO}>
            <summary className="cursor-pointer text-sm">
              <span className="inline-flex flex-wrap items-center gap-x-2 gap-y-1 align-middle">
                {actions && <StatusBadge tone={TONE[c.action]}>{t(`change.${c.action}`)}</StatusBadge>}
                <span className="text-muted-foreground">{resourceName(c.resource_type)}</span>
                <span className="font-medium wrap-anywhere">{visible(c.name ?? c.resource_id)}</span>
              </span>
            </summary>
            <dl className="mt-2 grid gap-2">
              {c.fields.map((f) => (
                <div key={f.field} className="grid gap-1">
                  <dt className="text-muted-foreground font-mono text-xs wrap-anywhere">{visible(f.field)}</dt>
                  <dd>
                    <pre className="bg-muted max-h-80 overflow-auto rounded-md px-3 py-2 font-mono text-xs whitespace-pre-wrap wrap-anywhere">
                      <DiffText before={text(f.before)} after={text(f.after)} labels={sides} />
                    </pre>
                  </dd>
                </div>
              ))}
            </dl>
          </details>
        </li>
      ))}
    </ul>
  )
}

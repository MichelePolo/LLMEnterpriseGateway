import { useTranslation } from 'react-i18next'

import type { Schemas } from '@/api/client'
import { DiffText } from '@/components/app/diff-text'
import { StatusBadge } from '@/components/app/status-badge'
import { definitionText, visible } from '@/lib/definition'
import { useResourceName } from '@/lib/resources'

import { named, type Names } from './names'

export type ConfigChange = Schemas['ConfigChange']

const TONE = { created: 'success', updated: 'info', deleted: 'warning' } as const
/** Up to this many resources their fields are open from the start. */
const OPEN_UP_TO = 5

const text = (value: unknown) => (value === null || value === undefined ? null : definitionText(value))

/**
 * Differences by resource, with every field before and after. `stays` is for differences
 * that remain after a rollback to that version: nothing happens to those resources, so
 * they are told as a state, not as an action.
 */
export function ChangeList({
  changes,
  names,
  stays,
}: {
  changes: ConfigChange[]
  names: Names
  stays?: number
}) {
  const { t } = useTranslation()
  const resourceName = useResourceName()
  const sides =
    stays === undefined
      ? { removed: t('versions.before'), added: t('versions.after') }
      : { removed: t('versions.rollback.stays'), added: t('versions.rollback.inVersion', { version: stays }) }
  return (
    <ul className="divide-y rounded-lg border">
      {changes.map((c) => (
        <li key={`${c.resource_type}/${c.resource_id}`} className="px-3 py-2.5">
          <details open={changes.length <= OPEN_UP_TO && (stays === undefined || c.action === 'updated')}>
            <summary className="cursor-pointer text-sm">
              <span className="inline-flex flex-wrap items-center gap-x-2 gap-y-1 align-middle">
                {stays === undefined && <StatusBadge tone={TONE[c.action]}>{t(`change.${c.action}`)}</StatusBadge>}
                <span className="text-muted-foreground">{resourceName(c.resource_type)}</span>
                <span className="font-medium wrap-anywhere">{visible(c.name ?? c.resource_id)}</span>
                {stays !== undefined && c.action !== 'updated' && (
                  <span className="text-muted-foreground">{t(`versions.rollback.only.${c.action}`, { version: stays })}</span>
                )}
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
                    {named(f, names).map(([id, name]) => (
                      <p key={id} className="text-muted-foreground mt-1 text-xs wrap-anywhere">
                        <code className="font-mono">{id}</code>: <span className="text-foreground">{visible(name)}</span>
                      </p>
                    ))}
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

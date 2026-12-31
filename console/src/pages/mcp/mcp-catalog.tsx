import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Check, TriangleAlert, Undo2, Wrench } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { adminApi, call, type Schemas } from '@/api/client'
import { keys, type McpCatalog, type McpElement } from '@/api/queries'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { EmptyState } from '@/components/app/empty-state'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import { Label } from '@/components/ui/label'
import { NativeSelect } from '@/components/ui/native-select'
import { definitionText, hasHidden, lineDiff, visible, type DiffLine } from '@/lib/definition'
import { useFormat } from '@/lib/format'
import { useProblemMessage } from '@/lib/problems'
import { useSaveFeedback } from '@/lib/save-feedback'
import { cn } from '@/lib/utils'

import { StateBadge } from './mcp-badges'

type Kind = McpElement['kind']
type Item = { kind: Kind; key: string; digest: string }
/** What an approval names: always the digest of the text shown on the page. */
type Approval = { items?: Item[]; instructions_digest?: string }
type Revocation = { name: string; body: { items?: Pick<Item, 'kind' | 'key'>[]; instructions?: true } }

const KINDS: Kind[] = ['tool', 'resource', 'resource_template', 'prompt']
/** Elements a single approval may name. */
const MAX_ITEMS = 200

type Stated = Pick<McpElement, 'state'>
const FILTERS: Record<'all' | 'pending' | 'approved' | 'missing', (e: Stated) => boolean> = {
  all: () => true,
  pending: (e) => e.state === 'new' || e.state === 'changed',
  approved: (e) => e.state === 'approved',
  missing: (e) => e.state === 'missing',
}
type Filter = keyof typeof FILTERS

const idOf = (e: { kind: Kind; key: string }) => `${e.kind}\n${e.key}`

/** The element as an approval names it, or null when there is nothing to approve. */
function approvable(e: McpElement): Item | null {
  return FILTERS.pending(e) && e.digest && !e.problem ? { kind: e.kind, key: e.key, digest: e.digest } : null
}

function textOf(definition: unknown, member: string): string | undefined {
  const value = (definition as Record<string, unknown> | undefined)?.[member]
  return typeof value === 'string' && value.trim() !== '' ? value : undefined
}

/** What the server declares, what is approved, and the way from one to the other. */
export function Catalog({ orgId, serverId, catalog }: { orgId: string; serverId: string; catalog: McpCatalog }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const message = useProblemMessage()
  const [filter, setFilter] = useState<Filter>('all')
  // By element, the digest that was on the page when it was selected: a definition that
  // changes under the selection is no longer selected.
  const [selection, setSelection] = useState<ReadonlyMap<string, string>>(new Map())
  const [revoking, setRevoking] = useState<Revocation | null>(null)

  const change = useMutation({
    mutationFn: async (v: { approve: Approval } | { revoke: Revocation['body'] }) => {
      const params = { path: { org_id: orgId, mcp_server_id: serverId } }
      return 'approve' in v
        ? call(adminApi.POST('/organizations/{org_id}/mcp-servers/{mcp_server_id}/catalog/approve', { params, body: v.approve }))
        : call(adminApi.POST('/organizations/{org_id}/mcp-servers/{mcp_server_id}/catalog/revoke', { params, body: v.revoke }))
    },
    onSuccess: ({ response }, v) => saved(orgId, response, 'approve' in v ? t('mcp.catalog.approved') : t('mcp.catalog.revoked')),
    onError: (err) => toast.error(t('common.failed'), { description: message(err) }),
    // After a refusal too: the definitions may have changed since the page was read.
    onSettled: () => {
      setSelection(new Map())
      return queryClient.invalidateQueries({ queryKey: keys.mcpServers(orgId) })
    },
  })
  const approve = (body: Approval) => change.mutate({ approve: body })

  if (!catalog.last_read && catalog.elements.length === 0)
    return <EmptyState icon={Wrench} title={t('mcp.catalog.neverTitle')} description={t('mcp.catalog.neverDescription')} />

  const shown = catalog.elements.filter(FILTERS[filter])
  const pending = shown.map(approvable).filter((i) => i !== null)
  const selected = pending.filter((i) => selection.get(idOf(i)) === i.digest)
  const select = (items: Item[], on: boolean) =>
    setSelection((before) => {
      const next = new Map(before)
      for (const i of items) {
        if (on) next.set(idOf(i), i.digest)
        else next.delete(idOf(i))
      }
      return next
    })
  const { instructions } = catalog

  return (
    <section aria-labelledby="mcp-catalog" className="grid gap-4">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div className="max-w-prose">
          <h2 id="mcp-catalog" className="text-lg font-semibold">
            {t('mcp.catalog.title')}
          </h2>
          <p className="text-muted-foreground text-sm">{t('mcp.catalog.description')}</p>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="mcp-filter">{t('mcp.catalog.filter')}</Label>
          <NativeSelect id="mcp-filter" value={filter} onChange={(e) => setFilter(e.target.value as Filter)}>
            {(Object.keys(FILTERS) as Filter[]).map((f) => (
              <option key={f} value={f}>
                {t(`mcp.catalog.filters.${f}`)}
              </option>
            ))}
          </NativeSelect>
        </div>
      </div>

      {pending.length > 0 && (
        <div className="bg-muted/50 flex flex-wrap items-center gap-3 rounded-xl border px-4 py-3">
          <Checkbox
            id="mcp-select-all"
            checked={selected.length === pending.length ? true : selected.length > 0 ? 'indeterminate' : false}
            onCheckedChange={(v) => select(pending, v === true)}
          />
          <Label htmlFor="mcp-select-all" className="font-normal">
            {t('mcp.catalog.selectAll')}
          </Label>
          <Button
            size="sm"
            className="ml-auto"
            disabled={selected.length === 0 || selected.length > MAX_ITEMS || change.isPending}
            onClick={() => approve({ items: selected })}
          >
            <Check aria-hidden />
            {t('mcp.catalog.approveSelected', { count: selected.length })}
          </Button>
        </div>
      )}

      {instructions && FILTERS[filter](instructions) && (
        <Card size="sm">
          <CardContent className="grid gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <h3 className="font-medium">{t('mcp.catalog.instructions')}</h3>
              <StateBadge state={instructions.state} />
            </div>
            <p className="text-muted-foreground text-xs">{t('mcp.catalog.instructionsHint')}</p>
            <Definition declared={instructions.declared} approved={instructions.approved} state={instructions.state} open />
            <Actions
              name={t('mcp.catalog.instructions')}
              state={instructions.state}
              disabled={change.isPending}
              onApprove={
                FILTERS.pending(instructions) && instructions.digest
                  ? () => approve({ instructions_digest: instructions.digest })
                  : undefined
              }
              onRevoke={() => setRevoking({ name: t('mcp.catalog.instructions'), body: { instructions: true } })}
            />
          </CardContent>
        </Card>
      )}

      {catalog.elements.length === 0 ? (
        <EmptyState icon={Wrench} title={t('mcp.catalog.emptyTitle')} description={t('mcp.catalog.emptyDescription')} />
      ) : (
        shown.length === 0 && <p className="text-muted-foreground text-sm">{t('mcp.catalog.noMatch')}</p>
      )}

      {KINDS.map((kind) => {
        const elements = shown.filter((e) => e.kind === kind)
        if (elements.length === 0) return null
        return (
          <section key={kind} aria-label={t(`mcp.kind.${kind}`)} className="grid gap-2">
            <h3 className="font-medium">
              {t(`mcp.kind.${kind}`)} <span className="text-muted-foreground font-normal tabular-nums">{elements.length}</span>
            </h3>
            <Card className="gap-0 py-0">
              <CardContent className="divide-y">
                {elements.map((e) => {
                  const item = approvable(e)
                  return (
                    <ElementRow
                      key={idOf(e)}
                      element={e}
                      disabled={change.isPending}
                      selected={item !== null && selection.get(idOf(e)) === e.digest}
                      onSelect={item ? (on) => select([item], on) : undefined}
                      onApprove={item ? () => approve({ items: [item] }) : undefined}
                      onRevoke={() => setRevoking({ name: visible(e.key), body: { items: [{ kind: e.kind, key: e.key }] } })}
                    />
                  )
                })}
              </CardContent>
            </Card>
          </section>
        )
      })}

      <ConfirmDialog
        open={revoking !== null}
        onOpenChange={(o) => !o && setRevoking(null)}
        title={t('mcp.catalog.revokeTitle', { name: revoking?.name ?? '' })}
        description={t('mcp.catalog.revokeDescription')}
        confirmLabel={t('mcp.catalog.revoke')}
        onConfirm={() => revoking && change.mutate({ revoke: revoking.body })}
      />
    </section>
  )
}

function ElementRow({
  element,
  selected,
  disabled,
  onSelect,
  onApprove,
  onRevoke,
}: {
  element: McpElement
  selected: boolean
  disabled: boolean
  onSelect?: (on: boolean) => void
  onApprove?: () => void
  onRevoke: () => void
}) {
  const { t } = useTranslation()
  const name = visible(element.key)
  const definition = element.declared ?? element.approved
  const title = textOf(definition, 'title')
  const description = textOf(definition, 'description')
  return (
    <article aria-label={name} className="grid grid-cols-[1rem_1fr] gap-3 py-4 text-sm">
      <div className="pt-0.5">
        {onSelect && <Checkbox checked={selected} aria-label={t('mcp.catalog.select', { name })} onCheckedChange={(v) => onSelect(v === true)} />}
      </div>
      <div className="grid min-w-0 gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <code className="font-medium break-all">{name}</code>
          <StateBadge state={element.state} />
          {title && <span className="text-muted-foreground wrap-anywhere">{visible(title)}</span>}
        </div>
        {description && <p className="line-clamp-3 whitespace-pre-line wrap-anywhere">{visible(description)}</p>}
        {element.problem && <p className="text-destructive text-xs">{t(`mcp.catalog.problem.${element.problem}`)}</p>}
        <Definition declared={element.declared} approved={element.approved} state={element.state} />
        <Actions name={name} state={element.state} disabled={disabled} onApprove={onApprove} onRevoke={onRevoke} />
        <ApprovedBy element={element} />
      </div>
    </article>
  )
}

function ApprovedBy({ element }: { element: McpElement }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const { approved_at: at, approved_by: by } = element
  if (!at) return null
  const who = by ? ((by as Schemas['Actor']).email ?? t(`actor.${by.type}`)) : '—'
  return <p className="text-muted-foreground text-xs">{t('mcp.catalog.approvedBy', { when: fmt.dateTime(at), who })}</p>
}

function Actions({
  name,
  state,
  disabled,
  onApprove,
  onRevoke,
}: {
  name: string
  state: McpElement['state']
  disabled: boolean
  onApprove?: () => void
  onRevoke: () => void
}) {
  const { t } = useTranslation()
  const approveLabel = state === 'changed' ? t('mcp.catalog.approveChange') : t('mcp.catalog.approve')
  return (
    <div className="flex flex-wrap gap-2">
      {onApprove && (
        <Button size="sm" variant="outline" disabled={disabled} aria-label={`${approveLabel}: ${name}`} onClick={onApprove}>
          <Check aria-hidden />
          {approveLabel}
        </Button>
      )}
      {state !== 'new' && (
        <Button size="sm" variant="ghost" disabled={disabled} aria-label={`${t('mcp.catalog.revoke')}: ${name}`} onClick={onRevoke}>
          <Undo2 aria-hidden />
          {t('mcp.catalog.revoke')}
        </Button>
      )}
    </div>
  )
}

const DIFF_STYLE: Record<DiffLine['type'], string> = {
  same: '',
  added: 'bg-success-subtle text-success-subtle-foreground',
  removed: 'bg-destructive-subtle text-destructive-subtle-foreground',
}
const DIFF_SIGN: Record<DiffLine['type'], string> = { same: ' ', added: '+', removed: '−' }

/** The whole definition, or what changed since the approved one. */
function Definition({
  declared,
  approved,
  state,
  open = false,
}: {
  declared: unknown
  approved: unknown
  state: McpElement['state']
  open?: boolean
}) {
  const { t } = useTranslation()
  const changed = state === 'changed'
  const text = definitionText(declared ?? approved)
  // The name is part of the definition, so hidden characters in it are found here too.
  const hidden = hasHidden(text) || (changed && hasHidden(definitionText(approved)))
  return (
    <>
      {hidden && (
        <p className="text-warning-subtle-foreground flex items-start gap-1.5 text-xs">
          <TriangleAlert aria-hidden className="mt-0.5 size-3.5 shrink-0" />
          {t('mcp.catalog.hidden')}
        </p>
      )}
      {changed && <p className="text-muted-foreground text-xs">{t('mcp.catalog.changedHint')}</p>}
      {state === 'missing' && <p className="text-muted-foreground text-xs">{t('mcp.catalog.missingHint')}</p>}
      <details open={open || changed}>
        <summary className="text-muted-foreground hover:text-foreground cursor-pointer text-xs">
          {changed ? t('mcp.catalog.difference') : t('mcp.catalog.definition')}
        </summary>
        <pre className="bg-muted mt-2 max-h-96 overflow-auto rounded-md p-3 font-mono text-xs whitespace-pre-wrap wrap-anywhere">
          {changed
            ? lineDiff(definitionText(approved), text).map((l, i) => (
                <span key={i} className={cn('block', DIFF_STYLE[l.type])}>
                  {l.type !== 'same' && <span className="sr-only">{t(`mcp.catalog.${l.type}`)}: </span>}
                  <span aria-hidden>{DIFF_SIGN[l.type]} </span>
                  {visible(l.text)}
                </span>
              ))
            : visible(text)}
        </pre>
      </details>
    </>
  )
}

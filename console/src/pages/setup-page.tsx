import { useQueryClient } from '@tanstack/react-query'
import { Check, Info } from 'lucide-react'
import { useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useNavigate } from 'react-router'

import { ApiError, adminApi, bearer, call, type Schemas } from '@/api/client'
import { useSession } from '@/auth/session'
import { useSetupStatus } from '@/auth/setup-status'
import { Field } from '@/components/app/field'
import { FullPageState } from '@/components/app/full-page-state'
import { ProblemAlert } from '@/components/app/problem-alert'
import { PublicLayout } from '@/components/app/public-layout'
import { SecretOnce } from '@/components/app/secret-once'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { describedBy } from '@/lib/field'
import { useFormat } from '@/lib/format'
import { cn } from '@/lib/utils'

const SETUP_PREFIX = 'lgw_setup_'
type Step = 'token' | 'admin' | 'done'
const STEPS: Step[] = ['token', 'admin', 'done']

/**
 * First-run wizard (configuration.md, "Primo avvio"): one-time token from the control
 * plane logs, first administrator and organization, first personal access token.
 */
export function SetupPage() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const status = useSetupStatus()
  const { login } = useSession()
  const [step, setStep] = useState<Step>('token')
  const [setupToken, setSetupToken] = useState('')
  const [email, setEmail] = useState('')
  const [displayName, setDisplayName] = useState('')
  const [orgName, setOrgName] = useState('')
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  const [result, setResult] = useState<Schemas['SetupResult'] | null>(null)
  const finishing = useRef(false)
  const fmt = useFormat()

  if (status.isPending) return <FullPageState />
  if (status.error) return <FullPageState error={status.error} onRetry={() => void status.refetch()} />
  if (!status.data.required && !result) {
    return (
      <PublicLayout>
        <Card>
          <CardHeader>
            <CardTitle className="text-lg">{t('setup.completedTitle')}</CardTitle>
            <CardDescription>{t('setup.completedDescription')}</CardDescription>
          </CardHeader>
          <CardContent>
            <Button asChild>
              <Link to="/login">{t('setup.goToLogin')}</Link>
            </Button>
          </CardContent>
        </Card>
      </PublicLayout>
    )
  }

  const tokenError =
    setupToken && !setupToken.trim().startsWith(SETUP_PREFIX) ? t('setup.token.formatError') : undefined

  const submit = async (e: FormEvent) => {
    e.preventDefault()
    setBusy(true)
    setError(null)
    try {
      const { data } = await call(
        adminApi.POST('/setup', {
          headers: bearer(setupToken.trim()),
          body: {
            administrator: { email: email.trim(), ...(displayName.trim() && { display_name: displayName.trim() }) },
            ...(orgName.trim() && { organization_name: orgName.trim() }),
          },
        }),
      )
      setResult(data)
      setStep('done')
    } catch (err) {
      setError(err)
      if (err instanceof ApiError && err.status === 401) setStep('token')
      if (err instanceof ApiError && err.code === 'setup_completed') void status.refetch()
    } finally {
      setBusy(false)
    }
  }

  const finish = async () => {
    if (!result || finishing.current) return
    finishing.current = true
    queryClient.setQueryData(['setup'], { required: false })
    await login(result.access_token.secret, false)
    void navigate('/', { replace: true })
  }

  return (
    <PublicLayout wide>
      <Card>
        <CardHeader>
          <CardTitle className="text-lg">{t('setup.title')}</CardTitle>
          <CardDescription>{t('setup.description')}</CardDescription>
          <ol className="mt-3 flex flex-wrap gap-2" aria-label={t('setup.stepsLabel')}>
            {STEPS.map((s, i) => {
              const index = STEPS.indexOf(step)
              const state = i < index ? 'done' : i === index ? 'current' : 'todo'
              return (
                <li
                  key={s}
                  aria-current={state === 'current' ? 'step' : undefined}
                  className={cn(
                    'flex items-center gap-2 rounded-full px-3 py-1 text-xs font-medium',
                    state === 'current' && 'bg-primary text-primary-foreground',
                    state === 'done' && 'bg-success-subtle text-success-subtle-foreground',
                    state === 'todo' && 'bg-muted text-muted-foreground',
                  )}
                >
                  {state === 'done' ? <Check aria-hidden className="size-3" /> : <span aria-hidden>{i + 1}</span>}
                  {t(`setup.step.${s}`)}
                </li>
              )
            })}
          </ol>
        </CardHeader>
        <CardContent>
          {step === 'token' && (
            <form
              className="grid gap-4"
              onSubmit={(e) => {
                e.preventDefault()
                setError(null)
                setStep('admin')
              }}
            >
              <p className="text-muted-foreground text-sm">{t('setup.token.intro')}</p>
              <pre className="bg-muted overflow-x-auto rounded-md px-3 py-2 font-mono text-xs">
                {'WARN … setup_token=lgw_setup_… first-run setup pending'}
              </pre>
              <Field id="setup-token" label={t('setup.token.label')} error={tokenError} hint={t('setup.token.hint')}>
                <Input
                  {...describedBy('setup-token', tokenError)}
                  type="password"
                  autoComplete="off"
                  spellCheck={false}
                  required
                  value={setupToken}
                  onChange={(e) => setSetupToken(e.target.value)}
                  placeholder="lgw_setup_…"
                />
              </Field>
              <ProblemAlert error={error} />
              <div className="flex justify-end">
                <Button type="submit" disabled={!setupToken.trim() || Boolean(tokenError)}>
                  {t('common.next')}
                </Button>
              </div>
            </form>
          )}

          {step === 'admin' && (
            <form className="grid gap-4" onSubmit={(e) => void submit(e)}>
              <Field id="admin-email" label={t('setup.admin.email')} hint={t('setup.admin.emailHint')}>
                <Input
                  {...describedBy('admin-email')}
                  type="email"
                  autoComplete="email"
                  required
                  value={email}
                  onChange={(e) => setEmail(e.target.value)}
                />
              </Field>
              <Field id="admin-name" label={t('setup.admin.displayName')} optional={t('common.optional')}>
                <Input
                  {...describedBy('admin-name')}
                  autoComplete="name"
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                />
              </Field>
              <Field
                id="org-name"
                label={t('setup.admin.organization')}
                optional={t('common.optional')}
                hint={t('setup.admin.organizationHint')}
              >
                <Input
                  {...describedBy('org-name')}
                  value={orgName}
                  maxLength={200}
                  placeholder="default"
                  onChange={(e) => setOrgName(e.target.value)}
                />
              </Field>
              <Alert variant="info">
                <Info aria-hidden />
                <AlertDescription>{t('setup.admin.oidcLater')}</AlertDescription>
              </Alert>
              <ProblemAlert error={error} />
              <div className="flex justify-between gap-2">
                <Button type="button" variant="outline" onClick={() => setStep('token')}>
                  {t('common.back')}
                </Button>
                <Button type="submit" disabled={busy || !email.trim()}>
                  {t('setup.admin.submit')}
                </Button>
              </div>
            </form>
          )}

          {step === 'done' && result && (
            <div className="grid gap-4">
              <p className="text-sm">{t('setup.done.intro')}</p>
              <SecretOnce
                secret={result.access_token.secret}
                doneLabel={t('setup.done.enter')}
                onDone={() => void finish()}
              >
                <p className="text-muted-foreground text-xs">
                  {t('setup.done.expires', { date: fmt.date(result.access_token.expires_at) })}
                </p>
              </SecretOnce>
            </div>
          )}
        </CardContent>
      </Card>
    </PublicLayout>
  )
}

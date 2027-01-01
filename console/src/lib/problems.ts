import { useTranslation } from 'react-i18next'

import { ApiError } from '@/api/client'

/**
 * Stable `code`s of the Admin API with a message of their own in the console. Others fall
 * back to the Problem Details `detail` sent by the control plane (in English).
 */
export const KNOWN_CODES = [
  'network_error',
  'unauthorized',
  'forbidden',
  'not_found',
  'validation_failed',
  'stale_etag',
  'concurrent_change',
  'egress_denied',
  'base_url_required',
  'credential_destination_changed',
  'provider_in_use',
  'deployment_in_use',
  'in_use',
  'slug_taken',
  'already_exists',
  'domain_claimed',
  'domain_not_canonical',
  'model_name_taken',
  'unknown_strategy',
  'unknown_deployment',
  'default_project',
  'project_archived',
  'key_revoked',
  'key_not_active',
  'setup_completed',
  'csrf_header_missing',
  'no_identity_provider',
  'identity_provider_error',
  'domain_not_allowed',
  'domain_in_use',
  'last_org_admin',
  'member_managed',
  'member_deactivated',
  'directory_exists',
  'too_many_tokens',
  'currency_in_use',
  'currency_mismatch',
  'range_too_large',
  'limit_exceeds_parent',
  'policy_widens_parent',
  'parameter_locked',
  'policy_invalid',
  'guardrail_invalid',
  'last_identity_provider',
  'already_member',
  'invitation_pending',
  'mcp_server_name_taken',
  'mcp_server_limit',
  'mcp_definition_changed',
  'mcp_element_not_approvable',
  'mcp_catalog_too_large',
  'mcp_server_changed',
  'credential_header_not_allowed',
  'chat_disabled',
  'policy_name_taken',
  'currency_changed',
  'unknown_provider',
  'version_without_content',
  'nothing_to_roll_back',
  'rollback_refused',
  'internal_error',
] as const
export type KnownCode = (typeof KNOWN_CODES)[number]

function isKnown(code: string): code is KnownCode {
  return (KNOWN_CODES as readonly string[]).includes(code)
}

/** Returns a function that turns any error into a sentence for the user. */
export function useProblemMessage() {
  const { t } = useTranslation()
  return (error: unknown): string => {
    if (error instanceof ApiError) {
      if (isKnown(error.code)) return t(`problem.code.${error.code}`)
      return error.problem.detail ?? error.problem.title
    }
    return t('problem.code.internal_error')
  }
}

/** The message of a stable `code` found outside an error, such as in a rollback plan. */
export function useCodeMessage() {
  const { t } = useTranslation()
  return (code: string, detail: string): string => (isKnown(code) ? t(`problem.code.${code}`) : detail)
}

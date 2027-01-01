import { useTranslation } from 'react-i18next'

/** Resource types that appear in versions and audit events. */
export const RESOURCE_TYPES = [
  'organization',
  'project',
  'api_key',
  'provider',
  'deployment',
  'logical_model',
  'mcp_server',
  'access_policy',
  'limits',
  'logging_policy',
  'guardrails',
  'price_list',
  'identity_provider',
  'config_version',
  'membership',
  'invitation',
  'access_token',
  'node',
  'receipt_key',
  'installation',
  'user',
  'session',
  'directory',
  'directory_token',
  'directory_user',
  'directory_group',
] as const
type ResourceType = (typeof RESOURCE_TYPES)[number]

/** Human name of a resource type; unknown types are shown as they are. */
export function useResourceName() {
  const { t } = useTranslation()
  return (type: string) =>
    (RESOURCE_TYPES as readonly string[]).includes(type) ? t(`resource.${type as ResourceType}`) : type
}

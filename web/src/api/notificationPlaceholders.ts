/**
 * The placeholders a notification rule's own title and text may name (RD-1280-02), and which
 * event fills which: the service's one table (`rd_notify`), read by the rule editor for its list
 * and its preview. The placeholder and the event entry are the generated schema's (RD-1560-33);
 * the table and the rule fields are written by hand until the schema carries them, and the path
 * is cast for the same reason.
 */
import { call, type CallPath } from './call'
import type { Refine } from './pluginRepositories'
import type { components } from './schema'

type Schemas = components['schemas']

/**
 * One placeholder, written `{name}`, with the sample value the preview fills it with; `time` and
 * `date` are the service's clock, in its zone and format. A name stays a string: the editor
 * compares it with whatever a person typed between braces.
 */
type NotificationPlaceholder = Refine<Schemas['NotificationPlaceholder'], { name: string }>

/**
 * What one event fills. `in_bursts` is true for the events whose bursts are one notification
 * each, worded when the burst closes (RD-1291-01).
 */
type NotificationEventPlaceholders = Refine<Schemas['NotificationEventPlaceholders'], {
  placeholders: string[]
  examples: NotificationPlaceholder[]
}>

export interface NotificationPlaceholderTable {
  placeholders: NotificationPlaceholder[]
  events: NotificationEventPlaceholders[]
}

/** The rule fields the regenerated schema will carry; `null` or absent sends the built-in wording. */
export interface NotificationRuleWording {
  title_template?: string | null
  body_template?: string | null
}

const PATH = '/api/v1/notifications/placeholders' as CallPath

export const fetchNotificationPlaceholders = () => call<NotificationPlaceholderTable>('GET', PATH)

import type { ZodType } from "zod";
import { z } from "zod";
import { AuditEventMetadataSchema } from "./account/audit-events.js";
import { PageCollectionBindingSchema } from "./artifacts/page-collections.js";
import { PageLiveBindingSchema } from "./artifacts/page-live.js";
import { PageStateSchema } from "./artifacts/page-reader-state.js";
import { WidgetLayoutSchema } from "./artifacts/pages.js";
import { StoredEmailAttachmentsSchema } from "./bots/bot-email.js";
import {
  BotSecretAuth,
  botSecretDestinationSchema,
  CardSecretValue,
  ContactSecretValue,
  LoginSecretValue,
  OneTimeCodeTarget,
} from "./bots/bot-secrets.js";
import { BotTemplateContentSchema, BotTemplateSchema } from "./bots/bot-template.js";
import { BuiltinToolNameSchema } from "./bots/builtin-tools.js";
import { ExternalLoginReference, ProviderCatalogItem } from "./bots/external-credentials.js";
import { NavLinkSchema } from "./clients/nav-links.js";
import { ServerUpdateRunSchema } from "./clients/server-updates.js";
import { ComputerHomeInventorySchema, ComputerSaveLimitSchema } from "./computers/computer.js";
import { DeviceActionId, DeviceActions } from "./devices/device-actions.js";
import { RunStatus } from "./ids.js";
import { RakazoBotImportSchema } from "./integrations/agent-import.js";
import { ScopedBatchAction } from "./integrations/approvals.js";
import { McpServerConfigInput, McpServerSchema } from "./integrations/mcp.js";
import { OutgoingDraftValues } from "./integrations/outgoing-draft.js";
import { MeetingTurnSchema } from "./meetings/meetings.js";
import {
  ModelApiProtocolSchema,
  ModelContextLimitsSchema,
  ModelSettingsSchema,
} from "./models/model-connections.js";
import { ListedModelDetailsSchema, ModelDisplaySchema } from "./models/model-display.js";
import { ModelHeadersSchema } from "./models/model-headers.js";
import { NativeDeviceOperation, NativeDeviceResults } from "./native-device/native-device.js";

/**
 * Schemas the Rust backend checks values against that no procedure names, such as what a column
 * holds or a device answers.
 */
export const rustShapes: Record<string, ZodType> = {
  "approval/action": ScopedBatchAction,
  "approval/batch": z.array(z.union([z.string(), ScopedBatchAction])),
  "audit/value": AuditEventMetadataSchema.valueType,
  "bot/listed": BotTemplateSchema,
  "bot/template": BotTemplateContentSchema,
  "bot/template/routine": BotTemplateSchema.shape.routines.element,
  "bot/template/skill": BotTemplateSchema.shape.skills.element,
  "computer/inventory": ComputerHomeInventorySchema.nullable(),
  "computer/save-limit": ComputerSaveLimitSchema.nullable(),
  "draft/answer": z.strictObject({ outgoingDraft: OutgoingDraftValues }),
  "email/attachments": StoredEmailAttachmentsSchema,
  "import/rakazo": RakazoBotImportSchema,
  "import/record": z.object({
    mcpServers: z.array(
      z.object({
        id: z.string(),
        credentials: z.array(z.string()).optional(),
        env: z.array(z.string()).optional(),
        unverifiable: z.boolean().optional(),
      }),
    ),
  }),
  "mcp/config": McpServerConfigInput,
  "mcp/server": McpServerSchema,
  "meeting/turns": MeetingTurnSchema.array(),
  "model/cache": ModelContextLimitsSchema.shape.cacheCapabilities,
  "model/display": ModelDisplaySchema.nullable(),
  "model/listed": ListedModelDetailsSchema,
  "model/server": z.object({
    apiProtocol: ModelApiProtocolSchema.optional(),
    headers: ModelHeadersSchema.optional(),
  }),
  "logins/item": ProviderCatalogItem,
  "logins/pointer": ExternalLoginReference,
  "model/settings": ModelSettingsSchema,
  "native-device/operation": NativeDeviceOperation,
  "page/collection": PageCollectionBindingSchema,
  "page/live": PageLiveBindingSchema,
  "page/state": PageStateSchema,
  "page/widget": WidgetLayoutSchema,
  "run/status": RunStatus,
  "site/links": z.array(NavLinkSchema.strict()).max(10),
  "tool/name": BuiltinToolNameSchema,
  "updater/run": ServerUpdateRunSchema,
  "vault/auth": BotSecretAuth,
  "vault/card": CardSecretValue,
  "vault/code": OneTimeCodeTarget,
  "vault/contact": ContactSecretValue,
  "vault/destination": botSecretDestinationSchema(),
  "vault/destination/lan": botSecretDestinationSchema({ allowPrivateHttpOrigin: true }),
  "vault/login": LoginSecretValue,
  ...Object.fromEntries(
    DeviceActionId.options.flatMap((action) => [
      [`device/${action}/input`, DeviceActions[action].input],
      [`device/${action}/result`, DeviceActions[action].result],
    ]),
  ),
  ...Object.fromEntries(
    Object.entries(NativeDeviceResults).map(([action, result]) => [
      `native-device/${action}/result`,
      result,
    ]),
  ),
};

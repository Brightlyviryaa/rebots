import type { ZodType } from "zod";
import { AuditEventMetadataSchema } from "./account/audit-events.js";
import { PageCollectionBindingSchema } from "./artifacts/page-collections.js";
import { PageLiveBindingSchema } from "./artifacts/page-live.js";
import { PageStateSchema } from "./artifacts/page-reader-state.js";
import { WidgetLayoutSchema } from "./artifacts/pages.js";
import {
  BotSecretAuth,
  botSecretDestinationSchema,
  CardSecretValue,
  ContactSecretValue,
  LoginSecretValue,
  OneTimeCodeTarget,
} from "./bots/bot-secrets.js";
import { BotTemplateContentSchema } from "./bots/bot-template.js";
import { ServerUpdateRunSchema } from "./clients/server-updates.js";
import { DeviceActionId, DeviceActions } from "./devices/device-actions.js";
import { ScopedBatchAction } from "./integrations/approvals.js";

/**
 * Schemas the Rust backend checks values against that no procedure names, such as what a column
 * holds or a device answers.
 */
export const rustShapes: Record<string, ZodType> = {
  "approval/action": ScopedBatchAction,
  "audit/value": AuditEventMetadataSchema.valueType,
  "bot/template": BotTemplateContentSchema,
  "page/collection": PageCollectionBindingSchema,
  "page/live": PageLiveBindingSchema,
  "page/state": PageStateSchema,
  "page/widget": WidgetLayoutSchema,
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
};

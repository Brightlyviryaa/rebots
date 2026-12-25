import type { ZodType } from "zod";
import { AuditEventMetadataSchema } from "./account/audit-events.js";
import { DeviceActionId, DeviceActions } from "./devices/device-actions.js";
import { ScopedBatchAction } from "./integrations/approvals.js";

/**
 * Schemas the Rust backend checks values against that no procedure names, such as what a column
 * holds or a device answers.
 */
export const rustShapes: Record<string, ZodType> = {
  "approval/action": ScopedBatchAction,
  "audit/value": AuditEventMetadataSchema.valueType,
  ...Object.fromEntries(
    DeviceActionId.options.flatMap((action) => [
      [`device/${action}/input`, DeviceActions[action].input],
      [`device/${action}/result`, DeviceActions[action].result],
    ]),
  ),
};

import type { ZodType } from "zod";
import { DeviceActionId, DeviceActions } from "./devices/device-actions.js";

/**
 * Schemas the Rust backend checks values against that no procedure names, such as what a column
 * holds or a device answers.
 */
export const rustShapes: Record<string, ZodType> = Object.fromEntries(
  DeviceActionId.options.flatMap((action) => [
    [`device/${action}/input`, DeviceActions[action].input],
    [`device/${action}/result`, DeviceActions[action].result],
  ]),
);

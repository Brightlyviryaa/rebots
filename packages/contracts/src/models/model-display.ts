import * as z from "zod";
import { ThinkingLevelSchema } from "../ids.js";
import { ModelCredentialSchema, ModelSettingsSchema } from "./model-connections.js";

export const ListedModelNameSchema = z
  .string()
  .trim()
  .min(1)
  .max(256)
  .regex(/^[^\p{Cc}\p{Cf}\p{Cs}]+$/u);

/** What a server's model list says about one of its models. */
export const ListedModelDetailsSchema = ModelSettingsSchema.safeExtend({
  displayName: ListedModelNameSchema.optional(),
  thinkingLevels: z.array(ThinkingLevelSchema).optional(),
});
export type ListedModelDetails = z.infer<typeof ListedModelDetailsSchema>;

// Only allow fields the picker already returns. Never copy a credential object to JSON.
const common = ModelCredentialSchema.pick({
  hasKey: true,
  contextWindow: true,
  cacheCapabilities: true,
  maxTokens: true,
}).extend({ version: z.string(), models: z.record(z.string(), ModelSettingsSchema).optional() });

/** What is kept of a stored connection outside its sealed secret, so showing it opens nothing. */
export const ModelDisplaySchema = z.discriminatedUnion("kind", [
  common.extend({
    kind: z.literal("api_key"),
    accountId: z.string().optional(),
    gatewayId: z.string().optional(),
    projectId: z.string().optional(),
    region: z.string().optional(),
    zeroDataRetention: z.literal(true).optional(),
  }),
  common.extend({
    kind: z.literal("openai_compatible"),
    baseUrl: z.string(),
    ...ModelCredentialSchema.pick({
      apiProtocol: true,
      headerNames: true,
      reasoning: true,
      thinkingLevel: true,
      enabledModelIds: true,
      visionModelIds: true,
      maxImagesPerPrompt: true,
    }).shape,
    listedModels: z.record(z.string(), ListedModelDetailsSchema).optional(),
  }),
]);
export type ModelDisplay = z.infer<typeof ModelDisplaySchema>;

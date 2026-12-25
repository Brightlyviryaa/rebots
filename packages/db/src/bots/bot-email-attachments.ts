import { StoredEmailAttachmentsSchema } from "@rakazo/contracts";
import { readJsonColumn } from "../database/json-column.js";

/** A file an email carried: its name, and the kept artifact when the sender earned one. */
export type EmailAttachment = { name: string } & (
  | { artifactId: string; mimeType: string; size: number }
  | { artifactId?: undefined; mimeType?: undefined; size?: undefined }
);

/** A saved email's files, or none (with a warning) when the row holds something else. */
export function storedEmailAttachments(email: {
  id: string;
  attachments: unknown;
}): EmailAttachment[] {
  return readJsonColumn(
    StoredEmailAttachmentsSchema,
    email.attachments,
    { table: "bot_email_messages", column: "attachments", id: email.id },
    { fallback: [] },
  );
}

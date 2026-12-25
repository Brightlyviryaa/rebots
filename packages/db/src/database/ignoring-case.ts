import { escapeSearchWildcards } from "@rakazo/core";

/**
 * A filter for exactly this text, whatever its capitals. Prisma's insensitive `equals` alone is
 * ILIKE, where "_" and "%" match other characters: `a_b@example.com` would find `axb@example.com`.
 */
export function ignoringCase(value: string) {
  return { equals: escapeSearchWildcards(value), mode: "insensitive" as const };
}

export const message =
  'Match with `ignoringCase(value)` from `@rakazo/db`: Prisma turns an insensitive `equals` into ILIKE, where "_" and "%" match other characters, so one person\'s address can find another\'s account.';

export const include = ["{apps,packages}/**/*.ts"];

export const exclude = ["**/*.test.ts", "packages/db/src/database/ignoring-case.ts"];

export const pattern = /\bequals:[^{}]*mode:\s*"insensitive"/g;

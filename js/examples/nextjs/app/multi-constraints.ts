import {
  CredentialRequest,
  all,
  any,
  enumerate,
  type ConstraintNode,
  type CredentialType,
} from "@worldcoin/idkit";

/** Combinators exposed by the "Multiple credentials" option. */
export type MultiCombinator = "any" | "all" | "enumerate";

/**
 * Credentials that can be combined, in the default display order.
 * Requests preserve the order chosen by the user.
 */
export const MULTI_CREDENTIALS: readonly CredentialType[] = [
  "proof_of_human",
  "selfie",
  "passport",
  "mnc",
  "faux_issuer",
];

export const MULTI_COMBINATORS: readonly MultiCombinator[] = [
  "any",
  "all",
  "enumerate",
];

export const DEFAULT_MULTI_CREDENTIALS: readonly CredentialType[] = [
  "proof_of_human",
  "selfie",
];
export const DEFAULT_MULTI_COMBINATOR: MultiCombinator = "any";

export const MULTI_CREDENTIAL_TO_NAME: Record<CredentialType, string> = {
  proof_of_human: "PoH",
  selfie: "Selfie",
  passport: "Passport",
  mnc: "MNC",
  faux_issuer: "Faux",
};

export const MULTI_COMBINATOR_TO_NAME: Record<MultiCombinator, string> = {
  any: "Any (OR)",
  all: "All (AND)",
  enumerate: "Enumerate",
};

export type MultiCredentialOptions = {
  signal?: string;
  genesis_issued_at_min?: number;
};

/** Keeps only known credentials, deduplicated, preserving selection order. */
export function normalizeMultiCredentials(
  value: unknown,
  fallback: readonly CredentialType[],
): CredentialType[] {
  if (!Array.isArray(value)) {
    return [...fallback];
  }

  return [...new Set(value)].filter(
    (credential): credential is CredentialType =>
      MULTI_CREDENTIALS.includes(credential as CredentialType),
  );
}

/**
 * Builds the constraint tree exactly as the widget sends it, using IDKit's own
 * `any()` / `all()` / `enumerate()` helpers around `CredentialRequest(...)`.
 *
 * An empty selection is passed through so the IDKit core rejects it
 * ("... constraint must have at least one child"); callers should gate on it.
 */
export function buildMultiConstraints(
  combinator: MultiCombinator,
  credentials: readonly CredentialType[],
  options: MultiCredentialOptions = {},
): ConstraintNode {
  const nodes = normalizeMultiCredentials(credentials, []).map((credential) =>
    CredentialRequest(credential, options),
  );

  switch (combinator) {
    case "any":
      return any(...nodes);
    case "all":
      return all(...nodes);
    case "enumerate":
      return enumerate(...nodes);
    default: {
      const exhaustive: never = combinator;
      throw new Error(`Unsupported combinator: ${String(exhaustive)}`);
    }
  }
}

/** Human-readable label, e.g. "PoH OR Passport" or "Enumerate(PoH, MNC)". */
export function describeMultiConstraints(
  combinator: MultiCombinator,
  credentials: readonly CredentialType[],
): string {
  const names = normalizeMultiCredentials(credentials, []).map(
    (credential) => MULTI_CREDENTIAL_TO_NAME[credential],
  );

  if (names.length === 0) {
    return "no credentials";
  }

  switch (combinator) {
    case "any":
      return names.join(" OR ");
    case "all":
      return names.join(" AND ");
    case "enumerate":
      return `Enumerate(${names.join(", ")})`;
    default: {
      const exhaustive: never = combinator;
      throw new Error(`Unsupported combinator: ${String(exhaustive)}`);
    }
  }
}

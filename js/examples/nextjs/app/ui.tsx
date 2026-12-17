"use client";

import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type ReactElement,
} from "react";
import countries from "i18n-iso-countries";
import enLocale from "i18n-iso-countries/langs/en.json";
import {
  CredentialRequest,
  any,
  documentLegacy,
  deviceLegacy,
  identityCheck,
  selfieCheck,
  selfieCheckLegacy,
  IDKitInviteCodeRequestWidget,
  IDKitRequestWidget,
  IDKitSessionWidget,
  orbLegacy,
  passport as passportPreset,
  mnc as mncPreset,
  proofOfHuman,
  secureDocumentLegacy,
  setDebug,
  type ConstraintNode,
  type CredentialType,
  type DocumentType,
  type IDKitDebugReport,
  type IdentityAttribute,
  type IDKitResult,
  type IDKitResultSession,
  type Preset,
  type RpContext,
} from "@worldcoin/idkit";
import {
  DEFAULT_MULTI_COMBINATOR,
  DEFAULT_MULTI_CREDENTIALS,
  MULTI_COMBINATORS,
  MULTI_COMBINATOR_TO_NAME,
  MULTI_CREDENTIALS,
  MULTI_CREDENTIAL_TO_NAME,
  buildMultiConstraints,
  describeMultiConstraints,
  normalizeMultiCredentials,
  type MultiCombinator,
} from "./multi-constraints";
import {
  CONNECT_BASE_URL_MAX_LENGTH,
  CONNECT_BASE_URL_PRESETS,
  parseConnectBaseUrl,
} from "./connect-base-url";

setDebug(true);
countries.registerLocale(enLocale);

const APP_ID = process.env.NEXT_PUBLIC_APP_ID as `app_${string}` | undefined;
const RP_ID = process.env.NEXT_PUBLIC_RP_ID;
const STAGING_DEVPORTAL_BASE_URL = "https://staging-developer.worldcoin.org";
const CONNECT_URL_OVERRIDE_TOOLTIP =
  "Base URL of the connector link and QR code, passed to IDKit as override_connect_base_url. " +
  "Leave empty to use the default for the selected environment. " +
  "Must be an https:// URL (http:// only for localhost or 127.0.0.1) without a query string.";
const DEVPORTAL_URL_OVERRIDE_TOOLTIP =
  "Enable this to send proof verification requests to the staging Developer Portal instead of production.";
const UNATTESTED_SELFIE_TOOLTIP =
  "Enable this to accept Selfie Check proofs without a World App integrity bundle, " +
  "for example from the web authenticator. The Developer Portal then does not attest the sybil_score.";
const GENESIS_ISSUED_AT_MIN_TOOLTIP =
  "Minimum genesis_issued_at timestamp that the used Credential must meet. " +
  "If present, the proof will include a constraint that the credential's genesis issued at timestamp " +
  "is greater than or equal to this value. Useful for migration from previous protocol versions.";
const RETURN_TO_TOOLTIP =
  "Enable this to append a return_to callback to the connector URL. The default value just reopens Chrome, and you can override it before starting a verification.";
const MULTI_COMBINATOR_TOOLTIP =
  "any: World App satisfies the request with the first selected credential the account holds (selection order is priority). " +
  "all: every selected credential is required. " +
  "enumerate: every selected credential the account holds is included; at least one is required.";

type PresetKind = "orb" | "secure_document" | "document" | "device" | "selfie";

type FlowMode = "request" | "create_session" | "session";

type V4CredentialType =
  | "proof_of_human"
  | "proof_of_human_or_selfie"
  | "selfie"
  | "passport"
  | "mnc"
  | "multi"
  | "identity_check";
type SessionCredentialType = Exclude<V4CredentialType, "identity_check">;

type ShareStatus = "copied" | "copy-fallback" | "copy-failed" | "invalid";

type IdentityAttributesConfig = {
  document_type: { enabled: boolean; value: DocumentType };
  document_number: { enabled: boolean; value: string };
  issuing_country: { enabled: boolean; value: string };
  full_name: { enabled: boolean; value: string };
  minimum_age: { enabled: boolean; value: string };
  nationality: { enabled: boolean; value: string };
};

const DEFAULT_IDENTITY_ATTRIBUTES: IdentityAttributesConfig = {
  document_type: { enabled: true, value: "passport" },
  document_number: { enabled: false, value: "" },
  issuing_country: { enabled: false, value: "" },
  full_name: { enabled: false, value: "" },
  minimum_age: { enabled: false, value: "" },
  nationality: { enabled: false, value: "" },
};

type SharedDemoState = {
  acceptUnattestedSelfie: boolean;
  action: string;
  connectBaseUrl: string;
  createSession: boolean;
  environment: "production" | "staging" | "sandbox";
  flowMode: FlowMode;
  genesisDate: string;
  genesisEnabled: boolean;
  identityAttributes: IdentityAttributesConfig;
  multiCombinator: MultiCombinator;
  multiCredentials: CredentialType[];
  presetKind: PresetKind;
  requireUserPresence: boolean;
  returnTo: string;
  sessionId: string;
  useInviteCode: boolean;
  useReturnTo: boolean;
  useStagingDevPortalUrl: boolean;
  v4CredentialType: V4CredentialType;
  worldIdVersion: "3.0" | "4.0";
};

const SESSION_ID_PATTERN = /^session_[0-9a-fA-F]{128}$/;

const SHARED_CONFIG_VERSION = 1;
const SHARED_CONFIG_PAGE = "demo";

const FLOW_MODES: readonly FlowMode[] = [
  "request",
  "create_session",
  "session",
];
const ENVIRONMENTS = ["production", "staging", "sandbox"] as const;
const WORLD_ID_VERSIONS = ["3.0", "4.0"] as const;
const V4_CREDENTIAL_TYPES: readonly V4CredentialType[] = [
  "proof_of_human",
  "proof_of_human_or_selfie",
  "selfie",
  "passport",
  "mnc",
  "multi",
  "identity_check",
];
const SESSION_CREDENTIAL_TYPES: readonly SessionCredentialType[] = [
  "proof_of_human",
  "proof_of_human_or_selfie",
  "selfie",
  "passport",
  "mnc",
  "multi",
];
const PRESET_KINDS: readonly PresetKind[] = [
  "orb",
  "secure_document",
  "document",
  "device",
  "selfie",
];
const DOCUMENT_TYPES: readonly DocumentType[] = ["passport", "eid", "mnc"];

const FLOW_MODE_TO_NAME: Record<FlowMode, string> = {
  request: "Request",
  create_session: "Create Session",
  session: "Session",
};

const V4_CREDENTIAL_TO_NAME: Record<V4CredentialType, string> = {
  proof_of_human: "Proof of Human",
  proof_of_human_or_selfie: "PoH or Selfie",
  selfie: "Selfie",
  passport: "Passport",
  mnc: "My Number Card",
  multi: "Multiple credentials",
  identity_check: "Identity Check",
};

const PRESET_KIND_TO_NAME: Record<PresetKind, string> = {
  orb: "Proof Of Human (Orb)",
  secure_document: "Secure Document",
  document: "Document",
  device: "Device",
  selfie: "Selfie Check",
};

function cloneIdentityAttributes(
  config: IdentityAttributesConfig,
): IdentityAttributesConfig {
  return {
    document_type: { ...config.document_type },
    document_number: { ...config.document_number },
    issuing_country: { ...config.issuing_country },
    full_name: { ...config.full_name },
    minimum_age: { ...config.minimum_age },
    nationality: { ...config.nationality },
  };
}

function createDefaultSharedDemoState(): SharedDemoState {
  return {
    acceptUnattestedSelfie: false,
    action: "test-action",
    connectBaseUrl: "",
    createSession: false,
    environment: "production",
    flowMode: "request",
    genesisDate: "",
    genesisEnabled: false,
    identityAttributes: cloneIdentityAttributes(DEFAULT_IDENTITY_ATTRIBUTES),
    multiCombinator: DEFAULT_MULTI_COMBINATOR,
    multiCredentials: [...DEFAULT_MULTI_CREDENTIALS],
    presetKind: "orb",
    requireUserPresence: false,
    returnTo: "",
    sessionId: "",
    useInviteCode: false,
    useReturnTo: false,
    useStagingDevPortalUrl: false,
    v4CredentialType: "proof_of_human",
    worldIdVersion: "4.0",
  };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function coerceBoolean(value: unknown, fallback: boolean): boolean {
  return typeof value === "boolean" ? value : fallback;
}

function coerceString(
  value: unknown,
  fallback: string,
  maxLength: number,
): string {
  return typeof value === "string" ? value.slice(0, maxLength) : fallback;
}

function pickChoice<T extends string>(
  value: unknown,
  choices: readonly T[],
  fallback: T,
): T {
  return typeof value === "string" &&
    (choices as readonly string[]).includes(value)
    ? (value as T)
    : fallback;
}

function coerceAttributeConfig(
  value: unknown,
  fallback: { enabled: boolean; value: string },
  maxLength: number,
): { enabled: boolean; value: string } {
  if (!isRecord(value)) {
    return { ...fallback };
  }

  return {
    enabled: coerceBoolean(value.enabled, fallback.enabled),
    value: coerceString(value.value, fallback.value, maxLength),
  };
}

function normalizeIdentityAttributes(value: unknown): IdentityAttributesConfig {
  const fallback = cloneIdentityAttributes(DEFAULT_IDENTITY_ATTRIBUTES);

  if (!isRecord(value)) {
    return fallback;
  }

  const documentType = isRecord(value.document_type)
    ? {
        enabled: coerceBoolean(
          value.document_type.enabled,
          fallback.document_type.enabled,
        ),
        value: pickChoice(
          value.document_type.value,
          DOCUMENT_TYPES,
          fallback.document_type.value,
        ),
      }
    : fallback.document_type;

  const issuingCountry = coerceAttributeConfig(
    value.issuing_country,
    fallback.issuing_country,
    3,
  );
  const nationality = coerceAttributeConfig(
    value.nationality,
    fallback.nationality,
    3,
  );

  return {
    document_type: documentType,
    document_number: coerceAttributeConfig(
      value.document_number,
      fallback.document_number,
      120,
    ),
    issuing_country: {
      ...issuingCountry,
      value: normalizeAlpha3(issuingCountry.value),
    },
    full_name: coerceAttributeConfig(value.full_name, fallback.full_name, 120),
    minimum_age: coerceAttributeConfig(
      value.minimum_age,
      fallback.minimum_age,
      3,
    ),
    nationality: {
      ...nationality,
      value: normalizeAlpha3(nationality.value),
    },
  };
}

function normalizeSharedDemoState(value: unknown): SharedDemoState | null {
  if (!isRecord(value)) {
    return null;
  }

  const fallback = createDefaultSharedDemoState();
  const environment = pickChoice(
    value.environment,
    ENVIRONMENTS,
    fallback.environment,
  );
  const flowMode = pickChoice(value.flowMode, FLOW_MODES, fallback.flowMode);
  const worldIdVersion = pickChoice(
    value.worldIdVersion,
    WORLD_ID_VERSIONS,
    fallback.worldIdVersion,
  );
  const v4CredentialType = pickChoice(
    value.v4CredentialType,
    V4_CREDENTIAL_TYPES,
    fallback.v4CredentialType,
  );

  const state: SharedDemoState = {
    acceptUnattestedSelfie: coerceBoolean(
      value.acceptUnattestedSelfie,
      fallback.acceptUnattestedSelfie,
    ),
    action: coerceString(value.action, fallback.action, 200),
    // An invalid value is kept so the page shows the validation error
    // instead of silently falling back to the environment default. One
    // character over the limit is enough to keep an over-long value invalid.
    connectBaseUrl: coerceString(
      value.connectBaseUrl,
      fallback.connectBaseUrl,
      CONNECT_BASE_URL_MAX_LENGTH + 1,
    ),
    createSession: coerceBoolean(value.createSession, fallback.createSession),
    environment,
    flowMode,
    genesisDate: coerceString(value.genesisDate, fallback.genesisDate, 100),
    genesisEnabled: coerceBoolean(
      value.genesisEnabled,
      fallback.genesisEnabled,
    ),
    identityAttributes: normalizeIdentityAttributes(value.identityAttributes),
    multiCombinator: pickChoice(
      value.multiCombinator,
      MULTI_COMBINATORS,
      fallback.multiCombinator,
    ),
    multiCredentials: normalizeMultiCredentials(
      value.multiCredentials,
      fallback.multiCredentials,
    ),
    presetKind: pickChoice(value.presetKind, PRESET_KINDS, fallback.presetKind),
    requireUserPresence: coerceBoolean(
      value.requireUserPresence,
      fallback.requireUserPresence,
    ),
    returnTo: coerceString(value.returnTo, fallback.returnTo, 500),
    sessionId: coerceString(value.sessionId, fallback.sessionId, 160),
    useInviteCode: coerceBoolean(value.useInviteCode, fallback.useInviteCode),
    useReturnTo: coerceBoolean(value.useReturnTo, fallback.useReturnTo),
    useStagingDevPortalUrl: coerceBoolean(
      value.useStagingDevPortalUrl,
      fallback.useStagingDevPortalUrl,
    ),
    v4CredentialType,
    worldIdVersion,
  };

  if (state.environment !== "staging") {
    state.useStagingDevPortalUrl = false;
  }

  if (state.flowMode !== "request") {
    state.worldIdVersion = "4.0";
    state.useInviteCode = false;
    if (
      !(SESSION_CREDENTIAL_TYPES as readonly string[]).includes(
        state.v4CredentialType,
      )
    ) {
      state.v4CredentialType = "proof_of_human";
    }
  }

  if (state.flowMode !== "session") {
    state.sessionId = "";
  }

  if (state.worldIdVersion !== "4.0") {
    state.genesisEnabled = false;
    state.genesisDate = "";
    state.identityAttributes = cloneIdentityAttributes(
      DEFAULT_IDENTITY_ATTRIBUTES,
    );
  }

  if (state.v4CredentialType !== "mnc" && state.v4CredentialType !== "multi") {
    state.genesisEnabled = false;
    state.genesisDate = "";
  }

  if (state.v4CredentialType !== "multi") {
    state.multiCombinator = fallback.multiCombinator;
    state.multiCredentials = [...fallback.multiCredentials];
  }

  if (
    state.worldIdVersion !== "4.0" ||
    state.flowMode !== "request" ||
    state.v4CredentialType !== "identity_check"
  ) {
    state.identityAttributes = cloneIdentityAttributes(
      DEFAULT_IDENTITY_ATTRIBUTES,
    );
  }

  return state;
}

function encodeBase64Url(value: string): string {
  const bytes = new TextEncoder().encode(value);
  let binary = "";

  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }

  return btoa(binary)
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replace(/=+$/, "");
}

function decodeBase64Url(value: string): string {
  const base64 = value.replaceAll("-", "+").replaceAll("_", "/");
  const padded = base64.padEnd(
    base64.length + ((4 - (base64.length % 4)) % 4),
    "=",
  );
  const binary = atob(padded);
  const bytes = Uint8Array.from(binary, (char) => char.charCodeAt(0));

  return new TextDecoder().decode(bytes);
}

function encodeSharedConfig(state: SharedDemoState): string {
  return encodeBase64Url(
    JSON.stringify({
      v: SHARED_CONFIG_VERSION,
      page: SHARED_CONFIG_PAGE,
      state,
    }),
  );
}

function decodeSharedConfig(token: string): SharedDemoState | null {
  try {
    const envelope = JSON.parse(decodeBase64Url(token));

    if (
      !isRecord(envelope) ||
      envelope.v !== SHARED_CONFIG_VERSION ||
      envelope.page !== SHARED_CONFIG_PAGE
    ) {
      return null;
    }

    return normalizeSharedDemoState(envelope.state);
  } catch {
    return null;
  }
}

function createSharedConfigUrl(state: SharedDemoState): string {
  const url = new URL(window.location.href);

  url.hash = "";
  url.search = "";
  url.searchParams.set("config", encodeSharedConfig(state));

  return url.toString();
}

async function copyText(
  text: string,
): Promise<"clipboard" | "fallback" | null> {
  try {
    if (navigator.clipboard) {
      await navigator.clipboard.writeText(text);
      return "clipboard";
    }
  } catch {
    // Fall through to textarea copy fallback below.
  }

  const textarea = document.createElement("textarea");
  textarea.value = text;
  textarea.setAttribute("readonly", "");
  textarea.style.position = "fixed";
  textarea.style.left = "-9999px";
  textarea.style.top = "0";
  document.body.appendChild(textarea);
  textarea.focus();
  textarea.select();
  textarea.setSelectionRange(0, textarea.value.length);

  try {
    return document.execCommand("copy") ? "fallback" : null;
  } catch {
    return null;
  } finally {
    document.body.removeChild(textarea);
  }
}

function getShareStatusText(status: ShareStatus): string {
  switch (status) {
    case "copied":
      return "Copied config link.";
    case "copy-fallback":
      return "Copied config link.";
    case "copy-failed":
      return "Copy failed. Select and copy the link below.";
    case "invalid":
      return "Invalid shared config.";
    default: {
      const exhaustive: never = status;
      return exhaustive;
    }
  }
}

function isValidAlpha3(code: string): boolean {
  return code.length === 3 && countries.isValid(code.toUpperCase());
}

function normalizeAlpha3(value: string): string {
  return value.trim().toUpperCase();
}

function buildIdentityAttributes(
  config: IdentityAttributesConfig,
): IdentityAttribute[] {
  const attributes: IdentityAttribute[] = [];

  if (config.document_type.enabled) {
    attributes.push({
      type: "document_type",
      value: config.document_type.value,
    });
  }

  const documentNumber = config.document_number.value.trim();
  if (config.document_number.enabled && documentNumber.length > 0) {
    attributes.push({ type: "document_number", value: documentNumber });
  }

  const issuingCountry = normalizeAlpha3(config.issuing_country.value);
  if (config.issuing_country.enabled && issuingCountry.length > 0) {
    attributes.push({ type: "issuing_country", value: issuingCountry });
  }

  const fullName = config.full_name.value.trim();
  if (config.full_name.enabled && fullName.length > 0) {
    attributes.push({ type: "full_name", value: fullName });
  }

  const minimumAge = Number(config.minimum_age.value);
  if (
    config.minimum_age.enabled &&
    Number.isInteger(minimumAge) &&
    minimumAge > 0
  ) {
    attributes.push({ type: "minimum_age", value: minimumAge });
  }

  const nationality = normalizeAlpha3(config.nationality.value);
  if (config.nationality.enabled && nationality.length > 0) {
    attributes.push({ type: "nationality", value: nationality });
  }

  return attributes;
}

function createChromeAppDeeplink(url: string): string {
  const parsed = new URL(url);
  return parsed.protocol === "https:" ? "googlechromes://" : "googlechrome://";
}

function createPreset(kind: PresetKind, signal: string) {
  switch (kind) {
    case "orb":
      return orbLegacy({ signal });
    case "secure_document":
      return secureDocumentLegacy({ signal });
    case "document":
      return documentLegacy({ signal });
    case "device":
      return deviceLegacy({ signal });
    case "selfie":
      return selfieCheckLegacy({ signal });
    default: {
      const exhaustive: never = kind;
      throw new Error(`Unsupported preset: ${String(exhaustive)}`);
    }
  }
}

function corruptSignature(signature: string): string {
  if (!signature.startsWith("0x") || signature.length < 4) {
    return signature;
  }

  const flippedNibble = signature[2] === "0" ? "1" : "0";
  return `0x${flippedNibble}${signature.slice(3)}`;
}

async function fetchRpContext(
  signatureType: FlowMode,
  action?: string,
  corruptRpSignature = false,
): Promise<RpContext> {
  const body: { signature_type: FlowMode; action?: string } = {
    signature_type: signatureType,
  };

  if (signatureType === "request" && action) {
    body.action = action;
  }

  const response = await fetch("/api/rp-signature", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });

  if (!response.ok) {
    const payload = await response.json();
    throw new Error(payload.error ?? "Failed to fetch RP signature");
  }

  const data = (await response.json()) as {
    sig: string;
    nonce: string;
    created_at: number;
    expires_at: number;
  };

  if (!RP_ID) {
    throw new Error("Missing NEXT_PUBLIC_RP_ID");
  }

  return {
    rp_id: RP_ID,
    nonce: data.nonce,
    created_at: data.created_at,
    expires_at: data.expires_at,
    signature: corruptRpSignature ? corruptSignature(data.sig) : data.sig,
  };
}

/** Shows a ProveKit proof as its size instead of ~385 KB of base64. */
function jsonWithoutProvekitProofs(value: unknown): string {
  return JSON.stringify(
    value,
    (key, field) =>
      key === "provekit_proof" && typeof field === "string"
        ? `<${field.length.toLocaleString()} characters>`
        : field,
    2,
  );
}

function ProvekitStatus({
  result,
  verifyResult,
}: {
  result: IDKitResult;
  verifyResult: unknown;
}) {
  if (result.protocol_version !== "3.0") {
    return null;
  }
  const portalResults = (
    verifyResult as {
      results?: { identifier: string; success: boolean; code?: string }[];
    } | null
  )?.results;

  return (
    <ul style={{ margin: "8px 0", paddingLeft: 20 }}>
      {result.responses.map((item, index) => {
        if (item.provekit_proof === undefined) {
          return (
            <li key={index}>{item.identifier}: no ProveKit proof received</li>
          );
        }
        const kilobytes = Math.round(item.provekit_proof.length / 1024);
        const portalResult = portalResults?.find(
          (entry) => entry.identifier === item.identifier,
        );
        // The Developer Portal only accepts an item that carries a ProveKit
        // proof if both it and the Groth16 proof verify.
        const verification =
          portalResult === undefined
            ? "not verified yet"
            : portalResult.success
              ? "✓ verified together with the Groth16 proof"
              : `✗ rejected (${portalResult.code ?? "unknown error"})`;
        return (
          <li key={index}>
            {item.identifier}: ProveKit proof received ({kilobytes} KB),{" "}
            {verification}
          </li>
        );
      })}
    </ul>
  );
}

/** Verifies through the Developer Portal; `onResponse` also gets the body of a rejection. */
async function verifyProof(
  payload: IDKitResult,
  devPortalBaseUrl: string | undefined,
  acceptUnattestedSelfie: boolean,
  onResponse: (body: unknown) => void,
): Promise<void> {
  if (!RP_ID) {
    throw new Error("Missing NEXT_PUBLIC_RP_ID");
  }

  const response = await fetch("/api/verify-proof", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      rp_id: RP_ID,
      devPortalPayload: payload,
      devPortalBaseUrl,
      selfieIntegrity: acceptUnattestedSelfie ? "optional" : "required",
    }),
  });

  const json = await response.json();
  console.log("Verify proof response:", {
    ok: response.ok,
    status: response.status,
    statusText: response.statusText,
    payload: json,
  });

  onResponse(json);
  if (!response.ok) {
    throw new Error(json.error ?? "Verification failed");
  }
}

export function DemoClient(): ReactElement {
  const [isLightTheme, setIsLightTheme] = useState(false);
  const [widgetOpen, setWidgetOpen] = useState(false);
  const [widgetRpContext, setWidgetRpContext] = useState<RpContext | null>(
    null,
  );
  const [widgetError, setWidgetError] = useState<string | null>(null);
  const [widgetDebugReport, setWidgetDebugReport] =
    useState<IDKitDebugReport | null>(null);
  const [debugReportCopied, setDebugReportCopied] = useState(false);
  const [widgetVerifyResult, setWidgetVerifyResult] = useState<unknown>(null);
  const [widgetIdkitResult, setWidgetIdkitResult] =
    useState<IDKitResult | null>(null);
  const [widgetSignal, setWidgetSignal] = useState("demo-signal-initial");
  const [action, setAction] = useState("test-action");
  const [environment, setEnvironment] = useState<
    "production" | "staging" | "sandbox"
  >("production");
  const [connectBaseUrl, setConnectBaseUrl] = useState("");
  const [isConnectUrlTooltipOpen, setIsConnectUrlTooltipOpen] = useState(false);
  const [useStagingDevPortalUrl, setUseStagingDevPortalUrl] = useState(false);
  const [acceptUnattestedSelfie, setAcceptUnattestedSelfie] = useState(false);
  const [isUnattestedSelfieTooltipOpen, setIsUnattestedSelfieTooltipOpen] =
    useState(false);
  const [isDevPortalUrlTooltipOpen, setIsDevPortalUrlTooltipOpen] =
    useState(false);
  const [worldIdVersion, setWorldIdVersion] = useState<"3.0" | "4.0">("4.0");
  const [v4CredentialType, setV4CredentialType] =
    useState<V4CredentialType>("proof_of_human");
  const [identityAttributes, setIdentityAttributes] =
    useState<IdentityAttributesConfig>(DEFAULT_IDENTITY_ATTRIBUTES);
  const [presetKind, setPresetKind] = useState<PresetKind>("orb");
  const [multiCombinator, setMultiCombinator] = useState<MultiCombinator>(
    DEFAULT_MULTI_COMBINATOR,
  );
  const [multiCredentials, setMultiCredentials] = useState<CredentialType[]>(
    () => [...DEFAULT_MULTI_CREDENTIALS],
  );
  const [isMultiCombinatorTooltipOpen, setIsMultiCombinatorTooltipOpen] =
    useState(false);
  const [genesisEnabled, setGenesisEnabled] = useState(false);
  const [genesisDate, setGenesisDate] = useState("");
  const [isGenesisTooltipOpen, setIsGenesisTooltipOpen] = useState(false);
  const [sessionId, setSessionId] = useState("");
  const [createSession, setCreateSession] = useState(false);
  const [widgetSessionResult, setWidgetSessionResult] =
    useState<IDKitResultSession | null>(null);
  const [useReturnTo, setUseReturnTo] = useState(false);
  const [returnTo, setReturnTo] = useState("");
  const [isReturnToTooltipOpen, setIsReturnToTooltipOpen] = useState(false);
  const [requireUserPresence, setRequireUserPresence] = useState(false);
  const [forceInvalidRpSignature, setForceInvalidRpSignature] = useState(false);
  const [useInviteCode, setUseInviteCode] = useState(false);
  const [flowMode, setFlowMode] = useState<FlowMode>("request");
  const [wasIdentityCheck, setWasIdentityCheck] = useState(false);
  const [isConfigExpanded, setIsConfigExpanded] = useState(true);
  const [shareStatus, setShareStatus] = useState<ShareStatus | null>(null);
  const [manualShareUrl, setManualShareUrl] = useState<string | null>(null);
  const isV4PresetCredential =
    v4CredentialType !== "mnc" &&
    v4CredentialType !== "multi" &&
    v4CredentialType !== "identity_check";
  const isSessionFlow = flowMode !== "request";
  const isCreateSessionFlow = flowMode === "create_session";
  const isProveSessionFlow = flowMode === "session";
  const shouldCreateSession =
    !isSessionFlow && worldIdVersion === "4.0" && createSession;
  const sessionCredentialType: SessionCredentialType =
    v4CredentialType === "identity_check" ? "proof_of_human" : v4CredentialType;

  const genesisIssuedAtMin =
    genesisEnabled && genesisDate
      ? Math.floor(new Date(genesisDate).getTime() / 1000)
      : undefined;

  const identityAttributesPayload = useMemo(
    () => buildIdentityAttributes(identityAttributes),
    [identityAttributes],
  );

  const isIdentityCheck =
    !isSessionFlow &&
    worldIdVersion === "4.0" &&
    v4CredentialType === "identity_check";
  const isMultiCredential =
    worldIdVersion === "4.0" && v4CredentialType === "multi";
  const hasMultiCredentialSelection = multiCredentials.length > 0;
  const canStartWidgetFlow =
    (!isIdentityCheck || identityAttributesPayload.length > 0) &&
    (!isMultiCredential || hasMultiCredentialSelection);
  const isMncGenesisConstraintsRequest =
    !isSessionFlow &&
    worldIdVersion === "4.0" &&
    genesisIssuedAtMin != null &&
    (v4CredentialType === "mnc" ||
      (v4CredentialType === "multi" && multiCredentials.includes("mnc")));
  // MNC + genesis (alone or inside a multi-credential request) uses constraints().
  // Keep this branch v4-only to avoid a legacy fallback being interpreted as
  // device-level when the request is document-scoped.
  const shouldAllowLegacyProofs =
    !isMncGenesisConstraintsRequest && !shouldCreateSession;

  const requestConstraintsOrPreset:
    | { constraints: ConstraintNode }
    | { preset: Preset } = useMemo(() => {
    if (worldIdVersion !== "4.0") {
      return { preset: createPreset(presetKind, widgetSignal) };
    }
    if (v4CredentialType === "proof_of_human") {
      return { preset: proofOfHuman({ signal: widgetSignal }) };
    }
    if (v4CredentialType === "proof_of_human_or_selfie") {
      return {
        constraints: any(
          CredentialRequest("proof_of_human", {
            signal: widgetSignal,
            genesis_issued_at_min: genesisIssuedAtMin,
          }),
          CredentialRequest("selfie", {
            signal: widgetSignal,
            genesis_issued_at_min: genesisIssuedAtMin,
          }),
        ),
      };
    }
    if (v4CredentialType === "passport") {
      return { preset: passportPreset({ signal: widgetSignal }) };
    }
    if (v4CredentialType === "mnc") {
      if (genesisIssuedAtMin == null) {
        return { preset: mncPreset({ signal: widgetSignal }) };
      }
      return {
        constraints: CredentialRequest("mnc", {
          signal: widgetSignal,
          genesis_issued_at_min: genesisIssuedAtMin,
        }),
      };
    }
    if (v4CredentialType === "multi") {
      return {
        constraints: buildMultiConstraints(multiCombinator, multiCredentials, {
          signal: widgetSignal,
          genesis_issued_at_min: genesisIssuedAtMin,
        }),
      };
    }
    if (v4CredentialType === "identity_check") {
      return {
        preset: identityCheck({
          attributes: identityAttributesPayload,
        }),
      };
    }
    return { preset: selfieCheck({ signal: widgetSignal }) };
  }, [
    worldIdVersion,
    presetKind,
    v4CredentialType,
    genesisIssuedAtMin,
    identityAttributesPayload,
    multiCombinator,
    multiCredentials,
    widgetSignal,
  ]);

  const sessionConstraints = useMemo(() => {
    if (sessionCredentialType === "multi") {
      return buildMultiConstraints(multiCombinator, multiCredentials, {
        genesis_issued_at_min: genesisIssuedAtMin,
      });
    }
    if (sessionCredentialType === "proof_of_human_or_selfie") {
      return any(
        CredentialRequest("proof_of_human", {
          genesis_issued_at_min: genesisIssuedAtMin,
        }),
        CredentialRequest("selfie", {
          genesis_issued_at_min: genesisIssuedAtMin,
        }),
      );
    }

    return CredentialRequest(sessionCredentialType, {
      genesis_issued_at_min: genesisIssuedAtMin,
    });
  }, [
    sessionCredentialType,
    genesisIssuedAtMin,
    multiCombinator,
    multiCredentials,
  ]);

  // The exact tree handed to the widget, so testers can eyeball it before starting.
  const multiConstraintsPreview = useMemo(() => {
    if (!isMultiCredential || !hasMultiCredentialSelection) {
      return null;
    }
    const node = isSessionFlow
      ? sessionConstraints
      : "constraints" in requestConstraintsOrPreset
        ? requestConstraintsOrPreset.constraints
        : null;
    return node ? JSON.stringify(node, null, 2) : null;
  }, [
    hasMultiCredentialSelection,
    isMultiCredential,
    isSessionFlow,
    requestConstraintsOrPreset,
    sessionConstraints,
  ]);
  const v4CredentialLabel =
    v4CredentialType === "multi"
      ? describeMultiConstraints(multiCombinator, multiCredentials)
      : V4_CREDENTIAL_TO_NAME[v4CredentialType];
  const sessionCredentialLabel =
    sessionCredentialType === "multi"
      ? describeMultiConstraints(multiCombinator, multiCredentials)
      : V4_CREDENTIAL_TO_NAME[sessionCredentialType];

  const connectBaseUrlResult = useMemo(
    () => parseConnectBaseUrl(connectBaseUrl),
    [connectBaseUrl],
  );
  const overrideConnectBaseUrl = connectBaseUrlResult.ok
    ? connectBaseUrlResult.url
    : undefined;
  const connectBaseUrlError = connectBaseUrlResult.ok
    ? null
    : connectBaseUrlResult.error;
  const overrideDevPortalBaseUrl =
    (environment === "staging" || environment === "sandbox") &&
    useStagingDevPortalUrl
      ? STAGING_DEVPORTAL_BASE_URL
      : undefined;
  const effectiveReturnTo = useReturnTo
    ? returnTo.trim() || undefined
    : undefined;
  const widgetDebugReportJson = widgetDebugReport
    ? JSON.stringify(widgetDebugReport, null, 2)
    : null;

  const createSharedState = useCallback(
    (): SharedDemoState => ({
      acceptUnattestedSelfie,
      action,
      connectBaseUrl,
      createSession: shouldCreateSession,
      environment,
      flowMode,
      genesisDate,
      genesisEnabled,
      identityAttributes: cloneIdentityAttributes(identityAttributes),
      multiCombinator,
      multiCredentials: [...multiCredentials],
      presetKind,
      requireUserPresence,
      returnTo,
      sessionId,
      useInviteCode,
      useReturnTo,
      useStagingDevPortalUrl,
      v4CredentialType,
      worldIdVersion,
    }),
    [
      acceptUnattestedSelfie,
      action,
      connectBaseUrl,
      environment,
      flowMode,
      genesisDate,
      genesisEnabled,
      identityAttributes,
      multiCombinator,
      multiCredentials,
      presetKind,
      requireUserPresence,
      returnTo,
      sessionId,
      shouldCreateSession,
      useInviteCode,
      useReturnTo,
      useStagingDevPortalUrl,
      v4CredentialType,
      worldIdVersion,
    ],
  );

  const applySharedState = useCallback((state: SharedDemoState) => {
    setAcceptUnattestedSelfie(state.acceptUnattestedSelfie);
    setAction(state.action);
    setConnectBaseUrl(state.connectBaseUrl);
    setCreateSession(state.createSession);
    setEnvironment(state.environment);
    setFlowMode(state.flowMode);
    setGenesisDate(state.genesisDate);
    setGenesisEnabled(state.genesisEnabled);
    setIdentityAttributes(cloneIdentityAttributes(state.identityAttributes));
    setMultiCombinator(state.multiCombinator);
    setMultiCredentials([...state.multiCredentials]);
    setPresetKind(state.presetKind);
    setRequireUserPresence(state.requireUserPresence);
    setReturnTo(state.returnTo);
    setSessionId(state.sessionId);
    setUseInviteCode(state.useInviteCode);
    setUseReturnTo(state.useReturnTo);
    setUseStagingDevPortalUrl(state.useStagingDevPortalUrl);
    setV4CredentialType(state.v4CredentialType);
    setWorldIdVersion(state.worldIdVersion);
  }, []);

  const toggleMultiCredential = useCallback(
    (credential: CredentialType, checked: boolean) => {
      setMultiCredentials((current) =>
        checked
          ? normalizeMultiCredentials([...current, credential], [])
          : current.filter((candidate) => candidate !== credential),
      );
    },
    [],
  );

  const moveMultiCredential = useCallback(
    (credential: CredentialType, direction: -1 | 1) => {
      setMultiCredentials((current) => {
        const index = current.indexOf(credential);
        const target = index + direction;
        if (index < 0 || target < 0 || target >= current.length) {
          return current;
        }
        const reordered = [...current];
        [reordered[index], reordered[target]] = [
          reordered[target],
          reordered[index],
        ];
        return reordered;
      });
    },
    [],
  );

  const shareConfig = useCallback(async () => {
    const shareUrl = createSharedConfigUrl(createSharedState());
    const copyResult = await copyText(shareUrl);

    setManualShareUrl(copyResult ? null : shareUrl);
    setShareStatus(
      copyResult === "clipboard"
        ? "copied"
        : copyResult === "fallback"
          ? "copy-fallback"
          : "copy-failed",
    );
  }, [createSharedState]);

  useEffect(() => {
    document.documentElement.setAttribute(
      "data-theme",
      isLightTheme ? "light" : "dark",
    );
  }, [isLightTheme]);

  useEffect(() => {
    if (environment !== "staging") {
      setUseStagingDevPortalUrl(false);
      setIsDevPortalUrlTooltipOpen(false);
    }
  }, [environment]);

  useEffect(() => {
    if (worldIdVersion !== "4.0" || isV4PresetCredential) {
      setGenesisEnabled(false);
      setGenesisDate("");
      setIdentityAttributes(DEFAULT_IDENTITY_ATTRIBUTES);
    }
  }, [isV4PresetCredential, worldIdVersion]);

  useEffect(() => {
    if (v4CredentialType === "identity_check") {
      setGenesisEnabled(false);
      setGenesisDate("");
    }

    if (flowMode !== "request") {
      setWorldIdVersion("4.0");
      setUseInviteCode(false);
      if (v4CredentialType === "identity_check") {
        setV4CredentialType("proof_of_human");
      }
    }

    if (flowMode !== "session") {
      setSessionId("");
    }
  }, [flowMode, v4CredentialType]);

  useEffect(() => {
    if (typeof window === "undefined") {
      return;
    }

    setReturnTo((current) =>
      current.length > 0
        ? current
        : createChromeAppDeeplink(window.location.href),
    );
  }, []);

  useEffect(() => {
    const token = new URLSearchParams(window.location.search).get("config");

    if (!token) {
      return;
    }

    const sharedState = decodeSharedConfig(token);

    if (!sharedState) {
      setShareStatus("invalid");
      setIsConfigExpanded(true);
      return;
    }

    applySharedState(sharedState);
    setManualShareUrl(null);
    setShareStatus(null);
    // A link that redirects the connector URL keeps the panel open, so the
    // override is in plain sight before a verification starts.
    setIsConfigExpanded(sharedState.connectBaseUrl.trim() !== "");
  }, [applySharedState]);

  const startWidgetFlow = useCallback(async () => {
    setWidgetError(null);
    setWidgetDebugReport(null);
    setDebugReportCopied(false);
    setWidgetVerifyResult(null);
    setWidgetIdkitResult(null);
    setWidgetSessionResult(null);
    setWasIdentityCheck(isIdentityCheck);

    if (connectBaseUrlError) {
      setIsConfigExpanded(true);
      return;
    }

    if (!canStartWidgetFlow) {
      setWidgetError(
        isIdentityCheck
          ? "Select at least one identity attribute."
          : "Select at least one credential.",
      );
      return;
    }

    const trimmedSessionId = sessionId.trim();

    if (isProveSessionFlow && !SESSION_ID_PATTERN.test(trimmedSessionId)) {
      setWidgetError(
        "Session ID must be in the format session_<128 hex characters>.",
      );
      return;
    }

    try {
      const rpContext = await fetchRpContext(
        flowMode,
        isSessionFlow ? undefined : action || "test-action",
        forceInvalidRpSignature,
      );
      setWidgetSignal(`demo-signal-${Date.now()}`);
      setWidgetRpContext(rpContext);
      setWidgetOpen(true);
    } catch (error) {
      setWidgetError(error instanceof Error ? error.message : "Unknown error");
    }
  }, [
    action,
    canStartWidgetFlow,
    connectBaseUrlError,
    flowMode,
    forceInvalidRpSignature,
    isIdentityCheck,
    isProveSessionFlow,
    isSessionFlow,
    sessionId,
  ]);

  const copyDebugReport = async () => {
    if (!widgetDebugReportJson) return;
    await navigator.clipboard.writeText(widgetDebugReportJson);
    setDebugReportCopied(true);
  };

  const handleWidgetError = (
    errorCode: string,
    debugReport?: IDKitDebugReport,
  ) => {
    setWidgetError(`Verification failed: ${errorCode}`);
    setWidgetDebugReport(debugReport ?? null);
    setDebugReportCopied(false);
  };

  if (!APP_ID || !RP_ID) {
    return (
      <>
        <button
          className="theme-toggle secondary"
          onClick={() => setIsLightTheme((value) => !value)}
        >
          {isLightTheme ? "Dark" : "Light"}
        </button>
        <section>
          <h2>Missing environment configuration</h2>
          <p>
            Set <code>NEXT_PUBLIC_APP_ID</code> and{" "}
            <code>NEXT_PUBLIC_RP_ID</code> in <code>.env.local</code>.
          </p>
        </section>
      </>
    );
  }

  return (
    <>
      <button
        className="theme-toggle secondary"
        onClick={() => setIsLightTheme((value) => !value)}
      >
        {isLightTheme ? "Dark" : "Light"}
      </button>
      <section
        className={`config-panel ${
          isConfigExpanded ? "" : "config-panel-collapsed"
        }`}
      >
        <div className="config-panel-header">
          <h2>Configuration</h2>
          <div className="config-panel-actions">
            {shareStatus && (
              <span
                className={`config-share-status ${
                  shareStatus === "copy-failed" || shareStatus === "invalid"
                    ? "error"
                    : ""
                }`}
              >
                {getShareStatusText(shareStatus)}
              </span>
            )}
            <button
              type="button"
              className="secondary"
              aria-expanded={isConfigExpanded}
              onClick={() => setIsConfigExpanded((value) => !value)}
            >
              {isConfigExpanded ? "Hide" : "Show"}
            </button>
            <button type="button" onClick={shareConfig}>
              Share config
            </button>
          </div>
        </div>
        {manualShareUrl && (
          <input
            type="text"
            className="manual-share-url"
            aria-label="Manual share URL"
            value={manualShareUrl}
            readOnly
            onFocus={(event) => event.currentTarget.select()}
          />
        )}
        <div className="config-row">
          <label htmlFor="cfgFlowMode">Flow</label>
          <select
            id="cfgFlowMode"
            value={flowMode}
            onChange={(e) => setFlowMode(e.target.value as FlowMode)}
          >
            <option value="request">{FLOW_MODE_TO_NAME.request}</option>
            <option value="create_session">
              {FLOW_MODE_TO_NAME.create_session}
            </option>
            <option value="session">{FLOW_MODE_TO_NAME.session}</option>
          </select>
        </div>
        <div className="config-row">
          <label htmlFor="cfgAppId">App ID</label>
          <input type="text" id="cfgAppId" value={APP_ID} readOnly />
        </div>
        <div className="config-row">
          <label htmlFor="cfgRpId">RP ID</label>
          <input type="text" id="cfgRpId" value={RP_ID} readOnly />
        </div>
        {!isSessionFlow && (
          <div className="config-row">
            <label htmlFor="cfgAction">Action</label>
            <input
              type="text"
              id="cfgAction"
              value={action}
              onChange={(e) => setAction(e.target.value)}
            />
          </div>
        )}
        {isProveSessionFlow && (
          <div className="config-row">
            <label htmlFor="cfgSessionId">Session ID</label>
            <input
              type="text"
              id="cfgSessionId"
              value={sessionId}
              onChange={(e) => setSessionId(e.target.value)}
              placeholder="session_..."
            />
          </div>
        )}
        <div className="config-row">
          <label htmlFor="cfgEnv">Environment</label>
          <select
            id="cfgEnv"
            value={environment}
            onChange={(e) =>
              setEnvironment(
                e.target.value as "production" | "staging" | "sandbox",
              )
            }
          >
            <option value="production">Production</option>
            <option value="staging">Staging</option>
            <option value="sandbox">Sandbox</option>
          </select>
        </div>
        <div className="config-row">
          <label htmlFor="cfgConnectBaseUrl">Connect base URL</label>
          <div
            className="tooltip"
            onMouseEnter={() => setIsConnectUrlTooltipOpen(true)}
            onMouseLeave={() => setIsConnectUrlTooltipOpen(false)}
          >
            <button
              type="button"
              className="tooltip-trigger"
              aria-label="Explain connect base URL"
              aria-describedby={
                isConnectUrlTooltipOpen ? "connect-base-url-tooltip" : undefined
              }
              aria-expanded={isConnectUrlTooltipOpen}
              onFocus={() => setIsConnectUrlTooltipOpen(true)}
              onBlur={() => setIsConnectUrlTooltipOpen(false)}
              onClick={() => setIsConnectUrlTooltipOpen(true)}
            >
              ?
            </button>
            {isConnectUrlTooltipOpen && (
              <span
                id="connect-base-url-tooltip"
                role="tooltip"
                className="tooltip-content"
              >
                {CONNECT_URL_OVERRIDE_TOOLTIP}
              </span>
            )}
          </div>
          <input
            type="text"
            id="cfgConnectBaseUrl"
            value={connectBaseUrl}
            onChange={(e) => setConnectBaseUrl(e.target.value)}
            placeholder="Default for environment"
            spellCheck={false}
            autoCapitalize="none"
            autoCorrect="off"
            aria-invalid={connectBaseUrlError != null}
            aria-describedby={
              connectBaseUrlError ? "connect-base-url-error" : undefined
            }
          />
        </div>
        <div className="config-row">
          <label id="cfgConnectBasePresetsLabel">Connect base presets</label>
          <div
            className="checkbox-group"
            role="group"
            aria-labelledby="cfgConnectBasePresetsLabel"
          >
            <button
              type="button"
              className="secondary"
              onClick={() => setConnectBaseUrl("")}
            >
              Environment default
            </button>
            {CONNECT_BASE_URL_PRESETS.map((preset) => (
              <button
                key={preset.url}
                type="button"
                className="secondary"
                title={preset.url}
                onClick={() => setConnectBaseUrl(preset.url)}
              >
                {preset.label}
              </button>
            ))}
          </div>
        </div>
        {connectBaseUrlError && (
          <div className="config-row">
            <span
              id="connect-base-url-error"
              role="alert"
              className="config-note config-error"
            >
              {connectBaseUrlError}
            </span>
          </div>
        )}
        {!isSessionFlow && (
          <div className="config-row">
            <label htmlFor="cfgUseInviteCode">Use invite code</label>
            <input
              type="checkbox"
              id="cfgUseInviteCode"
              checked={useInviteCode}
              onChange={(e) => setUseInviteCode(e.target.checked)}
            />
          </div>
        )}

        {["staging", "sandbox"].includes(environment) && (
          <div className="config-row">
            <label htmlFor="cfgOverrideDevPortalBaseUrl">
              DevPortal URL override
            </label>
            <div
              className="tooltip"
              onMouseEnter={() => setIsDevPortalUrlTooltipOpen(true)}
              onMouseLeave={() => setIsDevPortalUrlTooltipOpen(false)}
            >
              <button
                type="button"
                className="tooltip-trigger"
                aria-label="Explain DevPortal URL override"
                aria-describedby={
                  isDevPortalUrlTooltipOpen
                    ? "devportal-url-override-tooltip"
                    : undefined
                }
                aria-expanded={isDevPortalUrlTooltipOpen}
                onFocus={() => setIsDevPortalUrlTooltipOpen(true)}
                onBlur={() => setIsDevPortalUrlTooltipOpen(false)}
                onClick={() => setIsDevPortalUrlTooltipOpen(true)}
              >
                ?
              </button>
              {isDevPortalUrlTooltipOpen && (
                <span
                  id="devportal-url-override-tooltip"
                  role="tooltip"
                  className="tooltip-content"
                >
                  {DEVPORTAL_URL_OVERRIDE_TOOLTIP}
                </span>
              )}
            </div>
            <input
              type="checkbox"
              id="cfgOverrideDevPortalBaseUrl"
              checked={useStagingDevPortalUrl}
              onChange={(e) => setUseStagingDevPortalUrl(e.target.checked)}
            />
            <span className="config-note">{STAGING_DEVPORTAL_BASE_URL}</span>
          </div>
        )}

        <div className="config-row">
          <label htmlFor="cfgAcceptUnattestedSelfie">
            Accept unattested Selfie
          </label>
          <div
            className="tooltip"
            onMouseEnter={() => setIsUnattestedSelfieTooltipOpen(true)}
            onMouseLeave={() => setIsUnattestedSelfieTooltipOpen(false)}
          >
            <button
              type="button"
              className="tooltip-trigger"
              aria-label="Explain accepting unattested Selfie Check"
              aria-describedby={
                isUnattestedSelfieTooltipOpen
                  ? "unattested-selfie-tooltip"
                  : undefined
              }
              aria-expanded={isUnattestedSelfieTooltipOpen}
              onFocus={() => setIsUnattestedSelfieTooltipOpen(true)}
              onBlur={() => setIsUnattestedSelfieTooltipOpen(false)}
              onClick={() => setIsUnattestedSelfieTooltipOpen(true)}
            >
              ?
            </button>
            {isUnattestedSelfieTooltipOpen && (
              <span
                id="unattested-selfie-tooltip"
                role="tooltip"
                className="tooltip-content"
              >
                {UNATTESTED_SELFIE_TOOLTIP}
              </span>
            )}
          </div>
          <input
            type="checkbox"
            id="cfgAcceptUnattestedSelfie"
            checked={acceptUnattestedSelfie}
            onChange={(e) => setAcceptUnattestedSelfie(e.target.checked)}
          />
          <span className="config-note">selfie_integrity=optional</span>
        </div>

        <div className="config-row">
          <label htmlFor="cfgWorldID">World ID</label>
          <select
            id="cfgWorldID"
            value={worldIdVersion}
            onChange={(e) => setWorldIdVersion(e.target.value as "3.0" | "4.0")}
            disabled={isSessionFlow}
          >
            <option value="3.0">3.0</option>
            <option value="4.0">4.0</option>
          </select>
        </div>

        {!isSessionFlow && worldIdVersion === "4.0" && (
          <div className="config-row">
            <label htmlFor="cfgCreateSession">Create Session</label>
            <input
              type="checkbox"
              id="cfgCreateSession"
              checked={createSession}
              onChange={(event) => setCreateSession(event.target.checked)}
            />
          </div>
        )}

        {!isSessionFlow && worldIdVersion === "3.0" && (
          <div className="config-row">
            <label htmlFor="cfgCredentialv3">Credential</label>
            <select
              id="cfgCredentialv3"
              value={presetKind}
              onChange={(e) => setPresetKind(e.target.value as PresetKind)}
            >
              <option value="orb">Proof Of Human (Orb)</option>
              <option value="selfie">Selfie Check</option>
              <option value="secure_document">Secure Document</option>
              <option value="document">Document</option>
              <option value="device">Device</option>
            </select>
          </div>
        )}

        {worldIdVersion === "4.0" && (
          <>
            <div className="config-row">
              <label htmlFor="cfgCredentialv4">Credential</label>
              <select
                id="cfgCredentialv4"
                value={v4CredentialType}
                onChange={(e) =>
                  setV4CredentialType(e.target.value as V4CredentialType)
                }
              >
                <option value="proof_of_human">Proof Of Human</option>
                <option value="proof_of_human_or_selfie">PoH or Selfie</option>
                <option value="selfie">Selfie</option>
                <option value="passport">Passport</option>
                <option value="mnc">My Number Card</option>
                <option value="multi">Multiple credentials</option>
                {!isSessionFlow && (
                  <option value="identity_check">Identity Check</option>
                )}
              </select>
            </div>
            {v4CredentialType === "multi" && (
              <>
                <div className="config-row">
                  <label htmlFor="cfgMultiCombinator">Combinator</label>
                  <div
                    className="tooltip"
                    onMouseEnter={() => setIsMultiCombinatorTooltipOpen(true)}
                    onMouseLeave={() => setIsMultiCombinatorTooltipOpen(false)}
                  >
                    <button
                      type="button"
                      className="tooltip-trigger"
                      aria-label="Explain constraint combinators"
                      aria-describedby={
                        isMultiCombinatorTooltipOpen
                          ? "multi-combinator-tooltip"
                          : undefined
                      }
                      aria-expanded={isMultiCombinatorTooltipOpen}
                      onFocus={() => setIsMultiCombinatorTooltipOpen(true)}
                      onBlur={() => setIsMultiCombinatorTooltipOpen(false)}
                      onClick={() => setIsMultiCombinatorTooltipOpen(true)}
                    >
                      ?
                    </button>
                    {isMultiCombinatorTooltipOpen && (
                      <span
                        id="multi-combinator-tooltip"
                        role="tooltip"
                        className="tooltip-content"
                      >
                        {MULTI_COMBINATOR_TOOLTIP}
                      </span>
                    )}
                  </div>
                  <select
                    id="cfgMultiCombinator"
                    value={multiCombinator}
                    onChange={(e) =>
                      setMultiCombinator(e.target.value as MultiCombinator)
                    }
                  >
                    {MULTI_COMBINATORS.map((combinator) => (
                      <option key={combinator} value={combinator}>
                        {MULTI_COMBINATOR_TO_NAME[combinator]}
                      </option>
                    ))}
                  </select>
                </div>
                <div className="config-row">
                  <label id="cfgMultiCredentialsLabel">Credentials</label>
                  <div
                    className="checkbox-group"
                    role="group"
                    aria-labelledby="cfgMultiCredentialsLabel"
                  >
                    {MULTI_CREDENTIALS.map((credential) => (
                      <label key={credential} className="checkbox-option">
                        <input
                          type="checkbox"
                          checked={multiCredentials.includes(credential)}
                          onChange={(e) =>
                            toggleMultiCredential(credential, e.target.checked)
                          }
                        />
                        {MULTI_CREDENTIAL_TO_NAME[credential]}
                      </label>
                    ))}
                  </div>
                </div>
                {multiCredentials.length > 0 && (
                  <div className="config-row config-row-top">
                    <label id="cfgMultiOrderLabel">Credential order</label>
                    <div className="credential-order">
                      <ol aria-labelledby="cfgMultiOrderLabel">
                        {multiCredentials.map((credential, index) => (
                          <li key={credential}>
                            <span>{MULTI_CREDENTIAL_TO_NAME[credential]}</span>
                            <button
                              type="button"
                              className="secondary"
                              aria-label={`Move ${MULTI_CREDENTIAL_TO_NAME[credential]} up`}
                              disabled={index === 0}
                              onClick={() =>
                                moveMultiCredential(credential, -1)
                              }
                            >
                              ↑
                            </button>
                            <button
                              type="button"
                              className="secondary"
                              aria-label={`Move ${MULTI_CREDENTIAL_TO_NAME[credential]} down`}
                              disabled={index === multiCredentials.length - 1}
                              onClick={() => moveMultiCredential(credential, 1)}
                            >
                              ↓
                            </button>
                          </li>
                        ))}
                      </ol>
                      <span className="config-note">
                        Use ↑ / ↓ to change the order in the request JSON. Newly
                        selected credentials are added last.
                      </span>
                    </div>
                  </div>
                )}
                <div className="config-row config-row-top">
                  <label id="cfgMultiPreviewLabel">Constraints preview</label>
                  {multiConstraintsPreview ? (
                    <pre
                      className="config-preview"
                      aria-labelledby="cfgMultiPreviewLabel"
                    >
                      {multiConstraintsPreview}
                    </pre>
                  ) : (
                    <span className="config-note">
                      Select at least one credential.
                    </span>
                  )}
                </div>
              </>
            )}
            {v4CredentialType !== "identity_check" && (
              <>
                <div className="config-row">
                  <label htmlFor="cfgGenesisEnabled">
                    Min. Genesis Issuing Date
                  </label>
                  <div
                    className="tooltip"
                    onMouseEnter={() => setIsGenesisTooltipOpen(true)}
                    onMouseLeave={() => setIsGenesisTooltipOpen(false)}
                  >
                    <button
                      type="button"
                      className="tooltip-trigger"
                      aria-label="Explain Min. Genesis Issuing Date"
                      aria-describedby={
                        isGenesisTooltipOpen
                          ? "genesis-issued-at-tooltip"
                          : undefined
                      }
                      aria-expanded={isGenesisTooltipOpen}
                      onFocus={() => setIsGenesisTooltipOpen(true)}
                      onBlur={() => setIsGenesisTooltipOpen(false)}
                      onClick={() => setIsGenesisTooltipOpen(true)}
                    >
                      ?
                    </button>
                    {isGenesisTooltipOpen && (
                      <span
                        id="genesis-issued-at-tooltip"
                        role="tooltip"
                        className="tooltip-content"
                      >
                        {GENESIS_ISSUED_AT_MIN_TOOLTIP}
                      </span>
                    )}
                  </div>
                  <input
                    type="checkbox"
                    id="cfgGenesisEnabled"
                    checked={genesisEnabled}
                    disabled={isV4PresetCredential}
                    onChange={(e) => setGenesisEnabled(e.target.checked)}
                  />
                  {genesisEnabled && (
                    <input
                      type="datetime-local"
                      id="cfgGenesisDate"
                      value={genesisDate}
                      onChange={(e) => setGenesisDate(e.target.value)}
                    />
                  )}
                </div>
              </>
            )}
            {!isSessionFlow && v4CredentialType === "identity_check" && (
              <>
                <div className="config-row">
                  <label htmlFor="cfgIdentityDocumentType">Document type</label>
                  <input
                    type="checkbox"
                    id="cfgIdentityDocumentType"
                    checked={identityAttributes.document_type.enabled}
                    onChange={(e) =>
                      setIdentityAttributes((current) => ({
                        ...current,
                        document_type: {
                          ...current.document_type,
                          enabled: e.target.checked,
                        },
                      }))
                    }
                  />
                  {identityAttributes.document_type.enabled && (
                    <select
                      aria-label="Document type value"
                      value={identityAttributes.document_type.value}
                      onChange={(e) =>
                        setIdentityAttributes((current) => ({
                          ...current,
                          document_type: {
                            ...current.document_type,
                            value: e.target.value as DocumentType,
                          },
                        }))
                      }
                    >
                      <option value="passport">Passport</option>
                      <option value="eid">eID</option>
                      <option value="mnc">MNC</option>
                    </select>
                  )}
                </div>
                <div className="config-row">
                  <label htmlFor="cfgIdentityDocumentNumber">
                    Document number
                  </label>
                  <input
                    type="checkbox"
                    id="cfgIdentityDocumentNumber"
                    checked={identityAttributes.document_number.enabled}
                    onChange={(e) =>
                      setIdentityAttributes((current) => ({
                        ...current,
                        document_number: {
                          ...current.document_number,
                          enabled: e.target.checked,
                        },
                      }))
                    }
                  />
                  {identityAttributes.document_number.enabled && (
                    <input
                      type="text"
                      aria-label="Document number value"
                      value={identityAttributes.document_number.value}
                      onChange={(e) =>
                        setIdentityAttributes((current) => ({
                          ...current,
                          document_number: {
                            ...current.document_number,
                            value: e.target.value,
                          },
                        }))
                      }
                      placeholder="A1234567"
                    />
                  )}
                </div>
                <div className="config-row">
                  <label htmlFor="cfgIdentityIssuingCountry">
                    Issuing country
                  </label>
                  <input
                    type="checkbox"
                    id="cfgIdentityIssuingCountry"
                    checked={identityAttributes.issuing_country.enabled}
                    onChange={(e) =>
                      setIdentityAttributes((current) => ({
                        ...current,
                        issuing_country: {
                          ...current.issuing_country,
                          enabled: e.target.checked,
                        },
                      }))
                    }
                  />
                  {identityAttributes.issuing_country.enabled && (
                    <>
                      <input
                        type="text"
                        aria-label="Issuing country value"
                        value={identityAttributes.issuing_country.value}
                        onChange={(e) =>
                          setIdentityAttributes((current) => ({
                            ...current,
                            issuing_country: {
                              ...current.issuing_country,
                              value: normalizeAlpha3(e.target.value),
                            },
                          }))
                        }
                        maxLength={3}
                        placeholder="JPN"
                      />
                      {identityAttributes.issuing_country.value &&
                        (isValidAlpha3(
                          identityAttributes.issuing_country.value,
                        ) ? (
                          <span
                            className="config-note"
                            style={{ flex: "none" }}
                          >
                            {countries.getName(
                              identityAttributes.issuing_country.value,
                              "en",
                            )}
                          </span>
                        ) : (
                          <span
                            className="config-note"
                            style={{ flex: "none", color: "#ef4444" }}
                          >
                            ISO 3166-1 alpha-3
                          </span>
                        ))}
                    </>
                  )}
                </div>
                <div className="config-row">
                  <label htmlFor="cfgIdentityFullName">Full name</label>
                  <input
                    type="checkbox"
                    id="cfgIdentityFullName"
                    checked={identityAttributes.full_name.enabled}
                    onChange={(e) =>
                      setIdentityAttributes((current) => ({
                        ...current,
                        full_name: {
                          ...current.full_name,
                          enabled: e.target.checked,
                        },
                      }))
                    }
                  />
                  {identityAttributes.full_name.enabled && (
                    <input
                      type="text"
                      aria-label="Full name value"
                      value={identityAttributes.full_name.value}
                      onChange={(e) =>
                        setIdentityAttributes((current) => ({
                          ...current,
                          full_name: {
                            ...current.full_name,
                            value: e.target.value,
                          },
                        }))
                      }
                      placeholder="Jane Doe"
                    />
                  )}
                </div>
                <div className="config-row">
                  <label htmlFor="cfgIdentityMinimumAge">Minimum age</label>
                  <input
                    type="checkbox"
                    id="cfgIdentityMinimumAge"
                    checked={identityAttributes.minimum_age.enabled}
                    onChange={(e) =>
                      setIdentityAttributes((current) => ({
                        ...current,
                        minimum_age: {
                          ...current.minimum_age,
                          enabled: e.target.checked,
                        },
                      }))
                    }
                  />
                  {identityAttributes.minimum_age.enabled && (
                    <input
                      type="number"
                      aria-label="Minimum age value"
                      value={identityAttributes.minimum_age.value}
                      onChange={(e) =>
                        setIdentityAttributes((current) => ({
                          ...current,
                          minimum_age: {
                            ...current.minimum_age,
                            value: e.target.value,
                          },
                        }))
                      }
                      min={1}
                      max={255}
                      placeholder="18"
                    />
                  )}
                </div>
                <div className="config-row">
                  <label htmlFor="cfgIdentityNationality">Nationality</label>
                  <input
                    type="checkbox"
                    id="cfgIdentityNationality"
                    checked={identityAttributes.nationality.enabled}
                    onChange={(e) =>
                      setIdentityAttributes((current) => ({
                        ...current,
                        nationality: {
                          ...current.nationality,
                          enabled: e.target.checked,
                        },
                      }))
                    }
                  />
                  {identityAttributes.nationality.enabled && (
                    <>
                      <input
                        type="text"
                        aria-label="Nationality value"
                        value={identityAttributes.nationality.value}
                        onChange={(e) =>
                          setIdentityAttributes((current) => ({
                            ...current,
                            nationality: {
                              ...current.nationality,
                              value: normalizeAlpha3(e.target.value),
                            },
                          }))
                        }
                        maxLength={3}
                        placeholder="JPN"
                      />
                      {identityAttributes.nationality.value &&
                        (isValidAlpha3(identityAttributes.nationality.value) ? (
                          <span
                            className="config-note"
                            style={{ flex: "none" }}
                          >
                            {countries.getName(
                              identityAttributes.nationality.value,
                              "en",
                            )}
                          </span>
                        ) : (
                          <span
                            className="config-note"
                            style={{ flex: "none", color: "#ef4444" }}
                          >
                            ISO 3166-1 alpha-3
                          </span>
                        ))}
                    </>
                  )}
                </div>
              </>
            )}
          </>
        )}
        <div className="config-row">
          <label htmlFor="cfgReturnToEnabled">Return to</label>
          <div
            className="tooltip"
            onMouseEnter={() => setIsReturnToTooltipOpen(true)}
            onMouseLeave={() => setIsReturnToTooltipOpen(false)}
          >
            <button
              type="button"
              className="tooltip-trigger"
              aria-label="Explain return_to"
              aria-describedby={
                isReturnToTooltipOpen ? "return-to-tooltip" : undefined
              }
              aria-expanded={isReturnToTooltipOpen}
              onFocus={() => setIsReturnToTooltipOpen(true)}
              onBlur={() => setIsReturnToTooltipOpen(false)}
              onClick={() => setIsReturnToTooltipOpen(true)}
            >
              ?
            </button>
            {isReturnToTooltipOpen && (
              <span
                id="return-to-tooltip"
                role="tooltip"
                className="tooltip-content"
              >
                {RETURN_TO_TOOLTIP}
              </span>
            )}
          </div>
          <input
            type="checkbox"
            id="cfgReturnToEnabled"
            checked={useReturnTo}
            onChange={(e) => setUseReturnTo(e.target.checked)}
          />
          <input
            type="text"
            id="cfgReturnTo"
            value={returnTo}
            onChange={(e) => setReturnTo(e.target.value)}
            disabled={!useReturnTo}
            placeholder="googlechromes://"
          />
        </div>
        <div className="config-row">
          <label htmlFor="cfgRequireUserPresence">
            {"User presence (Face Auth)"}
          </label>
          <input
            type="checkbox"
            id="cfgRequireUserPresence"
            checked={requireUserPresence}
            onChange={(e) => setRequireUserPresence(e.target.checked)}
          />
        </div>
        <div className="config-row">
          <label htmlFor="cfgForceInvalidRpSignature">
            Invalid RP signature
          </label>
          <input
            type="checkbox"
            id="cfgForceInvalidRpSignature"
            checked={forceInvalidRpSignature}
            onChange={(e) => setForceInvalidRpSignature(e.target.checked)}
          />
        </div>
      </section>

      <div className="stack">
        {!isSessionFlow && worldIdVersion === "3.0" && (
          <>
            <button onClick={startWidgetFlow}>
              Verify with {PRESET_KIND_TO_NAME[presetKind]}
            </button>
          </>
        )}

        {!isSessionFlow && worldIdVersion === "4.0" && (
          <button onClick={startWidgetFlow} disabled={!canStartWidgetFlow}>
            Verify with {v4CredentialLabel}
          </button>
        )}

        {isCreateSessionFlow && (
          <button onClick={startWidgetFlow} disabled={!canStartWidgetFlow}>
            Create Session with {sessionCredentialLabel}
          </button>
        )}

        {isProveSessionFlow && (
          <button onClick={startWidgetFlow} disabled={!canStartWidgetFlow}>
            Prove Session with {sessionCredentialLabel}
          </button>
        )}
      </div>
      {isIdentityCheck && identityAttributesPayload.length === 0 && (
        <p className="status">Select at least one identity attribute.</p>
      )}
      {isMultiCredential && !hasMultiCredentialSelection && (
        <p className="status">Select at least one credential.</p>
      )}
      {connectBaseUrlError && !isConfigExpanded && (
        <p className="status">Error: {connectBaseUrlError}</p>
      )}
      {overrideConnectBaseUrl && (
        <p className="status">
          Connector URL base overridden: <code>{overrideConnectBaseUrl}</code>
        </p>
      )}
      {widgetError && <p className="status">Error: {widgetError}</p>}
      {widgetDebugReportJson && (
        <details>
          <summary>
            Debug report ({widgetDebugReport?.transport}){" "}
            <button
              type="button"
              className="secondary"
              onClick={(event) => {
                event.preventDefault();
                void copyDebugReport();
              }}
            >
              {debugReportCopied ? "Copied" : "Copy"}
            </button>
          </summary>
          <pre>{widgetDebugReportJson}</pre>
        </details>
      )}

      {widgetRpContext &&
        !isSessionFlow &&
        (useInviteCode ? (
          <IDKitInviteCodeRequestWidget
            open={widgetOpen}
            onOpenChange={setWidgetOpen}
            app_id={APP_ID}
            // allow empty string action as input
            action={action ?? "test-action"}
            session_id={shouldCreateSession ? "create" : undefined}
            rp_context={widgetRpContext}
            allow_legacy_proofs={shouldAllowLegacyProofs}
            require_user_presence={requireUserPresence}
            {...requestConstraintsOrPreset}
            onSuccess={() => {}}
            handleVerify={async (result) => {
              setWidgetIdkitResult(result);
              await verifyProof(
                result,
                overrideDevPortalBaseUrl,
                acceptUnattestedSelfie,
                setWidgetVerifyResult,
              );
            }}
            onError={handleWidgetError}
            environment={environment}
            override_connect_base_url={overrideConnectBaseUrl}
            return_to={effectiveReturnTo}
          />
        ) : (
          <IDKitRequestWidget
            open={widgetOpen}
            onOpenChange={setWidgetOpen}
            app_id={APP_ID}
            // allow empty string action as input
            action={action ?? "test-action"}
            session_id={shouldCreateSession ? "create" : undefined}
            rp_context={widgetRpContext}
            allow_legacy_proofs={shouldAllowLegacyProofs}
            require_user_presence={requireUserPresence}
            {...requestConstraintsOrPreset}
            onSuccess={() => {}}
            handleVerify={async (result) => {
              setWidgetIdkitResult(result);
              await verifyProof(
                result,
                overrideDevPortalBaseUrl,
                acceptUnattestedSelfie,
                setWidgetVerifyResult,
              );
            }}
            onError={handleWidgetError}
            environment={environment}
            override_connect_base_url={overrideConnectBaseUrl}
            return_to={effectiveReturnTo}
            showConnectorLink
          />
        ))}

      {widgetRpContext && isSessionFlow && (
        <IDKitSessionWidget
          open={widgetOpen}
          onOpenChange={setWidgetOpen}
          app_id={APP_ID}
          rp_context={widgetRpContext}
          constraints={sessionConstraints}
          {...(isProveSessionFlow
            ? {
                existing_session_id: sessionId.trim() as `session_${string}`,
              }
            : {})}
          onSuccess={() => {}}
          handleVerify={async (result) => {
            setWidgetSessionResult(result);
            await verifyProof(
              result as unknown as IDKitResult,
              overrideDevPortalBaseUrl,
              acceptUnattestedSelfie,
              setWidgetVerifyResult,
            );
          }}
          onError={handleWidgetError}
          environment={environment}
          override_connect_base_url={overrideConnectBaseUrl}
          return_to={effectiveReturnTo}
          showConnectorLink
        />
      )}

      {widgetIdkitResult && (
        <>
          <h3>IDKit response</h3>
          {widgetIdkitResult.protocol_version === "4.0" &&
            "action" in widgetIdkitResult &&
            (wasIdentityCheck ||
              widgetIdkitResult.identity_attested !== undefined) && (
              <p
                style={{
                  color:
                    widgetIdkitResult.identity_attested === true
                      ? "#22c55e"
                      : "#ef4444",
                  fontWeight: "bold",
                  margin: "8px 0",
                }}
              >
                Identity Attested:{" "}
                {widgetIdkitResult.identity_attested === true
                  ? "✓ Yes"
                  : widgetIdkitResult.identity_attested === false
                    ? "✗ No"
                    : "✗ Missing"}
              </p>
            )}
          <ProvekitStatus
            result={widgetIdkitResult}
            verifyResult={widgetVerifyResult}
          />
          <pre style={{ whiteSpace: "pre-wrap", wordBreak: "break-all" }}>
            {jsonWithoutProvekitProofs(widgetIdkitResult)}
          </pre>
        </>
      )}

      {widgetSessionResult && (
        <>
          <h3>Session response</h3>
          <p>
            <strong>Session ID:</strong>{" "}
            <code style={{ wordBreak: "break-all" }}>
              {widgetSessionResult.session_id}
            </code>
          </p>
          <pre style={{ whiteSpace: "pre-wrap", wordBreak: "break-all" }}>
            {JSON.stringify(widgetSessionResult, null, 2)}
          </pre>
        </>
      )}

      {widgetVerifyResult && (
        <>
          <h3>Verification response</h3>
          <pre>{JSON.stringify(widgetVerifyResult, null, 2)}</pre>
        </>
      )}
    </>
  );
}

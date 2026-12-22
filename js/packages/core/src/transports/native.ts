/**
 * Native transport for World App
 *
 * When running inside World App, verification requests are sent via
 * WebView postMessage instead of the HTTP bridge (QR + polling).
 *
 * The shared protocol compiler builds the payload for both transports.
 * This module wraps it in a postMessage envelope
 * and handles World App responses.
 *
 * Security notes:
 * - World App delivers responses by running script in the mini app's own
 *   window (`MiniKit.trigger(...)`, or a `postMessage` to that window).
 * - Any frame the mini app embeds can also `postMessage` to this window, so
 *   `window` messages are accepted only from this window and its origin.
 */

import type {
  IDKitRequest,
  IDKitCompletionResult,
  WaitOptions,
  Status,
} from "../request";
import type {
  IDKitResult,
  IDKitDebugReport,
  MiniAppDebugInfo,
} from "../types/result";
import { IDKitErrorCodes } from "../types/result";
import type { IDKitResultV3, IntegrityBundle } from "../types/protocol";
import {
  appErrorReason,
  normalizeBuilderConfig,
  proofResponseToIDKitResult,
} from "../protocol";
import { isDebug, buildDebugReport } from "../lib/debug";
import { randomRequestId } from "../lib/runtime";

const MINIAPP_VERIFY_ACTION = "miniapp-verify-action";

type MiniKitBridge = {
  subscribe?: (event: string, handler: (payload: any) => void) => void;
  unsubscribe?: (event: string) => void;
};

function toNativeErrorCode(error: unknown): IDKitErrorCodes {
  const code = error instanceof Error ? error.message : String(error);
  return (Object.values(IDKitErrorCodes) as string[]).includes(code)
    ? (code as IDKitErrorCodes)
    : IDKitErrorCodes.GenericError;
}

function asDebugObject(value: unknown): object | undefined {
  if (value === undefined) {
    return undefined;
  }
  if (typeof value === "object" && value !== null) {
    return value as object;
  }
  return { value };
}

function detectNativePlatform(): "ios" | "android" | "none" {
  const w = window as unknown as Record<string, unknown>;
  const webkit = w.webkit as
    | { messageHandlers?: { minikit?: unknown } }
    | undefined;
  if (webkit?.messageHandlers?.minikit) {
    return "ios";
  }
  if (w.Android) {
    return "android";
  }
  return "none";
}

function detectSendChannel(): MiniAppDebugInfo["send_channel"] {
  const platform = detectNativePlatform();
  if (platform === "ios") {
    return "webkit.minikit";
  }
  if (platform === "android") {
    return "Android.postMessage";
  }
  return "none";
}

// ─────────────────────────────────────────────────────────────────────────────
// Environment detection
// ─────────────────────────────────────────────────────────────────────────────

/**
 * Check if running inside World App
 */
export function isInWorldApp(): boolean {
  return typeof window !== "undefined" && Boolean((window as any).WorldApp);
}

/**
 * Detects the highest verify command version supported by the host World App.
 *
 * Reads `window.WorldApp.supported_commands` and looks for the "verify" entry.
 * Returns `2` when the host explicitly lists version 2; defaults to `1`
 * otherwise (safest for older Android builds that reject unknown versions).
 */
export function getWorldAppVerifyVersion(): 1 | 2 {
  const cmds = (window as any).WorldApp?.supported_commands;
  if (!Array.isArray(cmds)) return 1;
  const verify = cmds.find((c: any) => c.name === "verify");
  return verify?.supported_versions?.includes(2) ? 2 : 1;
}

// ─────────────────────────────────────────────────────────────────────────────
// Builder config types (shared with request.ts)
// ─────────────────────────────────────────────────────────────────────────────

export type { BuilderConfig } from "../types/protocol";
import type { BuilderConfig } from "../types/protocol";

// ─────────────────────────────────────────────────────────────────────────────
// Native IDKit request
// ─────────────────────────────────────────────────────────────────────────────

let _activeNativeRequest: NativeIDKitRequest | null = null;

/**
 * Create an IDKitRequest that communicates via World App postMessage.
 *
 * Only one native request should be in flight at a time.
 *
 * If another request is created while one is still pending, we reuse the
 * active request instead of cancelling it. This avoids a race where the first
 * request removes its listener and resolves as `cancelled` even though World
 * App later posts a successful response. Changing session binding while a
 * request is pending is rejected so a bound request cannot reuse an unbound result.
 *
 * @param compiledPayload - Pre-built payload from the protocol compiler (same format as bridge)
 * @param config - Builder config (used for response normalization)
 * @param signalHashes - Pre-computed signal hashes keyed by identifier (credential type)
 * @param version - Verify command version to send in the postMessage envelope (1 or 2, default 2)
 */
export function createNativeRequest(
  compiledPayload: unknown,
  config: BuilderConfig,
  signalHashes: Record<string, string> = {},
  legacySignalHash: string,
  version: 1 | 2 = 2,
): IDKitRequest {
  if (_activeNativeRequest?.isPending()) {
    if (
      _activeNativeRequest.bindsSession !==
      (config.type === "request" && config.session_id === "create")
    ) {
      throw new Error(
        "Cannot change session binding while a native request is pending",
      );
    }
    if (isDebug())
      console.warn(
        "[IDKit] Native: request already in flight, reusing active request",
      );
    return _activeNativeRequest;
  }
  const request = new NativeIDKitRequest(
    compiledPayload,
    config,
    signalHashes,
    legacySignalHash,
    version,
  );
  _activeNativeRequest = request;
  return request;
}

class NativeIDKitRequest implements IDKitRequest {
  readonly connectorURI: string = ""; // No QR needed in World App
  readonly requestId: string;
  readonly bindsSession: boolean;
  private resultPromise: Promise<IDKitCompletionResult>;
  // Non-null once the request is done (success, error, cancel, or timeout).
  private completionResult: IDKitCompletionResult | null = null;
  private resolveFn: ((result: IDKitCompletionResult) => void) | null = null;
  private messageHandler: ((event: MessageEvent) => void) | null = null;
  private miniKitHandler: ((payload: any) => void) | null = null;
  private readonly requestPayload: unknown;
  private responsePayload: unknown;
  private debugState: MiniAppDebugInfo;

  constructor(
    compiledPayload: unknown,
    config: BuilderConfig,
    signalHashes: Record<string, string> = {},
    legacySignalHash: string,
    version: 1 | 2 = 2,
  ) {
    config = normalizeBuilderConfig(config);
    this.bindsSession =
      config.type === "request" && config.session_id === "create";
    this.requestId = randomRequestId();
    this.requestPayload = compiledPayload;
    this.responsePayload = undefined;
    this.debugState = {
      verify_version: version,
      platform: detectNativePlatform(),
      send_channel: detectSendChannel(),
    };

    // Never rejects — all outcomes (success, error, cancel, timeout) resolve.
    this.resultPromise = new Promise<IDKitCompletionResult>((resolve) => {
      this.resolveFn = resolve;

      const recordResponse = (
        responsePayload: unknown,
        responseChannel: MiniAppDebugInfo["response_channel"],
      ) => {
        this.debugState.response_channel = responseChannel;
        this.responsePayload = responsePayload;
      };

      const handleIncomingPayload = (
        responsePayload: any,
        responseChannel: MiniAppDebugInfo["response_channel"],
      ) => {
        if (this.completionResult) return;

        recordResponse(responsePayload, responseChannel);

        if (isDebug())
          console.debug("[IDKit] Native: received response", responsePayload);

        if (responsePayload?.status === "error") {
          if (isDebug())
            console.warn(
              "[IDKit] Native: received error response",
              responsePayload.error_code,
            );
          try {
            const reason = appErrorReason(responsePayload.reason);
            this.complete({
              success: false,
              error: toNativeErrorCode(responsePayload.error_code),
              ...(reason === undefined ? {} : { reason }),
            });
          } catch {
            this.complete({
              success: false,
              error: IDKitErrorCodes.UnexpectedResponse,
            });
          }
          return;
        }

        try {
          const userPresenceCompleted =
            getUserPresenceCompleted(responsePayload);

          if (config.require_user_presence === true && !userPresenceCompleted) {
            this.complete({
              success: false,
              error: IDKitErrorCodes.UserPresenceFailed,
            });
            return;
          }

          const result = nativeResultToIDKitResult(
            responsePayload,
            config,
            signalHashes,
            legacySignalHash,
            userPresenceCompleted,
          );
          if (isDebug())
            console.debug(
              "[IDKit] Native: mapped response",
              result.protocol_version,
            );
          this.complete({ success: true, result });
        } catch (error) {
          if (isDebug())
            console.warn("[IDKit] Native: failed to map response", error);
          this.complete({
            success: false,
            error: toNativeErrorCode(error),
          });
        }
      };

      const handler = (event: MessageEvent) => {
        const data = event.data;
        if (
          data?.type !== MINIAPP_VERIFY_ACTION &&
          data?.command !== MINIAPP_VERIFY_ACTION
        ) {
          return;
        }
        if (!isFromOwnWindow(event)) {
          if (isDebug())
            console.warn(
              "[IDKit] Native: ignored verify response from another window",
              event.origin,
            );
          return;
        }
        handleIncomingPayload(data.payload ?? data, "window.message");
      };
      this.messageHandler = handler;
      window.addEventListener("message", handler);

      // Some World App environments route responses via MiniKit.trigger(...)
      // instead of window.postMessage. Subscribe as a compatibility channel.
      let miniKitSubscribed = false;
      try {
        const miniKit = (window as any).MiniKit as MiniKitBridge | undefined;
        if (typeof miniKit?.subscribe === "function") {
          miniKitSubscribed = true;
          const miniKitHandler = (payload: any) => {
            handleIncomingPayload(payload?.payload ?? payload, "minikit");
          };
          this.miniKitHandler = miniKitHandler;
          miniKit.subscribe(MINIAPP_VERIFY_ACTION, miniKitHandler);
        }
      } catch (err) {
        if (isDebug())
          console.warn("[IDKit] Native: MiniKit subscribe failed", err);
      }
      this.debugState.minikit_subscribed = miniKitSubscribed;

      // Wrap the protocol-built payload in the postMessage envelope
      const sendPayload = {
        command: "verify",
        version,
        payload: compiledPayload,
      };

      try {
        const w = window as any;
        if (w.webkit?.messageHandlers?.minikit) {
          if (isDebug())
            console.debug(
              `[IDKit] Native: sending verify command (version=${version}, platform=ios)`,
              sendPayload,
            );
          w.webkit.messageHandlers.minikit.postMessage(sendPayload);
        } else if (w.Android) {
          if (isDebug())
            console.debug(
              `[IDKit] Native: sending verify command (version=${version}, platform=android)`,
              sendPayload,
            );
          w.Android.postMessage(JSON.stringify(sendPayload));
        } else {
          if (isDebug())
            console.warn(
              "[IDKit] Native: no native bridge found (no webkit/Android)",
            );
          this.responsePayload = { error: IDKitErrorCodes.GenericError };
          this.complete({
            success: false,
            error: IDKitErrorCodes.GenericError,
          });
        }
      } catch (err) {
        if (isDebug()) console.warn("[IDKit] Native: postMessage failed", err);
        this.responsePayload = { error: IDKitErrorCodes.GenericError };
        this.complete({
          success: false,
          error: IDKitErrorCodes.GenericError,
        });
      }
    });
  }

  getDebugReport(): IDKitDebugReport {
    return buildDebugReport({
      transport: "mini_app",
      generated_at: new Date().toISOString(),
      request_id: this.requestId,
      request_payload: asDebugObject(this.requestPayload),
      response_payload: asDebugObject(this.responsePayload),
      mini_app: this.debugState,
    });
  }

  // Single entry point for finishing the request. Idempotent — first caller wins.
  private complete(result: IDKitCompletionResult): void {
    if (this.completionResult) return;
    if (isDebug())
      console.debug(
        "[IDKit] Native: request completed",
        result.success === true ? "success" : `error=${result.error}`,
      );
    this.completionResult = result;
    this.cleanup();
    this.resolveFn?.(result);
    if (_activeNativeRequest === this) {
      _activeNativeRequest = null;
    }
  }

  cancel(): void {
    this.complete({ success: false, error: IDKitErrorCodes.Cancelled });
  }

  private cleanup(): void {
    if (this.messageHandler) {
      window.removeEventListener("message", this.messageHandler);
      this.messageHandler = null;
    }

    if (this.miniKitHandler) {
      try {
        const miniKit = (window as any).MiniKit as MiniKitBridge | undefined;
        miniKit?.unsubscribe?.(MINIAPP_VERIFY_ACTION);
      } catch (err) {
        if (isDebug())
          console.warn("[IDKit] Native: MiniKit unsubscribe failed", err);
      }
      this.miniKitHandler = null;
    }
  }

  isPending(): boolean {
    return this.completionResult === null;
  }

  async pollOnce(): Promise<Status> {
    const completionResult = this.completionResult;
    if (!completionResult) {
      return { type: "awaiting_confirmation" };
    }
    if (completionResult.success === true) {
      return { type: "confirmed", result: completionResult.result };
    }
    return {
      type: "failed",
      error: completionResult.error,
      ...(completionResult.reason === undefined
        ? {}
        : { reason: completionResult.reason }),
    };
  }

  async pollUntilCompletion(
    options?: WaitOptions,
  ): Promise<IDKitCompletionResult> {
    const timeout = options?.timeout ?? 900_000;

    const timeoutId = setTimeout(() => {
      this.complete({ success: false, error: IDKitErrorCodes.Timeout });
    }, timeout);

    const abortHandler = options?.signal
      ? () => {
          this.complete({ success: false, error: IDKitErrorCodes.Cancelled });
        }
      : null;

    if (abortHandler) {
      if (options!.signal!.aborted) {
        abortHandler();
      } else {
        options!.signal!.addEventListener("abort", abortHandler, {
          once: true,
        });
      }
    }

    try {
      return await this.resultPromise;
    } catch (error) {
      // the resultPromise should never reject, but just in case, catch unexpected rejections and convert to a failure result.
      console.error("Unexpected rejection in native resultPromise", error);
      this.complete({ success: false, error: IDKitErrorCodes.GenericError });
      return this.completionResult!;
    } finally {
      clearTimeout(timeoutId);
      if (options?.signal && abortHandler) {
        options.signal.removeEventListener("abort", abortHandler);
      }
    }
  }
}

/**
 * A message posted by this window's own script, which is how the host app
 * delivers responses, rather than by an embedded frame or another window.
 */
function isFromOwnWindow(event: MessageEvent): boolean {
  return event.source === window && event.origin === window.location?.origin;
}

// ─────────────────────────────────────────────────────────────────────────────
// Incoming response mapping
// ─────────────────────────────────────────────────────────────────────────────

function normalizeLegacyResponseIdentifier(identifier: string): string {
  return identifier === "face" ? "selfie" : identifier;
}

function nativeResultToIDKitResult(
  payload: unknown,
  config: BuilderConfig,
  signalHashes: Record<string, string>,
  legacySignalHash: string,
  userPresenceCompleted: boolean,
): IDKitResult {
  const p = payload as Record<string, any>;
  const rpNonce = config.rp_context?.nonce ?? "";
  const integrity_bundle = normalizeIntegrityBundle(p);

  // V4 response wrapped in `proof_response` envelope.
  if ("proof_response" in p && p.proof_response != null) {
    const proof_response = p.proof_response as Record<string, any>;
    if (isDebug())
      console.debug("[IDKit] Native: mapping wrapped v4 proof_response", {
        responseCount: proof_response.responses?.length,
        responseIdentifiers: proof_response.responses?.map(
          (item: Record<string, any>) => item.identifier,
        ),
      });

    const result = proofResponseToIDKitResult(proof_response, {
      nonce: rpNonce,
      action: config.action,
      session_id:
        config.type === "request" && config.session_id === "create"
          ? "create"
          : undefined,
      action_description: config.action_description,
      environment: (config.environment ?? "production") as
        | "production"
        | "staging"
        | "sandbox",
      signal_hashes: signalHashes,
      identity_attested: p.identity_attested,
      ...(config.require_user_presence === true
        ? { user_presence_completed: userPresenceCompleted }
        : {}),
    }) as IDKitResult;

    result.integrity_bundle = integrity_bundle;
    return result;
  }

  // Protocol ProofResponse must be nested under `proof_response`.
  if (
    Array.isArray(p.responses) &&
    ("id" in p || "version" in p || "error" in p)
  ) {
    throw new Error(IDKitErrorCodes.UnexpectedResponse);
  }

  if (config.type === "request" && config.session_id === "create") {
    throw new Error(IDKitErrorCodes.UnexpectedResponse);
  }

  // Legacy multi-verification response (MiniKit v3 format).
  // Each verification is a V3 proof (string proof, merkle_root, nullifier_hash).
  // Older World App versions may include signal_hash on the item; fall back
  // to the pre-computed map when absent.
  if ("verifications" in p && Array.isArray(p.verifications)) {
    const verifications = p.verifications as Record<string, any>[];

    return {
      protocol_version: "3.0" as const,
      nonce: rpNonce,
      action: config.action ?? "",
      responses: verifications.map((v) => {
        const incomingIdentifier = v.verification_level as string;
        const identifier =
          normalizeLegacyResponseIdentifier(incomingIdentifier);

        return {
          identifier,
          signal_hash:
            v.signal_hash ??
            signalHashes[identifier] ??
            signalHashes[incomingIdentifier] ??
            legacySignalHash,
          proof: v.proof,
          merkle_root: v.merkle_root,
          nullifier: v.nullifier_hash,
          ...provekitProofField(v.provekit_proof),
        };
      }),
      ...(config.require_user_presence === true
        ? { user_presence_completed: userPresenceCompleted }
        : {}),
      environment: (config.environment ?? "production") as
        | "production"
        | "staging"
        | "sandbox",
      integrity_bundle,
    } satisfies IDKitResultV3;
  }

  // Legacy single verification response (v3 format from World App).
  const incomingIdentifier = p.verification_level as string;
  const identifier = normalizeLegacyResponseIdentifier(incomingIdentifier);

  return {
    protocol_version: "3.0" as const,
    nonce: rpNonce,
    action: config.action ?? "",
    responses: [
      {
        identifier,
        signal_hash:
          p.signal_hash ??
          signalHashes[identifier] ??
          signalHashes[incomingIdentifier] ??
          legacySignalHash,
        proof: p.proof,
        merkle_root: p.merkle_root,
        nullifier: p.nullifier_hash,
        ...provekitProofField(p.provekit_proof),
      },
    ],
    ...(config.require_user_presence === true
      ? { user_presence_completed: userPresenceCompleted }
      : {}),
    environment: (config.environment ?? "production") as
      | "production"
      | "staging"
      | "sandbox",
    integrity_bundle,
  } satisfies IDKitResultV3;
}

/** World App sends the ProveKit proof as an opaque string, or omits it. */
function provekitProofField(value: unknown): { provekit_proof?: string } {
  if (value == null) return {};
  if (typeof value !== "string") {
    throw new Error(IDKitErrorCodes.UnexpectedResponse);
  }
  return { provekit_proof: value };
}

function getUserPresenceCompleted(payload: unknown): boolean {
  const p = payload as Record<string, any>;
  return (
    p?.user_presence_completed === true ||
    (p?.proof_response as Record<string, any> | undefined)
      ?.user_presence_completed === true
  );
}

function normalizeIntegrityBundle(
  payload: Record<string, any>,
): IntegrityBundle | undefined {
  const integrityBundle = payload.integrity_bundle;
  if (integrityBundle == null || typeof integrityBundle !== "object") {
    return undefined;
  }

  return integrityBundle as IntegrityBundle;
}

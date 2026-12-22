import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import packageJson from "../../package.json";
import { IDKitErrorCodes } from "../types/result";
import type { BuilderConfig } from "./native";
import { createNativeRequest, getWorldAppVerifyVersion } from "./native";
import { hashSignal } from "../lib/hashing";
import { setDebug } from "../lib/debug";
import { FIELD, SESSION, legacy, response } from "../conformance/cases";

const baseConfig: BuilderConfig = {
  type: "request",
  app_id: "app_staging_test",
  package_name: "idkit_js_core",
  package_version: packageJson.version,
  action: "test-action",
};

const proofResponseProof = [1n, 2n, 3n, 4n, 5n]
  .map((value) => value.toString(16).padStart(64, "0"))
  .join("");
const selfieClaims = [
  "0x000000000000000000000000000000000000000000000000000000000000000a",
];

const MINI_APP_ORIGIN = "https://mini-app.example";

const legacySuccess = {
  status: "success",
  protocol_version: "3.0",
  verification_level: "orb",
  signal_hash: "0xabc",
  proof: "0x01",
  merkle_root: "0x02",
  nullifier_hash: "0x03",
};

function proofResponseNullifier(value: string): string {
  return `nil_${value.padStart(64, "0")}`;
}

describe("native transport request lifecycle", () => {
  let listeners: Array<(event: MessageEvent) => void> = [];
  let miniKitHandlers: Record<string, (payload: any) => void> = {};
  let activeRequest: any;

  beforeEach(() => {
    listeners = [];
    miniKitHandlers = {};
    activeRequest = null;

    (globalThis as any).window = {
      location: { origin: MINI_APP_ORIGIN },
      addEventListener: vi.fn(
        (type: string, handler: (e: MessageEvent) => void) => {
          if (type === "message") listeners.push(handler);
        },
      ),
      removeEventListener: vi.fn(
        (type: string, handler: (e: MessageEvent) => void) => {
          if (type !== "message") return;
          listeners = listeners.filter((h) => h !== handler);
        },
      ),
      Android: {
        postMessage: vi.fn(),
      },
      MiniKit: {
        subscribe: vi.fn((event: string, handler: (payload: any) => void) => {
          miniKitHandlers[event] = handler;
        }),
        unsubscribe: vi.fn((event: string) => {
          delete miniKitHandlers[event];
        }),
      },
    };
  });

  afterEach(() => {
    setDebug(false);
    activeRequest?.cancel?.();
    vi.useRealTimers();
    vi.restoreAllMocks();
    delete (globalThis as any).window;
  });

  it.each([false, true])(
    "refuses to reuse an in-flight request with different session binding (bound first=%s)",
    (boundFirst) => {
      const bound = { ...baseConfig, session_id: "create" as const };
      activeRequest = createNativeRequest(
        {},
        boundFirst ? bound : baseConfig,
        {},
        "",
      );
      expect(() =>
        createNativeRequest({}, boundFirst ? baseConfig : bound, {}, ""),
      ).toThrow("Cannot change session binding");
      expect(activeRequest.isPending()).toBe(true);
    },
  );

  it.each(["bound", "missing-session", "legacy"])(
    "validates bound uniqueness through the native event channel (%s)",
    async (variant) => {
      const req = createNativeRequest(
        {},
        { ...baseConfig, session_id: "create" },
        {},
        "",
      );
      activeRequest = req;
      const completion = req.pollUntilCompletion({ timeout: 1000 });
      miniKitHandlers["miniapp-verify-action"]?.({
        status: "success",
        ...(variant === "legacy"
          ? { protocol_version: "3.0", ...legacy }
          : {
              proof_response: {
                ...response,
                session_id: variant === "bound" ? SESSION : undefined,
              },
            }),
      });
      await expect(completion).resolves.toMatchObject(
        variant === "bound"
          ? {
              success: true,
              result: {
                protocol_version: "4.0",
                action: baseConfig.action,
                session_id: SESSION,
                responses: [{ nullifier: FIELD }],
              },
            }
          : { success: false, error: IDKitErrorCodes.UnexpectedResponse },
      );
    },
  );

  it("reuses the in-flight native request instead of cancelling it", async () => {
    const req1 = createNativeRequest({ payload: 1 }, baseConfig, {}, "");
    activeRequest = req1;
    const req2 = createNativeRequest({ payload: 2 }, baseConfig, {}, "");

    expect(req2).toBe(req1);

    const completionPromise = req2.pollUntilCompletion({ timeout: 1000 });

    listeners.forEach((handler) =>
      handler({
        data: { type: "miniapp-verify-action", payload: legacySuccess },
        source: (globalThis as any).window,
        origin: MINI_APP_ORIGIN,
      } as unknown as MessageEvent),
    );

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result.responses[0]?.signal_hash).toBe("0xabc");
    }
  });

  it.each([
    ["an embedded frame", {}, MINI_APP_ORIGIN],
    ["another origin", "own-window", "https://attacker.example"],
    ["an unknown source", null, MINI_APP_ORIGIN],
  ])("ignores window messages from %s", async (_label, source, origin) => {
    const req = createNativeRequest({ payload: 1 }, baseConfig, {}, "");
    activeRequest = req;
    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    listeners.forEach((handler) =>
      handler({
        data: {
          command: "miniapp-verify-action",
          payload: { ...legacySuccess, user_presence_completed: true },
        },
        source: source === "own-window" ? (globalThis as any).window : source,
        origin,
      } as unknown as MessageEvent),
    );

    await expect(req.pollOnce()).resolves.toEqual({
      type: "awaiting_confirmation",
    });

    miniKitHandlers["miniapp-verify-action"]?.(legacySuccess);
    const completion = await completionPromise;
    expect(completion.success).toBe(true);
  });

  it("resolves from MiniKit event channel", async () => {
    const req = createNativeRequest({ payload: 1 }, baseConfig, {}, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      protocol_version: "3.0",
      verification_level: "orb",
      signal_hash: "0xabc",
      proof: "0x01",
      merkle_root: "0x02",
      nullifier_hash: "0x03",
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
  });

  it("omits user_presence_completed when user presence was not requested", async () => {
    const req = createNativeRequest({ payload: 1 }, baseConfig, {}, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      protocol_version: "3.0",
      verification_level: "orb",
      signal_hash: "0xabc",
      proof: "0x01",
      merkle_root: "0x02",
      nullifier_hash: "0x03",
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result).not.toHaveProperty("user_presence_completed");
    }
  });

  it("ignores unsolicited user_presence_completed on legacy success", async () => {
    const req = createNativeRequest({ payload: 1 }, baseConfig, {}, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      user_presence_completed: true,
      protocol_version: "3.0",
      verification_level: "orb",
      signal_hash: "0xabc",
      proof: "0x01",
      merkle_root: "0x02",
      nullifier_hash: "0x03",
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result).not.toHaveProperty("user_presence_completed");
    }
  });

  it("fails when user presence is required but not completed", async () => {
    const req = createNativeRequest(
      { payload: 1 },
      { ...baseConfig, require_user_presence: true },
      {},
      "",
    );
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      protocol_version: "3.0",
      verification_level: "orb",
      signal_hash: "0xabc",
      proof: "0x01",
      merkle_root: "0x02",
      nullifier_hash: "0x03",
    });

    await expect(completionPromise).resolves.toEqual({
      success: false,
      error: IDKitErrorCodes.UserPresenceFailed,
    });
  });

  it("preserves completed user presence on success", async () => {
    const req = createNativeRequest(
      { payload: 1 },
      { ...baseConfig, require_user_presence: true },
      {},
      "",
    );
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      user_presence_completed: true,
      protocol_version: "3.0",
      verification_level: "orb",
      signal_hash: "0xabc",
      proof: "0x01",
      merkle_root: "0x02",
      nullifier_hash: "0x03",
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result.user_presence_completed).toBe(true);
    }
  });

  it("passes the ProveKit proof through on World ID 3.0 single and multi responses", async () => {
    const provekit_proof = "prvk1_AQMAAAABAgMEBQ==";
    const v3Item = {
      verification_level: "orb",
      proof: "0x01",
      merkle_root: "0x02",
      nullifier_hash: "0x03",
    };
    for (const response of [
      { ...v3Item, provekit_proof },
      { verifications: [{ ...v3Item, provekit_proof }, v3Item] },
    ]) {
      const req = createNativeRequest({}, baseConfig, {}, "");
      activeRequest = req;
      const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

      miniKitHandlers["miniapp-verify-action"]?.({
        status: "success",
        protocol_version: "3.0",
        ...response,
      });

      const completion = await completionPromise;
      expect(completion.success).toBe(true);
      if (completion.success) {
        expect(completion.result.responses[0]).toMatchObject({
          provekit_proof,
        });
        expect(completion.result.responses[1] ?? {}).not.toHaveProperty(
          "provekit_proof",
        );
      }
    }
  });

  it("rejects a World ID 3.0 ProveKit proof that is not a string", async () => {
    const v3Item = {
      verification_level: "orb",
      proof: "0x01",
      merkle_root: "0x02",
      nullifier_hash: "0x03",
    };
    for (const provekit_proof of [1, { narg_string: "AQID", hints: "BAU=" }]) {
      for (const response of [
        { ...v3Item, provekit_proof },
        { verifications: [v3Item, { ...v3Item, provekit_proof }] },
      ]) {
        const req = createNativeRequest({}, baseConfig, {}, "");
        activeRequest = req;
        const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

        miniKitHandlers["miniapp-verify-action"]?.({
          status: "success",
          protocol_version: "3.0",
          ...response,
        });

        await expect(completionPromise).resolves.toEqual({
          success: false,
          error: IDKitErrorCodes.UnexpectedResponse,
        });
      }
    }
  });

  it("normalizes legacy single face responses and prefers the selfie signal hash", async () => {
    const signalHashes = {
      selfie: hashSignal("selfie-signal"),
      face: hashSignal("face-signal"),
    };
    const req = createNativeRequest({}, baseConfig, signalHashes, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      protocol_version: "3.0",
      verification_level: "face",
      proof: "0x01",
      merkle_root: "0x02",
      nullifier_hash: "0x03",
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result.responses[0]).toMatchObject({
        identifier: "selfie",
        signal_hash: signalHashes.selfie,
      });
    }
  });

  it("normalizes legacy multi face responses and falls back to the face signal hash", async () => {
    const signalHashes = { face: hashSignal("face-signal") };
    const req = createNativeRequest({}, baseConfig, signalHashes, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      protocol_version: "3.0",
      verifications: [
        {
          verification_level: "face",
          proof: "0x01",
          merkle_root: "0x02",
          nullifier_hash: "0x03",
        },
      ],
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result.responses[0]).toMatchObject({
        identifier: "selfie",
        signal_hash: signalHashes.face,
      });
    }
  });

  it("uses per-identifier signal hashes when response omits signal_hash", async () => {
    const signalHashes = {
      proof_of_human: hashSignal("poh-signal"),
      selfie: hashSignal("selfie-signal"),
    };

    const req = createNativeRequest({}, baseConfig, signalHashes, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      proof_response: {
        id: "req_abc123",
        version: 1,
        responses: [
          {
            identifier: "proof_of_human",
            proof: proofResponseProof,
            nullifier: proofResponseNullifier("a"),
            issuer_schema_id: 1,
            expires_at_min: 0,
          },
          {
            identifier: "selfie",
            proof: proofResponseProof,
            nullifier: proofResponseNullifier("b"),
            issuer_schema_id: 11,
            expires_at_min: 0,
            claims: selfieClaims,
          },
        ],
      },
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result.responses[0]?.signal_hash).toBe(
        signalHashes.proof_of_human,
      );
      expect(completion.result.responses[1]?.signal_hash).toBe(
        signalHashes.selfie,
      );
    }
  });

  it("normalizes wrapped v4 ProofResponse fields from native host", async () => {
    const req = createNativeRequest({}, baseConfig, {}, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      user_presence_completed: true,
      proof_response: {
        id: "req_abc123",
        version: 1,
        responses: [
          {
            identifier: "proof_of_human",
            proof: proofResponseProof,
            nullifier: proofResponseNullifier("a"),
            issuer_schema_id: 1,
            expires_at_min: 0,
          },
        ],
      },
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result.protocol_version).toBe("4.0");
      expect(completion.result.responses[0]).toMatchObject({
        proof: ["1", "2", "3", "4", "5"],
        nullifier: `0x${"a".padStart(64, "0")}`,
      });
      expect(completion.result).not.toHaveProperty("user_presence_completed");
    }
  });

  it("preserves requested user presence on wrapped v4 success", async () => {
    const req = createNativeRequest(
      {},
      { ...baseConfig, require_user_presence: true },
      {},
      "",
    );
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      user_presence_completed: true,
      proof_response: {
        id: "req_abc123",
        version: 1,
        responses: [],
      },
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result.user_presence_completed).toBe(true);
    }
  });

  it("maps v4 ProofResponse error codes from native host", async () => {
    const req = createNativeRequest({}, baseConfig, {}, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      proof_response: {
        id: "req_abc123",
        version: 1,
        error: "nullifier_replay",
        responses: [],
      },
    });

    const completion = await completionPromise;
    expect(completion).toEqual({
      success: false,
      error: IDKitErrorCodes.NullifierReplayed,
    });
  });

  it("rejects root v4 ProofResponse instead of treating it as legacy v3", async () => {
    const req = createNativeRequest({}, baseConfig, {}, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      id: "req_abc123",
      version: 1,
      responses: [
        {
          identifier: "proof_of_human",
          proof: proofResponseProof,
          nullifier: proofResponseNullifier("a"),
          issuer_schema_id: 1,
          expires_at_min: 0,
        },
      ],
    });

    await expect(completionPromise).resolves.toEqual({
      success: false,
      error: IDKitErrorCodes.UnexpectedResponse,
    });
  });

  it("preserves integrity_bundle from v2.1 native responses", async () => {
    const integrityBundle = {
      version: 1,
      signature_format: "android_keystore",
      timestamp: 1709901234,
      signature: "304502210",
      jwt: "eyJhbGciOiJFUzI1NiIs",
    } as const;

    const req = createNativeRequest({}, baseConfig, {}, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      proof_response: {
        id: "req_abc123",
        version: 1,
        responses: [
          {
            identifier: "face",
            proof: proofResponseProof,
            nullifier: proofResponseNullifier("a"),
            issuer_schema_id: 11,
            expires_at_min: 0,
            claims: selfieClaims,
          },
        ],
      },
      integrity_bundle: integrityBundle,
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result.integrity_bundle).toEqual(integrityBundle);
    }
  });

  it("preserves integrity_bundle from legacy native responses", async () => {
    const integrityBundle = {
      version: 1,
      signature_format: "apple_app_attest",
      timestamp: 1709901234,
      signature: "304502210",
      jwt: "eyJhbGciOiJFUzI1NiIs",
    } as const;

    const req = createNativeRequest({}, baseConfig, {}, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      protocol_version: "3.0",
      verification_level: "orb",
      proof: "0x01",
      merkle_root: "0x02",
      nullifier_hash: "0x03",
      integrity_bundle: integrityBundle,
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result.integrity_bundle).toEqual(integrityBundle);
    }
  });

  it("prefers response signal_hash over signal hashes map", async () => {
    const signalHashes = { proof_of_human: hashSignal("from-constraints") };

    const req = createNativeRequest({}, baseConfig, signalHashes, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "success",
      protocol_version: "3.0",
      verification_level: "orb",
      signal_hash: "0xfromresponse",
      proof: "0x01",
      merkle_root: "0x02",
      nullifier_hash: "0x03",
    });

    const completion = await completionPromise;
    expect(completion.success).toBe(true);
    if (completion.success) {
      expect(completion.result.responses[0]?.signal_hash).toBe(
        "0xfromresponse",
      );
    }
  });

  it.each([
    ["face_challenge_mismatch", "face_challenge_mismatch"],
    ["future_reason", "unknown"],
    [null, undefined],
    [undefined, undefined],
  ])(
    "preserves native failure reason %s in completion and polling",
    async (wire, expected) => {
      const req = createNativeRequest({}, baseConfig, {}, "");
      activeRequest = req;
      const completionPromise = req.pollUntilCompletion({ timeout: 1000 });
      miniKitHandlers["miniapp-verify-action"]?.({
        status: "error",
        error_code: "challenge_failed",
        ...(wire === undefined ? {} : { reason: wire }),
      });
      const detail = expected === undefined ? {} : { reason: expected };
      await expect(completionPromise).resolves.toStrictEqual({
        success: false,
        error: IDKitErrorCodes.ChallengeFailed,
        ...detail,
      });
      await expect(req.pollOnce()).resolves.toStrictEqual({
        type: "failed",
        error: IDKitErrorCodes.ChallengeFailed,
        ...detail,
      });
    },
  );

  it("allows creating a fresh request after timeout", async () => {
    vi.useFakeTimers();

    const req1 = createNativeRequest({ payload: 1 }, baseConfig, {}, "");
    activeRequest = req1;

    const completionPromise = req1.pollUntilCompletion({ timeout: 1000 });
    await vi.advanceTimersByTimeAsync(1000);

    await expect(completionPromise).resolves.toEqual({
      success: false,
      error: IDKitErrorCodes.Timeout,
    });

    const req2 = createNativeRequest({ payload: 2 }, baseConfig, {}, "");
    expect(req2).not.toBe(req1);
    activeRequest = req2;
  });

  it("sends version in postMessage envelope", () => {
    const req = createNativeRequest({ data: "test" }, baseConfig, {}, "", 1);
    activeRequest = req;

    const postMessageFn = (globalThis as any).window.Android.postMessage;
    expect(postMessageFn).toHaveBeenCalledTimes(1);

    const sent = JSON.parse(postMessageFn.mock.calls[0][0]);
    expect(sent.version).toBe(1);
    expect(sent.command).toBe("verify");
  });

  it("exposes a debugReport via getDebugReport() on native failure regardless of debug mode", async () => {
    setDebug(false);
    const req = createNativeRequest({ payload: 1 }, baseConfig, {}, "");
    activeRequest = req;

    const completionPromise = req.pollUntilCompletion({ timeout: 1000 });

    miniKitHandlers["miniapp-verify-action"]?.({
      status: "error",
      error_code: IDKitErrorCodes.ConnectionFailed,
    });

    const completion = await completionPromise;
    // The completion result no longer carries the debug report.
    expect(completion).toEqual({
      success: false,
      error: IDKitErrorCodes.ConnectionFailed,
    });

    // The report is fetched on demand from the request handle.
    const debugReport = req.getDebugReport();
    expect(debugReport).toMatchObject({
      version: 1,
      transport: "mini_app",
      package_version: packageJson.version,
      request_payload: { payload: 1 },
      response_payload: {
        status: "error",
        error_code: IDKitErrorCodes.ConnectionFailed,
      },
      mini_app: {
        verify_version: 2,
        platform: "android",
        send_channel: "Android.postMessage",
        minikit_subscribed: true,
        response_channel: "minikit",
      },
    });
    expect(debugReport?.request_id).toBe(req.requestId);
    expect(debugReport?.generated_at).toBeTruthy();
  });
});

describe("getWorldAppVerifyVersion", () => {
  afterEach(() => {
    delete (globalThis as any).window;
  });

  it("returns 2 when verify v2 is listed in supported_commands", () => {
    (globalThis as any).window = {
      WorldApp: {
        supported_commands: [{ name: "verify", supported_versions: [1, 2] }],
      },
    };

    expect(getWorldAppVerifyVersion()).toBe(2);
  });

  it("returns 1 when verify only supports v1", () => {
    (globalThis as any).window = {
      WorldApp: {
        supported_commands: [{ name: "verify", supported_versions: [1] }],
      },
    };

    expect(getWorldAppVerifyVersion()).toBe(1);
  });

  it("returns 1 when WorldApp is missing", () => {
    (globalThis as any).window = {};

    expect(getWorldAppVerifyVersion()).toBe(1);
  });

  it("returns 1 when supported_commands is missing", () => {
    (globalThis as any).window = {
      WorldApp: {},
    };

    expect(getWorldAppVerifyVersion()).toBe(1);
  });

  it("returns 1 when supported_versions is missing on verify", () => {
    (globalThis as any).window = {
      WorldApp: {
        supported_commands: [{ name: "verify" }],
      },
    };

    expect(getWorldAppVerifyVersion()).toBe(1);
  });
});

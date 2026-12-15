import { NextResponse } from "next/server";
import type { IDKitResult } from "@worldcoin/idkit";

// export const runtime = "nodejs";

const PRODUCTION_DEV_PORTAL_BASE_URL = "https://developer.world.org";
const STAGING_DEV_PORTAL_BASE_URL = "https://staging-developer.worldcoin.org";
const ROUTE_ID_PATTERN = /^(rp|app)_[A-Za-z0-9_]{1,64}$/;

/** The configured portal, or one of the known portals the page may pick. */
function devPortalBaseUrl(requested: string | undefined): string | null {
  const configured =
    process.env.DEV_PORTAL_BASE_URL?.trim() || PRODUCTION_DEV_PORTAL_BASE_URL;
  if (!requested?.trim()) {
    return configured;
  }
  return (
    [
      configured,
      PRODUCTION_DEV_PORTAL_BASE_URL,
      STAGING_DEV_PORTAL_BASE_URL,
    ].find((allowed) => allowed === requested.trim()) ?? null
  );
}

export async function POST(request: Request): Promise<Response> {
  try {
    const body = (await request.json()) as {
      rp_id?: string;
      devPortalPayload?: IDKitResult;
      devPortalBaseUrl?: string;
      selfieIntegrity?: unknown;
    };

    const selfieIntegrity = body.selfieIntegrity ?? "required";
    if (selfieIntegrity !== "required" && selfieIntegrity !== "optional") {
      return NextResponse.json(
        { error: 'selfieIntegrity must be "required" or "optional"' },
        { status: 400 },
      );
    }

    // The browser picks the portal and the RP, so both are checked before
    // they become part of a server-side request.
    const baseUrl = devPortalBaseUrl(body.devPortalBaseUrl);
    if (!baseUrl) {
      return NextResponse.json(
        { error: "devPortalBaseUrl is not a known Developer Portal" },
        { status: 400 },
      );
    }
    if (typeof body.rp_id !== "string" || !ROUTE_ID_PATTERN.test(body.rp_id)) {
      return NextResponse.json({ error: "Invalid rp_id" }, { status: 400 });
    }

    const verifyUrl = new URL(
      `${baseUrl}/api/v4/verify/${encodeURIComponent(body.rp_id)}`,
    );
    // The Developer Portal requires a World App integrity bundle for Selfie
    // Check 4.0 responses unless the relying party opts out.
    if (selfieIntegrity === "optional") {
      verifyUrl.searchParams.set("selfie_integrity", "optional");
    }

    const response = await fetch(verifyUrl, {
      method: "POST",
      headers: {
        "content-type": "application/json",
      },
      body: JSON.stringify(body.devPortalPayload),
    });

    const payload = await response.json();

    console.log("Received response from Dev Portal:", {
      payload,
      status: response.status,
      statusText: response.statusText,
    });

    return NextResponse.json(payload, {
      status: response.status,
    });
  } catch (error) {
    console.error("Failed to verify proof:", error);
    return NextResponse.json(
      {
        error: error instanceof Error ? error.message : "Unknown server error",
      },
      { status: 500 },
    );
  }
}

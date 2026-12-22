import { render } from "@testing-library/react";
import {
  BinaryBitmap,
  HybridBinarizer,
  QRCodeReader,
  RGBLuminanceSource,
  ResultMetadataType,
} from "@zxing/library";
import { expect, it } from "vitest";
import { QRCode } from "../widget/QRCode";

const requestId = "00000000-0000-4000-8000-000000000001";
const key = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
const connector = `?t=wld&i=${requestId}&k=${key}`;

it.each([
  `https://world.org/verify${connector}`,
  "https://staging.world.org/verify?t=wld&c=ABC234&a=app_staging_test",
  `https://sandbox.world.org/verify${connector}&b=https%3A%2F%2Fbridge.example&return_to=example%3A%2F%2Fverified%3Fmessage%3D%E6%88%90%E5%8A%9F`,
])("renders a medium-ECC symbol that decodes to %s", (uri) => {
  const size = 200;
  const { container } = render(<QRCode data={uri} size={size} />);
  const svg = container.querySelector("svg")!;
  const gridSize = Math.round(
    (size * 7) / Number(svg.querySelector("rect")!.getAttribute("width")),
  );

  // Sample the SVG at module centers, with the quiet zone supplied by the UI.
  const sampleSize = 8;
  const quietZone = 4 * sampleSize;
  const width = gridSize * sampleSize + 2 * quietZone;
  const pixels = new Uint8ClampedArray(width * width).fill(255);
  const scale = (gridSize * sampleSize) / size;
  for (const node of Array.from(svg.children)) {
    const attr = (name: string) => Number(node.getAttribute(name)) * scale;
    if (node.tagName.toLowerCase() === "rect") {
      const x = quietZone + Math.round(attr("x"));
      const y = quietZone + Math.round(attr("y"));
      const w = Math.round(attr("width"));
      const h = Math.round(attr("height"));
      const color = node.classList.contains("qr-finder-dark") ? 0 : 255;
      for (let row = y; row < y + h; row++) {
        pixels.fill(color, row * width + x, row * width + x + w);
      }
    } else {
      const x = quietZone + Math.round(attr("cx") - sampleSize / 2);
      const y = quietZone + Math.round(attr("cy") - sampleSize / 2);
      for (let row = y; row < y + sampleSize; row++) {
        pixels.fill(0, row * width + x, row * width + x + sampleSize);
      }
    }
  }
  const image = new BinaryBitmap(
    new HybridBinarizer(new RGBLuminanceSource(pixels, width, width)),
  );
  const decoded = new QRCodeReader().decode(image);
  expect(decoded.getText()).toBe(uri);
  expect(
    decoded.getResultMetadata().get(ResultMetadataType.ERROR_CORRECTION_LEVEL),
  ).toBe("M");
});

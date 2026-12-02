/*! Lean QR
 * MIT License
 *
 * Copyright (c) 2021-2025 David Evans
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */
import { memo, useMemo, type ReactElement } from "react";
import { correction, generate } from "lean-qr";

type QRCodeProps = {
  data: string;
  size?: number;
};

function QRCodeInner({ data, size = 200 }: QRCodeProps): ReactElement {
  const dots = useMemo(() => {
    const elements: ReactElement[] = [];
    const qr = generate(data, {
      minCorrectionLevel: correction.M,
      maxCorrectionLevel: correction.M,
    });
    const cellSize = size / qr.size;
    const qrList = [
      { x: 0, y: 0 },
      { x: 1, y: 0 },
      { x: 0, y: 1 },
    ];

    qrList.forEach(({ x, y }) => {
      const x1 = (qr.size - 7) * cellSize * x;
      const y1 = (qr.size - 7) * cellSize * y;

      for (let i = 0; i < 3; i++) {
        elements.push(
          <rect
            fill="currentColor"
            x={x1 + cellSize * i}
            y={y1 + cellSize * i}
            key={`${i}-${x}-${y}`}
            width={cellSize * (7 - i * 2)}
            height={cellSize * (7 - i * 2)}
            rx={(i - 2) * -5}
            ry={(i - 2) * -5}
            className={
              i % 3 === 0
                ? "qr-finder-dark"
                : i % 3 === 1
                  ? "qr-finder-light"
                  : "qr-finder-dark"
            }
          />,
        );
      }
    });

    for (let y = 0; y < qr.size; y++) {
      for (let x = 0; x < qr.size; x++) {
        const finder =
          (x < 7 && y < 7) ||
          (x < 7 && y >= qr.size - 7) ||
          (x >= qr.size - 7 && y < 7);
        if (finder || !qr.get(x, y)) continue;

        elements.push(
          <circle
            fill="currentColor"
            r={cellSize / 2.2}
            key={`circle-${x}-${y}`}
            cx={(x + 0.5) * cellSize}
            cy={(y + 0.5) * cellSize}
            className="qr-dot"
          />,
        );
      }
    }

    return elements;
  }, [size, data]);

  return (
    <svg height={size} width={size} data-test-id="qr-code">
      {dots}
    </svg>
  );
}

export const QRCode = memo(QRCodeInner);

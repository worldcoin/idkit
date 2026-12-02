import { memo, useMemo, type ReactElement } from "react";
import { qrcodegen } from "../vendor/qrcodegen";

const { QrCode, QrSegment } = qrcodegen;

type QRCodeProps = {
  data: string;
  size?: number;
};

function QRCodeInner({ data, size = 200 }: QRCodeProps): ReactElement {
  const dots = useMemo(() => {
    const elements: ReactElement[] = [];
    // Keep medium correction while letting the encoder choose a version and mask.
    const qr = QrCode.encodeSegments(
      QrSegment.makeSegments(data),
      QrCode.Ecc.MEDIUM,
      1,
      40,
      -1,
      false,
    );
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
        if (finder || !qr.getModule(x, y)) continue;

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

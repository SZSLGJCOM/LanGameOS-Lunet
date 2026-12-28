import type { PairingQr } from "../host";

/** Draw the host-computed QR modules as SVG (no JS QR library). */
export function QrCode({ qr, title }: { qr: PairingQr; title?: string }) {
  const quiet = 4;
  const size = qr.side + quiet * 2;
  const cells: string[] = [];
  for (let y = 0; y < qr.side; y++) {
    for (let x = 0; x < qr.side; x++) {
      if (qr.modules[y * qr.side + x] === "1") {
        cells.push(`M${x + quiet} ${y + quiet}h1v1h-1z`);
      }
    }
  }
  return (
    <div className="qr-svg">
      <svg viewBox={`0 0 ${size} ${size}`} shapeRendering="crispEdges" role="img" aria-label={title ?? "配对二维码"}>
        <rect width={size} height={size} fill="#fff" />
        <path d={cells.join("")} fill="#111" />
      </svg>
    </div>
  );
}

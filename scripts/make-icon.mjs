// Generates the app icon source (1024x1024 PNG): near-black disc with a white dot. Run: node scripts/make-icon.mjs out.png
import { deflateSync } from "node:zlib";
import { writeFileSync } from "node:fs";
const N = 1024, buf = Buffer.alloc(N * (N * 4 + 1));
for (let y = 0; y < N; y++) {
  buf[y * (N * 4 + 1)] = 0;
  for (let x = 0; x < N; x++) {
    const d = Math.hypot(x - N / 2, y - N / 2), o = y * (N * 4 + 1) + 1 + x * 4;
    const cover = (r) => Math.max(0, Math.min(1, r - d + 0.5));
    const disc = cover(N * 0.47), dot = cover(N * 0.14);
    const v = Math.round(11 + (244 - 11) * dot);
    buf[o] = v; buf[o + 1] = v; buf[o + 2] = v + (dot > 0 ? 0 : 2); buf[o + 3] = Math.round(255 * disc);
  }
}
const crcT = Array.from({ length: 256 }, (_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c >>> 0; });
const crc = (b) => { let c = 0xffffffff; for (const x of b) c = crcT[(c ^ x) & 255] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0; };
const chunk = (t, d) => { const l = Buffer.alloc(4); l.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc(td)); return Buffer.concat([l, td, c]); };
const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(N, 0); ihdr.writeUInt32BE(N, 4); ihdr[8] = 8; ihdr[9] = 6;
writeFileSync(process.argv[2], Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", deflateSync(buf)), chunk("IEND", Buffer.alloc(0))]));

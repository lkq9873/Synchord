export function masked(payload: Buffer | string, opcode = 1, fin = true): Buffer {
  const data = Buffer.from(payload), n = data.length;
  const header = Buffer.alloc(n < 126 ? 6 : n < 65536 ? 8 : 14);
  header[0] = (fin ? 128 : 0) | opcode; header[1] = 128 | (n < 126 ? n : n < 65536 ? 126 : 127);
  if (header.length === 8) header.writeUInt16BE(n, 2);
  if (header.length === 14) header.writeBigUInt64BE(BigInt(n), 2);
  const offset = header.length - 4;
  header.set([1, 2, 3, 4], offset);
  for (let i = 0; i < n; i++) data[i] ^= header[offset + (i & 3)];
  return Buffer.concat([header, data]);
}

const TARGETS = {"ci/qualification-f936ae0/macos/decision-browser-0.4.0-aarch64-apple-darwin.tar.gz": {"encrypted_sha256": "80a3b02373426de37732c8f3a9c90ecd81902f27efbd123078f40b9f7a8086ea", "mode": "100644", "sha256": "94f315025d9dfe1c8bdbf5b3f4887998dff6b303dbd6f615e87040c60ed611f0"}, "ci/qualification-f936ae0/macos/product_matrix": {"encrypted_sha256": "ca80ec40ea6dedf671644ab284c56ed7804c236f129b899b325c951fdd7f6dea", "mode": "100755", "sha256": "702d9a851cef5f444531e992471c99a7dfef2e33feb161480a97d81156334bc6"}};
const fs = require('node:fs');
const crypto = require('node:crypto');
const keyText = process.env.DB_MAC_ASSET_KEY || '';
if (!/^[a-f0-9]{64}$/.test(keyText)) throw new Error('Missing exact transport key');
const key = Buffer.from(keyText, 'hex');
const sha = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
for (const [target, pin] of Object.entries(TARGETS)) {
  const encrypted = fs.readFileSync(target + '.gcm');
  if (sha(encrypted) !== pin.encrypted_sha256) throw new Error('Ciphertext hash mismatch');
  const decipher = crypto.createDecipheriv('aes-256-gcm', key, encrypted.subarray(0, 12));
  decipher.setAuthTag(encrypted.subarray(12, 28));
  const decoded = Buffer.concat([decipher.update(encrypted.subarray(28)), decipher.final()]);
  if (sha(decoded) !== pin.sha256) throw new Error('Native asset hash mismatch');
  fs.writeFileSync(target, decoded, { flag: 'wx', mode: pin.mode === '100755' ? 0o700 : 0o600 });
}

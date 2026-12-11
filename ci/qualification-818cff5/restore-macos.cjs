const TARGETS = {"ci/qualification-818cff5/macos/decision-browser-0.4.0-aarch64-apple-darwin.tar.gz": {"encrypted_sha256": "d213f5f5e1b8bf7a2c3270c9afb41e73a860cc6b162d90c7af02ade45f08b6db", "mode": "100644", "sha256": "11a0aaf5ac099d0d03e356483e795e53a1f3aeff9347a1e53fcf263686be33f6"}, "ci/qualification-818cff5/macos/product_matrix": {"encrypted_sha256": "e6202a941599ce02dcae4474c7a851f6654f368045abc4cb4ecd2c945817170c", "mode": "100755", "sha256": "a919874a34f071b54ffede0beb69ead9aa568fc27f92f4df8934ea017f3febab"}};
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

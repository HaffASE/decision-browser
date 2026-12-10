const TARGETS = {"ci/qualification-aa87ece/macos/decision-browser-0.4.0-aarch64-apple-darwin.tar.gz": {"encrypted_sha256": "a2c219f3c070b99c1873c4869959df18c68b0517e33f3a3d48382f3aeea4bcad", "mode": "100644", "sha256": "24f7a70d6eda90388ce4f0a61af97350792550ad64da3aa5af9f395486360228"}, "ci/qualification-aa87ece/macos/product_matrix": {"encrypted_sha256": "3ca54ebcc9b35f6b05b2edae6f2c45a75205231853d3ecfc5b93452a89aee421", "mode": "100755", "sha256": "8b8582685439a93dfbba5fad9606f3dac7e8bab9605832ca1b844dc95c19472e"}};
const fs = require('node:fs');
const crypto = require('node:crypto');
const keyText = process.env.AA87_MAC_ASSET_KEY || '';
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

const TARGETS = {"ci/qualification-a9186ea/macos/decision-browser-0.4.0-aarch64-apple-darwin.tar.gz": {"encrypted_sha256": "18184a127216a264c9806ff0d29d9aae64d44754325294c8155eb4aa8f355f98", "mode": "100644", "sha256": "46aae255e33d39f2a86ae3e077b53c8be5a570447f62757afb37596a20594947"}, "ci/qualification-a9186ea/macos/product_matrix": {"encrypted_sha256": "c0a99c12da2d2705ea15923b019b6daa533bff8e6261d6526b392bcaf36b07a5", "mode": "100755", "sha256": "ec2fc3d1560e3343bbbd0f92b2cf88a517049d1ec4441f6151360c2c309725c4"}};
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

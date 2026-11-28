#!/usr/bin/env node
import { createHash } from 'node:crypto';
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const pkg = JSON.parse(fs.readFileSync(path.join(__dirname, '..', 'package.json'), 'utf8'));
const VERSION = process.env.ZERHO_VERSION || pkg.version;
const REPO = 'glastor-core/jester';

function resolveAsset() {
  const { platform, arch } = process;
  if (platform === 'linux' && arch === 'x64') {
    return { archive: 'zerho-linux-x86_64.tar.gz', bin: 'zerho', isZip: false };
  }
  if (platform === 'darwin' && arch === 'arm64') {
    return { archive: 'zerho-macos-arm64.tar.gz', bin: 'zerho', isZip: false };
  }
  if (platform === 'win32' && arch === 'x64') {
    return { archive: 'zerho-windows-x86_64.zip', bin: 'zerho.exe', isZip: true };
  }
  throw new Error(
    `Unsupported platform ${platform}/${arch}. Build from source with: cargo install --git https://github.com/${REPO} zerho-cli`,
  );
}

async function fetchBuffer(url) {
  const res = await fetch(url, { redirect: 'follow' });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status} downloading ${url}`);
  }
  return Buffer.from(await res.arrayBuffer());
}

async function ensureBinary() {
  const { archive, bin, isZip } = resolveAsset();
  const cacheBase =
    process.env.XDG_CACHE_HOME ||
    (process.platform === 'win32'
      ? path.join(os.homedir(), 'AppData', 'Local')
      : path.join(os.homedir(), '.cache'));
  const binDir = path.join(cacheBase, 'zerho', 'bin', `v${VERSION}`);
  const binPath = path.join(binDir, bin);

  if (fs.existsSync(binPath)) {
    return binPath;
  }

  fs.mkdirSync(binDir, { recursive: true });
  const baseUrl = `https://github.com/${REPO}/releases/download/v${VERSION}`;
  const archiveBuf = await fetchBuffer(`${baseUrl}/${archive}`);
  const shaText = (await fetchBuffer(`${baseUrl}/${archive}.sha256`)).toString('utf8').trim();
  const expectedSha = shaText.split(/\s+/)[0].toLowerCase();
  const actualSha = createHash('sha256').update(archiveBuf).digest('hex').toLowerCase();

  if (expectedSha && actualSha !== expectedSha) {
    throw new Error(`SHA-256 mismatch for ${archive}: expected ${expectedSha}, got ${actualSha}`);
  }

  const tmpArchive = path.join(binDir, archive);
  fs.writeFileSync(tmpArchive, archiveBuf);
  try {
    if (isZip) {
      execFileSync(
        'powershell',
        [
          '-NoProfile',
          '-Command',
          `Expand-Archive -Force -Path '${tmpArchive.replace(/'/g, "''")}' -DestinationPath '${binDir.replace(/'/g, "''")}'`,
        ],
        { stdio: 'inherit' },
      );
    } else {
      execFileSync('tar', ['-xzf', tmpArchive, '-C', binDir], { stdio: 'inherit' });
      fs.chmodSync(binPath, 0o755);
    }
  } finally {
    fs.rmSync(tmpArchive, { force: true });
  }

  return binPath;
}

try {
  const binPath = await ensureBinary();
  const res = spawnSync(binPath, process.argv.slice(2), { stdio: 'inherit' });
  process.exit(res.status ?? 1);
} catch (err) {
  console.error(`[zerho] ${err.message}`);
  process.exit(1);
}

#!/usr/bin/env node
// Optional LAN bridge for Windows/macOS/Linux setups where the OpenWave Desktop executable
// cannot receive inbound LAN connections (for example Windows Firewall blocks it on a Public
// network and the user cannot add a rule). Node.js forwards the two public ports to the
// loopback-bound OpenWave ports; start OpenWave with the matching OPENWAVE_* port variables:
//
//   OPENWAVE_SYNC_BIND_PORT=41237 OPENWAVE_SYNC_PUBLIC_PORT=41238 \
//   OPENWAVE_MEDIA_BIND_PORT=41241 OPENWAVE_MEDIA_PUBLIC_PORT=41239 openwave
//
//   node scripts/sync-lan-bridge.mjs
//
// Defaults match those variables. The bridge never sees plaintext sync contents: all sync and
// media traffic is already AES-256-GCM encrypted end-to-end between OpenWave and the phone.
// Only use it when you trust the local network (it is a plain TCP forwarder, not an auth layer).
import net from 'node:net';

function option(name, envName, fallback, argv) {
  const i = argv.indexOf(`--${name}`);
  if (i >= 0 && argv[i + 1]) return Number(argv[i + 1]);
  if (process.env[envName]) return Number(process.env[envName]);
  return fallback;
}

const argv = process.argv.slice(2);
if (argv.includes('--help') || argv.includes('-h')) {
  console.log(`Usage: node scripts/sync-lan-bridge.mjs [options]
  --local-host <ip>      target host (default 127.0.0.1)
  --sync-public <port>   public sync port (default OPENWAVE_SYNC_PUBLIC_PORT or 41238)
  --sync-local <port>    OpenWave sync bind port (default OPENWAVE_SYNC_BIND_PORT or 41237)
  --media-public <port>  public media port (default OPENWAVE_MEDIA_PUBLIC_PORT or 41239)
  --media-local <port>   OpenWave media bind port (default OPENWAVE_MEDIA_BIND_PORT or 41241)`);
  process.exit(0);
}

const localHost = argv.includes('--local-host')
  ? argv[argv.indexOf('--local-host') + 1]
  : '127.0.0.1';
const specs = [
  {
    name: 'sync',
    publicPort: option('sync-public', 'OPENWAVE_SYNC_PUBLIC_PORT', 41238, argv),
    localPort: option('sync-local', 'OPENWAVE_SYNC_BIND_PORT', 41237, argv),
  },
  {
    name: 'media',
    publicPort: option('media-public', 'OPENWAVE_MEDIA_PUBLIC_PORT', 41239, argv),
    localPort: option('media-local', 'OPENWAVE_MEDIA_BIND_PORT', 41241, argv),
  },
];
for (const s of specs) {
  if (!Number.isInteger(s.publicPort) || s.publicPort < 1 || s.publicPort > 65535 ||
      !Number.isInteger(s.localPort) || s.localPort < 1 || s.localPort > 65535) {
    console.error(`[bridge] invalid port for ${s.name}: public=${s.publicPort} local=${s.localPort}`);
    process.exit(2);
  }
  if (s.publicPort === s.localPort) {
    console.error(`[bridge] ${s.name}: public and local port must differ (${s.publicPort})`);
    process.exit(2);
  }
}
if (specs[0].publicPort === specs[1].publicPort) {
  console.error('[bridge] sync and media public ports must differ');
  process.exit(2);
}

const servers = [];
for (const spec of specs) {
  const server = net.createServer((client) => {
    const peer = client.remoteAddress ? `${client.remoteAddress}:${client.remotePort}` : 'peer';
    const upstream = net.connect(spec.localPort, localHost);
    let up = 0;
    let down = 0;
    const close = () => { client.destroy(); upstream.destroy(); };
    client.on('data', (chunk) => { up += chunk.length; if (!upstream.destroyed) upstream.write(chunk); });
    upstream.on('data', (chunk) => { down += chunk.length; if (!client.destroyed) client.write(chunk); });
    client.on('end', () => upstream.end());
    upstream.on('end', () => client.end());
    client.on('error', close);
    upstream.on('error', close);
    upstream.on('connect', () => {
      console.log(`[bridge] ${spec.name} ${peer} -> ${localHost}:${spec.localPort}`);
    });
    client.on('close', () => {
      if (up || down) console.log(`[bridge] ${spec.name} closed ${peer} up=${up} down=${down}`);
    });
  });
  server.on('error', (err) => {
    console.error(`[bridge] cannot listen on 0.0.0.0:${spec.publicPort} (${spec.name}): ${err.code || err.message}`);
    if (err.code === 'EADDRINUSE') {
      console.error('[bridge] another bridge or app already uses this port; stop it or pass different ports.');
    }
    process.exitCode = 1;
    for (const s of servers) s.close();
  });
  server.listen(spec.publicPort, '0.0.0.0', () => {
    console.log(`[bridge] ${spec.name}: 0.0.0.0:${spec.publicPort} -> ${localHost}:${spec.localPort}`);
  });
  servers.push(server);
}

const stop = () => { for (const s of servers) s.close(); };
process.on('SIGINT', () => { stop(); process.exit(0); });
process.on('SIGTERM', () => { stop(); process.exit(0); });

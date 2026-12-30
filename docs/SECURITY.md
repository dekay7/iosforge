# Security

iosforge is a self-hosted tool for one person. **Anyone signed in can run commands as the user that started it** (project check commands, builds, and deploys all execute code). There are no separate accounts or sandboxing.

## What protects it

| Threat | Protection |
| --- | --- |
| Someone opens the page | A random 32-character sign-in key is required for everything, including reads |
| Guessing the key | Five wrong tries lock that address out for a minute |
| Eavesdropping on the network | HTTPS is automatic on any non-local address |
| A malicious website acting as you | `SameSite=Strict` cookie, origin check, and a per-session request token |
| DNS rebinding | Unknown host names are refused (add yours with `--allow-host`) |
| Injected scripts | Content Security Policy allows only iosforge's own scripts, and framing is blocked |
| Stolen or forgotten sessions | Sign out, 12 hour idle limit, 7 day maximum, and `iosforge key --reset` ends all sessions |
| Other users on the same machine | The key and certificate key are readable only by you |

Sessions are kept in memory, so restarting the server signs everyone out.

## Reaching it from elsewhere

Do not forward the port on your router. Use a private network such as Tailscale. To put it behind an HTTPS proxy on the same machine:

```bash
iosforge ui --allow-host forge.example.ts.net
tailscale serve 7390
```

`--insecure-http` allows plain HTTP on a network address. Use it only when a proxy on another machine provides HTTPS over a link you trust.

## Updates

iosforge asks GitHub for the newest version number at most twice a day and sends nothing else. It installs a release only when you click **Update** or run `iosforge update`. The download must match the release's checksum and report the right version before it replaces the program. The checksum comes from the same GitHub release, so it catches damaged downloads, not a compromised GitHub account.

Set `IOSFORGE_NO_UPDATE_CHECK=1` to turn the automatic check off.

## The simulator hub

x86Sim's own web page (port 7380) has no sign-in and listens on the server only. To use it from another device, tunnel it: `ssh -L 7380:127.0.0.1:7380 you@server`, then open `http://localhost:7380`.

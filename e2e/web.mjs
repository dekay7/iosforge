// Click through the real web app over HTTPS in Chromium.
// Usage: node e2e/web.mjs <iosforge binary> <screenshot dir> [--toolchain] [--sim DEVICE]
import { createHash } from 'node:crypto';
import { execFileSync, spawn } from 'node:child_process';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import http from 'node:http';
import path from 'node:path';
import { chromium } from 'playwright';

const [built, shots] = process.argv.slice(2, 4).map((p) => path.resolve(p));
const toolchain = process.argv.includes('--toolchain');
const sim = process.argv.includes('--sim') ? process.argv[process.argv.indexOf('--sim') + 1] : null;
fs.mkdirSync(shots, { recursive: true });
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'forge-e2e-'));

// A pretend release 99.0.0, and a copy of the program outside the build folder that may update itself.
const bin = path.join(work, 'bin', 'iosforge');
const release = path.join(work, 'release');
const restarted = path.join(work, 'restarted');
fs.mkdirSync(path.dirname(bin));
fs.mkdirSync(release);
fs.copyFileSync(built, bin);
fs.writeFileSync(path.join(release, 'iosforge'), `#!/bin/sh
if [ "$1" = --version ]; then echo iosforge 99.0.0; exit; fi
echo "$@" > '${restarted}'
exec '${built}' "$@"
`, { mode: 0o755 });
const asset = 'iosforge-linux-x86_64.tar.gz';
execFileSync('tar', ['czf', path.join(release, asset), '-C', release, 'iosforge']);
const sum = createHash('sha256').update(fs.readFileSync(path.join(release, asset))).digest('hex');
const files = { [asset]: fs.readFileSync(path.join(release, asset)), SHA256SUMS: `${'0'.repeat(64)}  ${asset}\n` };
const releases = http.createServer((req, res) => {
  if (req.url === '/latest') return res.writeHead(302, { location: '/tag/v99.0.0' }).end();
  if (req.url === '/tag/v99.0.0') return res.end('notes');
  const file = req.url.startsWith('/download/v99.0.0/') && files[path.basename(req.url)];
  return file ? res.end(file) : res.writeHead(404).end();
});
await new Promise((r) => releases.listen(0, '127.0.0.1', r));
const env = { ...process.env, IOSFORGE_RELEASES_URL: `http://127.0.0.1:${releases.address().port}`, IOSFORGE_STATE: path.join(work, 'state'), IOSFORGE_SIGNING_DIR: path.join(work, 'signing') };
const version = execFileSync(bin, ['--version'], { env }).toString().trim().split(' ').pop();
const key = execFileSync(bin, ['key'], { env }).toString().trim();

// A non-loopback bind, so this exercises HTTPS exactly as another device would.
const server = spawn(bin, ['ui', '--host', '0.0.0.0', '--port', '7399', '--no-open'], { env, stdio: ['ignore', 'pipe', 'inherit'] });
let banner = '';
server.stdout.on('data', (d) => { banner += d; });
const base = 'https://127.0.0.1:7399';
const passed = (m) => console.log('PASS:', m);

const browser = await chromium.launch();
try {
  await new Promise((r) => setTimeout(r, 1500));
  assert(!banner.includes(key), 'the sign-in key must not be printed at startup');
  const page = await (await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 1160, height: 760 } })).newPage();
  const problems = [];
  page.on('pageerror', (e) => problems.push(e.message));
  page.on('console', (m) => { if (/Content Security Policy/i.test(m.text())) problems.push(m.text()); });
  const text = (sel) => page.locator(sel).innerText();
  const see = (s, timeout = 60000) => page.locator('#viewContainer', { hasText: s }).waitFor({ timeout });
  const toast = (s) => page.locator('#toast', { hasText: s }).waitFor();

  await page.goto(base);
  assert(page.url().endsWith('/login'));
  await page.screenshot({ path: path.join(shots, 'login.png') });
  await page.fill('input[name=key]', 'wrong');
  await page.click('text=Sign In');
  await page.locator('text=That key is not right.').waitFor();
  await page.fill('input[name=key]', key);
  await page.click('text=Sign In');
  await page.locator('#versionLabel', { hasText: version }).waitFor();
  passed('HTTPS, wrong key rejected, right key signs in');

  const project = path.join(work, 'WebApp');
  await page.click('#newProjectBtn');
  await page.fill('#shPath', project);
  await page.fill('#shName', 'WebApp');
  await page.fill('#shBundle', 'com.example.webapp');
  await page.click('#shProjectSubmit');
  await see('com.example.webapp');
  passed('new project');

  async function job(selector, outcome, timeout = 600000) {
    await page.locator('#tbStop').waitFor({ state: 'hidden', timeout });
    await page.evaluate(() => { document.getElementById('activityText').textContent = ''; });
    await page.click(selector);
    await page.waitForFunction(() => /\((passed|failed|cancelled)\)$/.test(document.getElementById('activityText').textContent), null, { timeout });
    const got = await text('#activityText');
    const log = await page.locator('#consoleBody').textContent();
    assert(got.endsWith(`(${outcome})`), `${selector}: ${got}\n${log.slice(-3000)}`);
    passed(got);
    return log;
  }

  if (toolchain) {
    assert((await job('#tbCheck', 'passed')).includes('All local checks passed'));
    assert((await job('#tbBuild', 'passed')).includes('Verified app bundle'));
    fs.rmSync(path.join(project, 'xtool'), { recursive: true });
    await page.click('#tbBuild');
    await page.waitForTimeout(2000);
    await page.click('#tbStop');
    await page.locator('#activityText', { hasText: '(cancelled)' }).waitFor();
    passed('Stop');
  }
  if (sim) {
    const toml = path.join(project, 'iosforge.toml');
    fs.writeFileSync(toml, fs.readFileSync(toml, 'utf8').replace(/device_name = ".*"/, `device_name = "${sim}"`));
    assert((await job('#tbSimTest', 'passed', 1200000)).includes('Simulator tests passed'));
    await page.click('.nav-item[data-view=simulator]');
    await job('[data-job=sim_start]', 'passed');
    await page.click('#captureScreenshotBtn');
    await page.locator('#phoneScreen img').waitFor();
    await page.waitForFunction(() => document.querySelector('#phoneScreen img').naturalWidth > 0);
    passed('simulator screenshot shows in the page');
    await page.screenshot({ path: path.join(shots, 'simulator.png') });
    await job('[data-job=sim_stop]', 'passed');
  }

  await page.click('.nav-item[data-view=release]');
  execFileSync('sh', ['-c', 'git init -q -b main && git add -A && git -c user.name=t -c user.email=t@example.com commit -qm x'], { cwd: project });
  await job('[data-job=deploy_dry_run]', 'passed');
  await page.click('[data-open-sheet=cert-request]');
  await page.click('#shReqSubmit');
  await see('Present');
  await page.click('[data-open-sheet=asc]');
  await page.click('#shAscSubmit');
  await toast('required');
  await page.click('[data-close-sheet]');
  passed('signing key and form validation');

  await page.click('.nav-item[data-view=environment]');
  await see('Host platform');
  await page.screenshot({ path: path.join(shots, 'environment.png') });
  await page.click('.nav-item[data-view=overview]');
  const testflight = await page.locator('.row', { has: page.locator('.row-title', { hasText: 'TestFlight' }) }).innerText();
  assert(testflight.includes('Not run'), `a dry run is not a release: ${testflight}`);
  passed('a dry run does not mark TestFlight as passed');
  await page.screenshot({ path: path.join(shots, 'overview.png') });

  const notice = page.locator('#updateNotice', { hasText: 'iosforge 99.0.0 is available' });
  await notice.waitFor();
  await page.screenshot({ path: path.join(shots, 'update.png') });
  const before = fs.readFileSync(bin);
  assert((await job('#updateBtn', 'failed')).includes('does not match its checksum'));
  assert(before.equals(fs.readFileSync(bin)), 'a bad download must not replace the program');
  passed('update with a wrong checksum is refused');
  files.SHA256SUMS = `${sum}  ${asset}\n`;
  await page.click('#updateBtn');
  await page.waitForURL('**/login', { timeout: 60000 });
  assert(fs.readFileSync(restarted, 'utf8').startsWith('ui --host 0.0.0.0 --port 7399'));
  assert.equal(execFileSync(bin, ['--version']).toString().trim(), 'iosforge 99.0.0');
  await page.fill('input[name=key]', key);
  await page.click('text=Sign In');
  await page.locator('#versionLabel', { hasText: version }).waitFor();
  passed('update installs, restarts the server, and the same key signs in');

  await page.click('#signOutBtn');
  await page.locator('text=Sign In').first().waitFor();
  await page.goto(base);
  assert(page.url().endsWith('/login'));
  passed('sign out');
  assert.deepEqual(problems, [], 'page errors or blocked content');
  console.log('ALL WEB CHECKS PASSED');
} finally {
  await browser.close();
  server.kill();
  releases.close();
}
